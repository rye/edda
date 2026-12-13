//! Prepare independent zstd shards and a SQLite planning index from a Spansh gzip array.
mod framing;
mod inflate;
mod source;

pub use edda_config::GalaxyShardPolicy as Policy;
pub use source::{Input, Source};

use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use inflate::Point;
use reqwest::blocking::Client;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
	fs::{self, File, OpenOptions},
	io::{self, BufReader, BufWriter, Read, Write},
	path::Path,
};

const SCHEMA: &str = include_str!("split/index.sql");

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
	pub version: u32,
	pub source: Source,
	pub tier: String,
	pub shard_systems: Option<u64>,
	pub index_systems: bool,
	pub zstd_level: i32,
	pub complete: bool,
	pub shards: Vec<Shard>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shard {
	pub file: String,
	pub first_ordinal: Option<u64>,
	pub last_ordinal: Option<u64>,
	pub first_id64: Option<u64>,
	pub last_id64: Option<u64>,
	pub system_count: u64,
	pub raw_bytes: u64,
	pub compressed_bytes: u64,
	pub sha256: String,
	/// Offset in the uncompressed source array before this shard's first record.
	pub source_offset: u64,
	/// Offset of the preceding gzip access point in the compressed source.
	pub source_access_offset: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Resume {
	point: Point,
	offset: u64,
	complete: bool,
}

#[derive(Default)]
struct Bounds {
	first: u64,
	last: u64,
	min_id: u64,
	max_id: u64,
	min_date: Option<String>,
	max_date: Option<String>,
}

impl Bounds {
	fn add(&mut self, id: u64, stamp: Option<&str>, first: bool) {
		if first {
			self.first = id;
			self.min_id = id;
			self.max_id = id;
		}
		self.last = id;
		self.min_id = self.min_id.min(id);
		self.max_id = self.max_id.max(id);
		if let Some(stamp) = stamp {
			if self.min_date.as_deref().is_none_or(|old| stamp < old) {
				self.min_date = Some(stamp.into());
			}
			if self.max_date.as_deref().is_none_or(|old| stamp > old) {
				self.max_date = Some(stamp.into());
			}
		}
	}
}

fn stamp(date: Option<&[u8]>) -> Result<Option<String>> {
	// TODO(#132): use the oldest of date and system-scoped timestamps. Bump
	// the manifest version so resumed runs cannot mix timestamp semantics.
	let Some(date) = date.filter(|value| *value != b"null") else {
		return Ok(None);
	};
	let text = date
		.strip_prefix(b"\"")
		.and_then(|value| value.strip_suffix(b"\""))
		.context("system date must be a quoted timestamp")?;
	edda_galaxy_contract::normalized_time(Some(std::str::from_utf8(text)?))
}

/// Split or resume in an output directory owned by this run. Each invocation
/// holds an exclusive writer lock. The manifest is the consumer's publication
/// boundary and SQLite may lead it by one durable shard after an interruption.
///
/// # Errors
/// Returns an error for invalid settings, an inconsistent checkpoint, or a
/// failure to open the source, compress data, or publish the queue.
pub fn split(
	input: &Input,
	output: &Path,
	tier: &str,
	policy: Policy,
	workers: u32,
	reserve_bytes: u64,
) -> Result<Manifest> {
	split_with_check(input, output, tier, policy, workers, reserve_bytes, || {
		Ok(())
	})
}

/// Split or resume, checking for cancellation during source reads and shard writes.
///
/// # Errors
/// Returns the same errors as [split], or the cancellation check's error.
pub fn split_with_check(
	input: &Input,
	output: &Path,
	tier: &str,
	policy: Policy,
	workers: u32,
	reserve_bytes: u64,
	check: impl Fn() -> io::Result<()>,
) -> Result<Manifest> {
	let client = Client::builder()
		.https_only(true)
		.redirect(reqwest::redirect::Policy::none())
		.timeout(std::time::Duration::from_secs(60))
		.build()?;
	run_with_check(
		input,
		output,
		tier,
		policy,
		workers,
		&client,
		(
			reserve_bytes,
			&|path| fs2::available_space(path),
			|_| Ok(()),
			&check,
		),
	)
}

#[cfg(test)]
type RunHooks<'a, F> = (u64, &'a dyn Fn(&Path) -> io::Result<u64>, F);

#[cfg(test)]
fn run(
	input: &Input,
	output: &Path,
	tier: &str,
	policy: Policy,
	workers: u32,
	client: &Client,
	(reserve, available, published): RunHooks<impl FnMut(&Shard) -> Result<()>>,
) -> Result<Manifest> {
	run_with_check(
		input,
		output,
		tier,
		policy,
		workers,
		client,
		(reserve, available, published, &|| Ok(())),
	)
}

type CheckedRunHooks<'a, F> = (
	u64,
	&'a dyn Fn(&Path) -> io::Result<u64>,
	F,
	&'a dyn Fn() -> io::Result<()>,
);

#[expect(
	clippy::too_many_lines,
	reason = "the writer lock spans resume validation, shard commits, and manifest publication"
)]
fn run_with_check(
	input: &Input,
	output: &Path,
	tier: &str,
	policy: Policy,
	workers: u32,
	client: &Client,
	(reserve, available, mut published, check): CheckedRunHooks<impl FnMut(&Shard) -> Result<()>>,
) -> Result<Manifest> {
	check()?;
	ensure!(
		(1..=4).contains(&workers),
		"compression threads must be between 1 and 4"
	);
	let (source, opened) = input.inspect(client)?;
	let size = source.size;
	let mut manifest = Manifest {
		version: 2,
		source,
		tier: tier.to_owned(),
		shard_systems: policy.systems.map(std::num::NonZeroU64::get),
		index_systems: policy.index_systems,
		zstd_level: policy.zstd_level,
		complete: false,
		shards: Vec::new(),
	};
	fs::create_dir_all(output)?;
	let lock = OpenOptions::new()
		.create(true)
		.truncate(false)
		.write(true)
		.open(output.join("split.lock"))?;
	FileExt::try_lock_exclusive(&lock)?;
	let tmp = PartialShard(output.join("shard.part"));
	match fs::remove_file(&tmp.0) {
		Ok(()) => {}
		Err(error) if error.kind() == io::ErrorKind::NotFound => {}
		Err(error) => return Err(error.into()),
	}
	let index = output.join("index.sqlite");
	ensure!(
		!output.join("manifest.json").try_exists()? || index.try_exists()?,
		"existing manifest is missing its SQLite index"
	);
	let mut db = Connection::open(index)?;
	db.execute_batch(SCHEMA)?;
	let local_path_hash = match input {
		Input::Local(path) => Some(format!(
			"{:x}",
			Sha256::digest(path.canonicalize()?.as_os_str().as_encoded_bytes())
		)),
		Input::Https { .. } => None,
	};
	let binding = serde_json::to_string(&(&manifest, local_path_hash))?;
	db.execute("INSERT OR IGNORE INTO source VALUES (1, ?1)", [&binding])?;
	let existing: String = db.query_row(
		"SELECT binding FROM source WHERE singleton = 1",
		[],
		|row| row.get(0),
	)?;
	ensure!(existing == binding, "split source or tier settings changed");
	let mut resume: Resume = db
		.query_row("SELECT state FROM resume WHERE singleton = 1", [], |row| {
			row.get::<_, Vec<u8>>(0)
		})
		.optional()?
		.map(|data| serde_json::from_slice(&data))
		.transpose()?
		.unwrap_or_default();
	{
		let mut query = db.prepare("SELECT manifest_entry FROM shards ORDER BY shard")?;
		for serialized in query.query_map([], |row| row.get::<_, String>(0))? {
			manifest.shards.push(serde_json::from_str(&serialized?)?);
		}
	}
	manifest.complete = resume.complete;
	publish(output, &manifest)?;
	if resume.complete {
		return Ok(manifest);
	}

	let mut reader = inflate::Reader::new(
		BufReader::with_capacity(
			128 * 1024,
			CheckedInput {
				input: opened.read(resume.point.range_start(), size)?,
				check,
			},
		),
		resume.point.clone(),
	)?;
	let first_run = manifest.shards.is_empty();
	let skip = resume
		.offset
		.checked_sub(resume.point.raw)
		.context("invalid source checkpoint")?;
	ensure!(
		io::copy(&mut reader.by_ref().take(skip), &mut io::sink())? == skip,
		"truncated source before checkpoint"
	);
	if first_run {
		ensure!(
			framing::token(&mut reader)? == Some(b'['),
			"expected source array"
		);
	}
	let mut last_ordinal = manifest
		.shards
		.last()
		.and_then(|shard| shard.last_ordinal)
		.unwrap_or(0);
	let mut record = Vec::new();
	while !resume.complete {
		let (access, source_offset) = reader.checkpoint();
		let source_access_offset = access.range_start();
		let shard = manifest.shards.len() + 1;
		let filename = format!("{shard:06}.json.zst");
		let estimate = manifest
			.shards
			.last()
			.map_or(size.saturating_sub(source_access_offset), |previous| {
				previous.compressed_bytes
			});
		ensure!(
			available(output)? >= reserve.saturating_add(estimate),
			"disk reserve reached before shard {shard} (need {estimate} bytes above the {reserve}-byte reserve)"
		);
		let file = BufWriter::with_capacity(
			128 * 1024,
			ShardFile {
				file: File::create(&tmp.0)?,
				digest: Sha256::new(),
				check,
				check_space: || available(output).map(|free| free.saturating_sub(reserve)),
			},
		);
		let mut encoder = zstd::stream::write::Encoder::new(file, policy.zstd_level)?;
		// Keep the same MT encoder mode and job boundaries at every worker count.
		encoder.multithread(workers)?;
		encoder.set_parameter(zstd::zstd_safe::CParameter::JobSize(1024 * 1024))?;
		encoder.write_all(b"[")?;
		let mut raw_bytes = 2;
		let mut bounds = Bounds::default();
		let mut count = 0;
		let tx = db.transaction()?;
		{
			let mut insert = tx.prepare_cached("INSERT INTO systems VALUES (?1, ?2, ?3, ?4)")?;
			let mut next = framing::token(&mut reader)?;
			if first_run && shard == 1 && next == Some(b']') {
				resume.complete = true;
			}
			while !resume.complete {
				check()?;
				let ordinal = last_ordinal + count + 1;
				ensure!(
					next == Some(b'{'),
					"expected system object at ordinal {ordinal}"
				);
				let fields = framing::object(&mut reader, &mut record)
					.with_context(|| format!("framing system at ordinal {ordinal}"))?;
				let id = fields
					.id64()
					.with_context(|| format!("indexing id64 at ordinal {ordinal}"))?;
				let date = stamp(fields.date)
					.with_context(|| format!("indexing date at ordinal {ordinal}"))?;
				bounds.add(id, date.as_deref(), count == 0);
				if count != 0 {
					encoder.write_all(b",")?;
					raw_bytes += 1;
				}
				encoder.write_all(&record)?;
				raw_bytes += record.len() as u64;
				count += 1;
				if policy.index_systems {
					insert.execute(params![id.to_be_bytes(), last_ordinal + count, shard, date])?;
				}
				match framing::token(&mut reader)? {
					Some(b']') => {
						resume.complete = true;
						break;
					}
					Some(b',') if Some(count) == manifest.shard_systems => break,
					Some(b',') => next = framing::token(&mut reader)?,
					_ => anyhow::bail!(
						"expected comma or closing array after ordinal {}",
						last_ordinal + count
					),
				}
			}
		}
		if resume.complete {
			ensure!(
				framing::token(&mut reader)?.is_none(),
				"trailing data after source array"
			);
		}
		encoder.write_all(b"]")?;
		let mut file = encoder.finish()?;
		file.flush()?;
		let file = file.into_parts().0;
		file.file.sync_all()?;
		let compressed_bytes = file.file.metadata()?.len();
		let entry = Shard {
			file: filename,
			first_ordinal: (count != 0).then_some(last_ordinal + 1),
			last_ordinal: (count != 0).then_some(last_ordinal + count),
			first_id64: (count != 0).then_some(bounds.first),
			last_id64: (count != 0).then_some(bounds.last),
			system_count: count,
			raw_bytes,
			compressed_bytes,
			sha256: format!("{:x}", file.digest.finalize()),
			source_offset,
			source_access_offset,
		};
		check()?;
		input.verify_local(&manifest.source)?;
		fs::rename(&tmp.0, output.join(&entry.file))?;
		File::open(output)?.sync_all()?;
		tx.execute(
			"INSERT INTO shards VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
			params![
				shard,
				count,
				(count != 0).then(|| bounds.min_id.to_be_bytes()),
				(count != 0).then(|| bounds.max_id.to_be_bytes()),
				bounds.min_date,
				bounds.max_date,
				serde_json::to_string(&entry)?
			],
		)?;
		let (point, offset) = reader.checkpoint();
		resume.point = point.clone();
		resume.offset = offset;
		tx.execute(
			"INSERT OR REPLACE INTO resume VALUES (1, ?1)",
			[serde_json::to_vec(&resume)?],
		)?;
		tx.commit()?;
		last_ordinal += count;
		manifest.shards.push(entry);
		manifest.complete = resume.complete;
		publish(output, &manifest)?;
		published(manifest.shards.last().unwrap())?;
	}
	Ok(manifest)
}

struct PartialShard(std::path::PathBuf);

impl Drop for PartialShard {
	fn drop(&mut self) {
		let _ = fs::remove_file(&self.0);
	}
}

struct CheckedInput<'a> {
	input: Box<dyn Read>,
	check: &'a dyn Fn() -> io::Result<()>,
}

impl Read for CheckedInput<'_> {
	fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
		(self.check)()?;
		self.input.read(buffer)
	}
}

struct ShardFile<'a, F> {
	file: File,
	digest: Sha256,
	check: &'a dyn Fn() -> io::Result<()>,
	check_space: F,
}

impl<F: Fn() -> io::Result<u64>> Write for ShardFile<'_, F> {
	fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
		(self.check)()?;
		if (self.check_space)()? < bytes.len() as u64 {
			return Err(io::Error::other("disk reserve reached while writing shard"));
		}
		let count = self.file.write(bytes)?;
		self.digest.update(&bytes[..count]);
		Ok(count)
	}

	fn flush(&mut self) -> io::Result<()> {
		self.file.flush()
	}
}

fn publish(output: &Path, manifest: &Manifest) -> Result<()> {
	let tmp = output.join("manifest.part");
	let mut file = BufWriter::new(File::create(&tmp)?);
	serde_json::to_writer(&mut file, manifest)?;
	file.write_all(b"\n")?;
	file.flush()?;
	file.get_ref().sync_all()?;
	fs::rename(tmp, output.join("manifest.json"))?;
	File::open(output)?.sync_all()?;
	Ok(())
}

#[cfg(test)]
mod tests;
