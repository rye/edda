//! Consume an immutable split manifest using PostgreSQL as the resume authority.
use crate::{
	ImportInterrupted, Progress, ResourceGuard, budget, check_import_interrupt, check_space,
	coverage, db, decode, download::VerifiedArtifact, finish_import, import_signals,
	is_clean_import_stop, lock, parser, reporting, scope::Scope, spansh,
	storage_limit::StorageLimit, write_timing,
};
use anyhow::{Context, Result, ensure};
use edda_galaxy::write_timing::observe_blocking;
use edda_galaxy_sync::split::{Manifest, Shard};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use std::{
	fs,
	io::{self, BufReader, Read},
	path::{Path, PathBuf},
	sync::{Arc, Mutex, atomic::AtomicBool},
};
use tokio::runtime::Handle;

#[derive(clap::Args)]
pub struct Args {
	#[arg(long)]
	manifest: PathBuf,
	#[arg(long)]
	inbox: PathBuf,
	/// Stop before starting a shard that would exceed this run's compressed-byte allowance.
	#[arg(long)]
	max_bytes: Option<u64>,
	/// Check the existing watchdog's stop marker before and during import.
	#[arg(long)]
	stop_file: Option<PathBuf>,
	/// Read durable queue status without importing or deleting.
	#[arg(long)]
	status: bool,
	/// Start with the last shard in the manifest.
	#[arg(long)]
	reverse: bool,
	#[arg(long, default_value_t = 16_777_216)]
	max_record_bytes: usize,
}

fn parse_manifest(bytes: &[u8]) -> Result<(Manifest, String)> {
	let manifest: Manifest = serde_json::from_slice(bytes)?;
	ensure!(manifest.version == 2, "expected split manifest v2");
	ensure!(manifest.complete, "expected a finalized split manifest");
	ensure!(!manifest.shards.is_empty(), "missing manifest shards");
	ensure!(
		manifest.source.location == "local gzip"
			|| reqwest::Url::parse(&manifest.source.location)
				.is_ok_and(|url| url.scheme() == "https"),
		"manifest source must be local gzip or HTTPS"
	);
	let mut ordinal = 0_u64;
	for (index, shard) in manifest.shards.iter().enumerate() {
		ensure!(
			shard.file == format!("{:06}.json.zst", index + 1),
			"invalid shard filename at index {index}"
		);
		ensure!(
			shard.compressed_bytes > 0
				&& (2..u64::MAX).contains(&shard.raw_bytes)
				&& shard.sha256.len() == 64
				&& shard.sha256.bytes().all(|c| c.is_ascii_hexdigit()),
			"invalid size or digest for {}",
			shard.file
		);
		let end = ordinal
			.checked_add(shard.system_count)
			.context("manifest ordinal overflow")?;
		ensure!(
			if shard.system_count == 0 {
				manifest.shards.len() == 1
					&& shard.first_ordinal.is_none()
					&& shard.last_ordinal.is_none()
			} else {
				shard.first_ordinal == Some(ordinal + 1) && shard.last_ordinal == Some(end)
			},
			"invalid ordinal range for {}",
			shard.file
		);
		ordinal = end;
	}
	Ok((manifest, format!("{:x}", Sha256::digest(bytes))))
}

struct Inbox<'a> {
	path: &'a Path,
	stop_file: &'a Path,
	reserve: u64,
}

impl Inbox<'_> {
	fn check_space(&self) -> Result<()> {
		ensure!(
			!self.stop_file.try_exists()?,
			"RESOURCE STOP: disk-floor stop marker is active at {}",
			self.stop_file.display()
		);
		check_space(self.path, self.reserve)
	}
}

pub struct ShardCheckpoint<'a> {
	manifest: &'a str,
	scope_hash: &'a str,
	number: i32,
	entry: &'a Shard,
	inbox: &'a Inbox<'a>,
}

impl ShardCheckpoint<'_> {
	pub fn check_space(&self) -> Result<()> {
		self.inbox.check_space()
	}

	pub fn check_count(&self, count: u64) -> Result<()> {
		ensure!(
			count == self.entry.system_count,
			"{}: expected {} systems, found {count}",
			self.entry.file,
			self.entry.system_count
		);
		Ok(())
	}

	pub async fn save(
		&self,
		db: &mut PgConnection,
		progress: &Progress,
		failed: bool,
	) -> Result<()> {
		sqlx::query(
			"INSERT INTO edda_galaxy.shard_import(manifest,scope_hash,shard,progress,failed)
			 VALUES($1,$2,$3,$4,$5)
			 ON CONFLICT (manifest,scope_hash,shard) DO UPDATE
			 SET progress=EXCLUDED.progress, failed=EXCLUDED.failed",
		)
		.bind(self.manifest)
		.bind(self.scope_hash)
		.bind(self.number)
		.bind(sqlx::types::Json(progress))
		.bind(failed)
		.execute(db)
		.await?;
		Ok(())
	}

	pub async fn finish(&self, db: &mut PgConnection, progress: &Progress) -> Result<()> {
		self.check_count(progress.ordinal)?;
		// Any row-bearing prefix already committed with its checkpoint. EOF
		// validation and excluded trailing ordinals can now be published.
		self.save(db, progress, false).await
	}

	async fn load(&self, db: &mut PgConnection) -> Result<Progress> {
		let progress: Option<sqlx::types::Json<Progress>> = sqlx::query_scalar(
			"SELECT progress FROM edda_galaxy.shard_import WHERE manifest=$1 AND scope_hash=$2 AND shard=$3",
		)
		.bind(self.manifest)
		.bind(self.scope_hash)
		.bind(self.number)
		.fetch_optional(db)
		.await?;
		let progress = progress.map_or_else(
			|| Progress {
				scope_hash: self.scope_hash.into(),
				..Progress::default()
			},
			|p| p.0,
		);
		ensure!(
			progress.scope_hash == self.scope_hash && progress.ordinal <= self.entry.system_count,
			"invalid database checkpoint for {}",
			self.entry.file
		);
		if progress.complete {
			self.check_count(progress.ordinal)?;
		}
		Ok(progress)
	}

	fn verify(&self, path: &Path, bound: usize, stop: &AtomicBool) -> Result<VerifiedArtifact> {
		let source = VerifiedArtifact::shard(
			path,
			self.entry.compressed_bytes,
			&self.entry.sha256.to_ascii_lowercase(),
		)?;
		let mut compressed = source.reader()?;
		let interruptible = crate::InterruptibleInput {
			input: &mut compressed,
			stop,
		};
		let mut input = decode(interruptible, "zstd")?.take(self.entry.raw_bytes + 1);
		let scanned = parser::array(&mut BufReader::new(&mut input), bound, 0, |n, _| {
			ensure!(
				n <= self.entry.system_count,
				"shard exceeds its system count"
			);
			Ok(())
		})?;
		self.check_count(scanned)?;
		ensure!(input.limit() == 1, "shard decompressed size mismatch");
		drop(input);
		compressed.finish()?;
		Ok(source)
	}
}

fn verify_completed(path: &Path, entry: &Shard, stop: &AtomicBool) -> Result<VerifiedArtifact> {
	let source = VerifiedArtifact::shard(
		path,
		entry.compressed_bytes,
		&entry.sha256.to_ascii_lowercase(),
	)?;
	let mut compressed = source.reader()?;
	// This digest already passed framing and system-count verification.
	io::copy(
		&mut crate::InterruptibleInput {
			input: &mut compressed,
			stop,
		},
		&mut io::sink(),
	)?;
	compressed.finish()?;
	Ok(source)
}

fn filesystem_error(error: &anyhow::Error) -> Option<&io::Error> {
	error
		.chain()
		.filter_map(|cause| cause.downcast_ref::<io::Error>())
		.find(|error| error.raw_os_error().is_some())
}

async fn status(
	db: &mut PgConnection,
	manifest: &Manifest,
	identity: &str,
	scope_hash: &str,
	inbox: &Path,
	stop: &AtomicBool,
) -> Result<()> {
	let (completed, in_progress, failed): (Vec<i32>, i64, i64) = sqlx::query_as(
		"SELECT COALESCE(array_agg(shard ORDER BY shard) FILTER (WHERE complete), '{}'),
		        count(*) FILTER (WHERE NOT complete AND NOT failed),
		        count(*) FILTER (WHERE NOT complete AND failed)
		 FROM (SELECT shard, (progress->>'complete')::boolean AS complete, failed
		       FROM edda_galaxy.shard_import WHERE manifest=$1 AND scope_hash=$2) s",
	)
	.bind(identity)
	.bind(scope_hash)
	.fetch_one(db)
	.await?;
	let total = i64::try_from(manifest.shards.len())?;
	let done = i64::try_from(completed.len())?;
	let pending = total - done - in_progress - failed;
	ensure!(pending >= 0, "ledger exceeds manifest shard count");
	let mut foreign_files = Vec::new();
	for number in completed {
		check_import_interrupt(stop)?;
		let entry = manifest
			.shards
			.get(usize::try_from(number - 1)?)
			.context("completed shard number exceeds manifest shard count")?;
		match verify_completed(&inbox.join(&entry.file), entry, stop) {
			Ok(_) => {}
			Err(error) if is_clean_import_stop(&error) => return Err(error),
			Err(error) => match filesystem_error(&error) {
				Some(io) if io.kind() == io::ErrorKind::NotFound => {}
				Some(_) => return Err(error).with_context(|| format!("inspect {}", entry.file)),
				None => foreign_files.push(&entry.file),
			},
		}
	}
	println!(
		"{}",
		serde_json::json!({
			"manifest":identity, "pending":pending, "in_progress":in_progress, "done":done,
			"failed":failed, "complete":done == total, "foreign_files":foreign_files,
		})
	);
	Ok(())
}

pub async fn run(url: Option<&str>, guard: &ResourceGuard, args: Args) -> Result<()> {
	let stop = Arc::new(AtomicBool::new(false));
	if args.status {
		return run_queue(url, guard, args, stop).await;
	}
	let work = run_queue(url, guard, args, Arc::clone(&stop));
	if finish_import(work, &stop, import_signals()?).await?.0 {
		return Err(ImportInterrupted.into());
	}
	Ok(())
}

async fn run_queue(
	url: Option<&str>,
	guard: &ResourceGuard,
	args: Args,
	stop: Arc<AtomicBool>,
) -> Result<()> {
	let bytes =
		fs::read(&args.manifest).with_context(|| format!("read {}", args.manifest.display()))?;
	let (manifest, identity) =
		parse_manifest(&bytes).with_context(|| format!("parse {}", args.manifest.display()))?;
	let scope = Scope::load(&guard.root).context("configure-scope required before import")?;
	let scope_hash = scope.id();
	if args.status {
		return status(
			&mut db(url).await?,
			&manifest,
			&identity,
			&scope_hash,
			&args.inbox,
			&stop,
		)
		.await;
	}
	let limit = StorageLimit::load(&guard.root)?;
	let floor = limit.disk_floor.as_ref().context(
		"import-shards requires configure-budget --disk-floor-only; byte-ceiling budgets account for a local full dump",
	)?;
	let reserve = floor.reserve_bytes;

	let _root_lock = lock(&guard.root, "import.lock")?;
	let _inbox_lock = lock(&args.inbox, "consume.lock")?;
	let mut db = db(url).await?;
	let acquired: bool = sqlx::query_scalar(
		"SELECT pg_try_advisory_lock(hashtextextended(jsonb_build_array($1::text,$2::text)::text, 137))",
	)
	.bind(&identity)
	.bind(&scope_hash)
	.fetch_one(&mut db)
	.await?;
	ensure!(acquired, "this manifest and scope already have a consumer");
	let durable: bool = sqlx::query_scalar("SELECT current_setting('fsync') = 'on'")
		.fetch_one(&mut db)
		.await?;
	ensure!(durable, "shard import requires PostgreSQL fsync");
	sqlx::query("SET synchronous_commit = on")
		.execute(&mut db)
		.await?;

	let budget = budget::Monitor::load(&guard.root)?;
	let preparation = spansh::Preparation::from_env()?;
	let prefetch =
		spansh::prefetch_pool(url.context("database URL required")?.parse()?, preparation);
	let (observer, publisher) = write_timing::start(&guard.root, url, "import");
	let (writer, parser) = write_timing::share(observer);
	let guard = guard.clone();
	let url = url.map(str::to_owned);
	let detail = coverage::detail(
		&serde_json::to_value(&scope)?,
		guard.reporting.coverage_detail,
	)?;
	let handle = Handle::current();
	let task = tokio::task::spawn_blocking(move || {
		let stop_file = args
			.stop_file
			.clone()
			.unwrap_or_else(|| guard.root.join("disk-floor.stop"));
		let inbox = Inbox {
			path: &args.inbox,
			stop_file: &stop_file,
			reserve,
		};
		observe_blocking(writer, || {
			let mut consumer = Consumer {
				args: &args,
				guard: &guard,
				limit: &limit,
				scope: &scope,
				stop: &stop,
				url: &url,
				inbox,
				detail,
				handle: &handle,
				db,
				budget,
				prefetch,
				preparation,
				observer: Arc::new(Mutex::new(parser)),
			};
			let result = consumer.consume(&manifest, &identity, &scope_hash);
			let summary = handle.block_on(status(
				&mut consumer.db,
				&manifest,
				&identity,
				&scope_hash,
				&args.inbox,
				&stop,
			));
			result.and(summary)
		})
	});
	let result = task.await;
	publisher.finish().await;
	result?
}

struct Consumer<'a> {
	args: &'a Args,
	guard: &'a ResourceGuard,
	limit: &'a StorageLimit,
	scope: &'a Scope,
	stop: &'a AtomicBool,
	url: &'a Option<String>,
	inbox: Inbox<'a>,
	detail: Option<crate::coverage::GridSpec>,
	handle: &'a Handle,
	db: PgConnection,
	budget: budget::Monitor,
	prefetch: PgPool,
	preparation: spansh::Preparation,
	observer: Arc<Mutex<edda_galaxy::write_timing::Observer>>,
}

impl Consumer<'_> {
	fn consume(&mut self, manifest: &Manifest, identity: &str, scope_hash: &str) -> Result<()> {
		let mut remaining = self.args.max_bytes.unwrap_or(u64::MAX);
		let mut failed = false;
		for index in 0..manifest.shards.len() {
			let index = if self.args.reverse {
				manifest.shards.len() - 1 - index
			} else {
				index
			};
			let shard = ShardCheckpoint {
				manifest: identity,
				scope_hash,
				number: i32::try_from(index + 1)?,
				entry: &manifest.shards[index],
				inbox: &self.inbox,
			};
			check_import_interrupt(self.stop)?;
			let progress = self.handle.block_on(shard.load(&mut self.db))?;
			let path = self.inbox.path.join(&shard.entry.file);
			match fs::symlink_metadata(&path) {
				Ok(_) => {}
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
					if progress.complete {
						continue;
					}
					break;
				}
				Err(error) => return Err(error.into()),
			}
			let verified = if progress.complete {
				verify_completed(&path, shard.entry, self.stop)
			} else {
				if shard.entry.compressed_bytes > remaining {
					break;
				}
				self.inbox.check_space()?;
				self.guard.check(self.limit)?;
				shard.verify(&path, self.args.max_record_bytes, self.stop)
			};
			let source = match verified {
				Ok(source) => source,
				Err(error) if is_clean_import_stop(&error) => return Err(error),
				Err(error) => {
					check_import_interrupt(self.stop)?;
					if filesystem_error(&error).is_some() {
						return Err(error).with_context(|| format!("read {}", shard.entry.file));
					}
					if !progress.complete {
						self.handle
							.block_on(shard.save(&mut self.db, &progress, true))?;
					}
					eprintln!("{}: {error:#}", shard.entry.file);
					failed = true;
					continue;
				}
			};
			if !progress.complete {
				self.handle.block_on(async {
					self.budget.check(&mut self.db).await?;
					shard.save(&mut self.db, &progress, false).await
				})?;
				remaining -= shard.entry.compressed_bytes;
				let mut reporting = self.handle.block_on(reporting::Import::open(
					&self.guard.root,
					self.url.as_deref(),
					self.guard.reporting.clone(),
					format!("{identity}-{}", shard.number),
					shard.entry.compressed_bytes,
					self.detail,
					&progress,
				));
				let parser_observer = Arc::clone(&self.observer);
				let observer = Box::new(move |sample| parser_observer.lock().unwrap()(sample));
				spansh::Import {
					source: &source,
					encoding: "zstd",
					bound: self.args.max_record_bytes,
					timing: spansh::Timing::default(),
					preparation: self.preparation,
					scope: self.scope,
					stop: self.stop,
					artifact: identity,
					coverage_artifact: None,
					checkpoint: spansh::CheckpointTarget::Shard(&shard),
					guard: self.guard,
					limit: self.limit,
				}
				.run(
					self.handle,
					progress,
					(&mut self.db, self.prefetch.clone()),
					&mut self.budget,
					&mut reporting,
					observer,
				)
				.with_context(|| format!("import {}", shard.entry.file))?;
			}
			source.remove_shard(&path, shard.entry.compressed_bytes)?;
		}
		ensure!(!failed, "one or more inbox shards failed verification");
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn manifest_identity_includes_unknown_fields_and_formatting() -> Result<()> {
		let mut manifest = serde_json::json!({
			"version":2, "tier":"full", "complete":true, "index_systems":false, "zstd_level":3,
			"source":{"location":"local gzip","size":20},
			"shards":[{
				"file":"000001.json.zst", "system_count":0, "raw_bytes":2, "compressed_bytes":11,
				"sha256":"0".repeat(64), "source_offset":0, "source_access_offset":0
			}],
		});
		let original = serde_json::to_vec(&manifest)?;
		let (parsed, identity) = parse_manifest(&original)?;
		assert_eq!(identity, format!("{:x}", Sha256::digest(&original)));
		let formatted = serde_json::to_vec_pretty(&manifest)?;
		manifest["future_field"] = serde_json::json!(true);
		for revised in [formatted, serde_json::to_vec(&manifest)?] {
			let (other, other_identity) = parse_manifest(&revised)?;
			assert_eq!(other, parsed);
			assert_ne!(other_identity, identity);
		}
		Ok(())
	}

	#[test]
	fn verifies_size_count_and_digest_before_import() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join("000001.json.zst");
		let raw = br#"[{"id64":18446744073709551615}]"#;
		let bytes = zstd::stream::encode_all(raw.as_slice(), 3)?;
		fs::write(&path, &bytes)?;
		let mut entry = Shard {
			file: "000001.json.zst".into(),
			first_ordinal: Some(1),
			last_ordinal: Some(1),
			first_id64: Some(u64::MAX),
			last_id64: Some(u64::MAX),
			system_count: 1,
			raw_bytes: raw.len() as u64,
			compressed_bytes: bytes.len() as u64,
			sha256: format!("{:x}", Sha256::digest(&bytes)),
			source_offset: 0,
			source_access_offset: 0,
		};
		let marker = dir.path().join("disk-floor.stop");
		let inbox = Inbox {
			path: dir.path(),
			stop_file: &marker,
			reserve: 0,
		};
		let stop = AtomicBool::new(false);
		let verify = |entry: &Shard| {
			ShardCheckpoint {
				entry,
				inbox: &inbox,
				manifest: "fixture",
				scope_hash: "all",
				number: 1,
			}
			.verify(&path, 1024, &stop)
		};

		verify(&entry)?;
		entry.compressed_bytes += 1;
		assert!(verify(&entry).is_err());
		entry.compressed_bytes -= 1;
		entry.raw_bytes += 1;
		assert!(verify(&entry).is_err());
		entry.raw_bytes -= 1;
		entry.system_count += 1;
		assert!(verify(&entry).is_err());
		entry.system_count -= 1;
		entry.sha256 = "0".repeat(64);
		assert!(verify(&entry).is_err());
		assert_eq!(fs::read(&path)?, bytes);
		Ok(())
	}
}
