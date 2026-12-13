//! Headless source engine. No schema installation, transport capture or activation.
use anyhow::{Context, Result, ensure};
use edda_galaxy::tiered::{self, import_protocol as ip, markets};
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use edda_galaxy_contract::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	fs::File,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
};
#[path = "tiered_import_checkpoint.rs"]
mod checkpoint;
#[path = "tiered_import_recovery.rs"]
mod recovery;
#[path = "tiered_import_source.rs"]
mod source;
use source::{Preflight, SourceRecord};
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);
impl Cancel {
	pub fn cancel(&self) {
		self.0.store(true, Ordering::Relaxed);
	}
	pub fn check(&self) -> Result<()> {
		ensure!(!self.0.load(Ordering::Relaxed), "source engine cancelled");
		Ok(())
	}
}
#[derive(Clone)]
pub struct Config {
	pub source: PathBuf,
	pub report: PathBuf,
	pub checkpoint_dir: PathBuf,
	pub ledger: PathBuf,
	pub database_url: String,
	pub world: World,
	pub batch_records: usize,
	pub batch_bytes: usize,
	pub replace_scratch_lease: bool,
}
impl Config {
	fn validate(&self) -> Result<()> {
		ensure!(
			(1..=1024).contains(&self.batch_records)
				&& (1..=8 * 1024 * 1024).contains(&self.batch_bytes),
			"source batch limits exceed contract"
		);
		Ok(())
	}
}
#[derive(Default)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "the flags independently target distinct synthetic interruption boundaries"
)]
pub struct Hooks {
	/// Synthetic proof injection only; not exposed by the command.
	pub stop_after: Option<u64>,
	pub fail_before_commit: bool,
	pub fail_after_commit: bool,
	pub fail_after_eof_commit: bool,
	pub cancel_before_eof_commit: bool,
	pub cancel_after_eof_commit: bool,
	pub cancel_terminal_publication: bool,
	pub pause_before_commit: Option<tokio::sync::mpsc::Sender<()>>,
}
#[derive(Serialize)]
pub struct Receipt {
	pub binding_hash: String,
	pub already_terminal: bool,
	pub progress: ip::RunProgress,
	pub source_integrity_verified: bool,
	pub decompressed_bytes: Option<u64>,
}
fn binding(config: &Config, report: &Preflight) -> Result<ip::SourceRunBinding> {
	let b = ip::SourceRunBinding {
		source: ImportBinding {
			artifact_sha256: report.sha.clone(),
			contract: VERSION.into(),
			contract_fingerprint: contract_fingerprint()?,
			parser: crate::parser::VERSION.into(),
			classifier: CLASSIFIER.into(),
			transformation: tiered::SPANSH_TRANSFORMATION.into(),
			world: config.world,
			index_scope: Scope::DumpWide,
			detail_scope: Scope::Region18,
		},
		stage_contract: ip::VERSION.into(),
		stage_fingerprint: ip::fingerprint()?,
		parser_sha256: ip::PARSER_SHA256.to_owned(),
		adapter_sha256: ip::adapter_fingerprint()?,
		artifact_bytes: report.length,
	};
	b.validate()?;
	Ok(b)
}
struct Prepared {
	outcome: ip::RecordOutcome,
	write: WriteInput,
	size: usize,
}
enum WriteInput {
	None,
	Index(Box<(DirectoryEntry, DirectoryEvidence)>),
	Details(Box<CanonicalInput>),
}
impl WriteInput {
	fn borrowed(&self) -> Option<tiered::SourceWrite<'_>> {
		match self {
			Self::None => None,
			Self::Index(pair) => Some(tiered::SourceWrite::Index(&pair.0, &pair.1)),
			Self::Details(d) => Some(tiered::SourceWrite::Details(d)),
		}
	}
}
fn prepare(record: &SourceRecord, config: &Config, report: &Preflight) -> Result<Prepared> {
	let classification = source::classify(&record.raw);
	let selected = classification == ip::Classification::Selected;
	let address = tiered::spansh_system_key(&record.raw, config.world)
		.ok()
		.map(|k| k.address);
	let mut outcome = ip::RecordOutcome {
		ordinal: record.meta.ordinal,
		address,
		raw_record_sha256: record.meta.original_object_sha256.clone(),
		classification,
		index_reason: None,
		detail_reason: None,
	};
	let directory = tiered::spansh_directory_with_raw_digest(
		&record.raw,
		config.world,
		Some(&report.sha),
		&record.meta.original_object_sha256,
	);
	let write = if classification == ip::Classification::InvalidUnlocated {
		outcome.index_reason = Some(ip::DeferralReason::Unlocated);
		WriteInput::None
	} else if let Ok((directory, evidence)) = directory {
		if selected {
			if let Ok(input) = tiered::spansh_record_with_raw_digest(
				&record.raw,
				config.world,
				Some(&report.sha),
				&record.meta.original_object_sha256,
			) {
				WriteInput::Details(Box::new(input))
			} else {
				outcome.detail_reason = Some(ip::DeferralReason::DetailRejected);
				WriteInput::Index(Box::new((directory, evidence)))
			}
		} else {
			WriteInput::Index(Box::new((directory, evidence)))
		}
	} else {
		outcome.index_reason = Some(ip::DeferralReason::DirectoryRejected);
		WriteInput::None
	};
	if selected && outcome.index_reason.is_some() {
		outcome.detail_reason = Some(ip::DeferralReason::IndexDependency);
	}
	let canonical = write
		.borrowed()
		.map(|v| encoded_bytes(&v, MAX_SYSTEM_BYTES))
		.transpose()?
		.unwrap_or(0);
	let size = canonical
		.checked_add(record.meta.original_object_bytes.try_into()?)
		.context("source batch byte overflow")?;
	ensure!(
		size <= MAX_SYSTEM_BYTES,
		"indivisible source plus canonical input exceeds bound"
	);
	Ok(Prepared {
		outcome,
		write,
		size,
	})
}
fn charges(path: &Path) -> Result<markets::VerifiedCharges> {
	tiered::load_market_ledger(path)
}
async fn now(db: &mut PgConnection) -> Result<String> {
	Ok(sqlx::query_scalar(
		"SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(db)
	.await?)
}
async fn admission_probe(db: &mut PgConnection, path: &Path) -> Result<()> {
	markets::audit_allocation(db, &charges(path)?).await?;
	Ok(())
}
#[derive(Clone, Copy)]
struct Run<'a> {
	config: &'a Config,
	report: &'a Preflight,
	file: &'a File,
	binding: &'a ip::SourceRunBinding,
	hash: &'a str,
	files: &'a checkpoint::Files,
	hooks: &'a Hooks,
	cancel: &'a Cancel,
}

async fn apply_batch(
	db: &mut PgConnection,
	run: &Run<'_>,
	progress: &ip::RunProgress,
	batch: &[Prepared],
) -> Result<ip::RunProgress> {
	let Run {
		config,
		report,
		file: source_file,
		hash,
		hooks,
		..
	} = *run;
	let mut next = progress.clone();
	let ledger = charges(&config.ledger)?;
	let clock = now(db).await?;
	let mut tx = db.begin().await?;
	recovery::tripwire(&mut tx).await?;
	// R17: acquire MARKET/admission first without unresolved fresh-system FKs.
	markets::ingest_tx(&mut tx, &[], &clock, &ledger, None).await?;
	let writes: Vec<_> = batch.iter().filter_map(|r| r.write.borrowed()).collect();
	if !writes.is_empty() {
		let reports = tiered::ingest_source_batch_tx(&mut tx, &writes).await?;
		ensure!(
			reports.len() == writes.len(),
			"source storage report count mismatch"
		);
		for (write, stored) in writes.iter().zip(reports) {
			ensure!(
				stored.detail_written == matches!(write, tiered::SourceWrite::Details(_)),
				"source detail application mismatch"
			);
			// One indivisible observation per call is within the frozen 4096-count
			// and 8 MiB group ceilings; backend enforces logical/physical 2 MiB caps.
			for observation in stored.pending_commerce {
				let clock = now(&mut tx).await?;
				let result = markets::ingest_tx(
					&mut tx,
					std::slice::from_ref(&observation),
					&clock,
					&ledger,
					None,
				)
				.await?;
				for disposition in result.dispositions {
					next.markets.record(disposition)?;
				}
			}
		}
	}
	for row in batch {
		next.accounting =
			recovery::apply(&mut tx, &next.accounting, &row.outcome, hash, true).await?;
	}
	recovery::save(&mut tx, hash, &next).await?;
	recovery::tripwire(&mut tx).await?;
	let ledger = charges(&config.ledger)?;
	let clock = now(&mut tx).await?;
	markets::ingest_tx(&mut tx, &[], &clock, &ledger, None).await?;
	report.check(source_file, &config.source)?;
	if let Some(ready) = &hooks.pause_before_commit {
		ready
			.send(())
			.await
			.map_err(|_| anyhow::anyhow!("synthetic pause observer stopped"))?;
		std::future::pending::<()>().await;
	}
	if hooks.fail_before_commit {
		anyhow::bail!("synthetic interruption before outer commit");
	}
	run.cancel.check()?;
	tx.commit().await?;
	run.cancel.check()?;
	Ok(next)
}
async fn flush(
	db: &mut PgConnection,
	run: &Run<'_>,
	progress: &mut ip::RunProgress,
	batch: &mut Vec<Prepared>,
) -> Result<()> {
	let Run {
		binding,
		files,
		hooks,
		..
	} = *run;
	if batch.is_empty() {
		return Ok(());
	}
	*progress = apply_batch(db, run, progress, batch).await?;
	batch.clear();
	if hooks.fail_after_commit {
		anyhow::bail!("synthetic interruption after DB commit before file checkpoint");
	}
	run.cancel.check()?;
	files.publish(binding, progress)?;
	run.cancel.check()?;
	Ok(())
}
async fn body(db: &mut PgConnection, run: &Run<'_>, cancel: Cancel) -> Result<Receipt> {
	let Run {
		config,
		report,
		file,
		binding,
		hash,
		files,
		..
	} = *run;
	admission_probe(db, &config.ledger).await?;
	let mut progress =
		recovery::initialize(db, binding, hash, files, config.replace_scratch_lease).await?;
	let prefix = progress.accounting.scanned_records;

	let mut reader = source::Reader::start(file.try_clone()?, config, report, cancel.clone());
	let result = consume(db, run, &mut progress, &mut reader, cancel.clone(), prefix).await;
	match result {
		Err(error) => {
			reader.stop().await;
			Err(error)
		}
		Ok(false) => {
			reader.stop().await;
			Ok(Receipt {
				binding_hash: hash.into(),
				already_terminal: false,
				progress,
				source_integrity_verified: false,
				decompressed_bytes: None,
			})
		}
		Ok(true) => {
			let proof = reader
				.finish()
				.await
				.context("source traversal integrity failed; EOF not published")?;
			ensure!(
				proof.records == progress.accounting.scanned_records,
				"reader/progress ordinal mismatch"
			);
			report.check(file, &config.source)?;
			let ledger = charges(&config.ledger)?;
			let clock = now(db).await?;
			let mut tx = db.begin().await?;
			recovery::tripwire(&mut tx).await?;
			markets::ingest_tx(&mut tx, &[], &clock, &ledger, None).await?;
			cancel.check()?;
			progress.accounting.parser_eof = true;
			progress.accounting.decompressor_eof = true;
			recovery::save(&mut tx, hash, &progress).await?;
			recovery::tripwire(&mut tx).await?;
			report.check(file, &config.source)?;
			if run.hooks.cancel_before_eof_commit {
				cancel.cancel();
			}
			cancel.check()?;
			tx.commit().await?;
			if run.hooks.cancel_after_eof_commit {
				cancel.cancel();
			}
			cancel.check()?;
			if run.hooks.fail_after_eof_commit {
				anyhow::bail!(
					"synthetic interruption after final DB commit before receipt publication"
				);
			}
			cancel.check()?;
			files.publish(binding, &progress)?;
			cancel.check()?;
			Ok(Receipt {
				binding_hash: hash.into(),
				already_terminal: false,
				progress,
				source_integrity_verified: true,
				decompressed_bytes: Some(proof.decompressed_bytes),
			})
		}
	}
}
#[expect(
	clippy::too_many_lines,
	reason = "recovery accounting must precede new batches and EOF verification must precede the terminal write"
)]
async fn consume(
	db: &mut PgConnection,
	run: &Run<'_>,
	progress: &mut ip::RunProgress,
	reader: &mut source::Reader,
	cancel: Cancel,
	prefix: u64,
) -> Result<bool> {
	let Run {
		config,
		report,
		hash,
		hooks,
		..
	} = *run;
	let mut rebuilt = Accounting::default();
	let mut prefix_records = 0usize;
	let mut prefix_bytes = 0u64;
	let mut prefix_checked = std::time::Instant::now();
	let mut gated = false;
	let mut batch = Vec::new();
	let mut bytes = 2usize;
	if prefix == 0 {
		ip::verify_rebuilt_accounting(
			&progress.accounting,
			&rebuilt,
			recovery::witness_count(db, hash).await?,
		)?;
		gated = true;
	}
	if hooks.stop_after == Some(0) {
		return Ok(false);
	}
	loop {
		let record = tokio::select! {r=reader.receiver.recv()=>r,()=wait_cancel(&cancel)=>anyhow::bail!("source engine cancelled")};
		let Some(record) = record else { break };
		cancel.check()?;
		if record.meta.ordinal <= prefix {
			prefix_records += 1;
			prefix_bytes = prefix_bytes
				.checked_add(record.meta.original_object_bytes)
				.context("prefix byte counter overflow")?;
			if prefix_records >= config.batch_records
				|| prefix_bytes >= config.batch_bytes as u64
				|| prefix_checked.elapsed() >= std::time::Duration::from_secs(30)
			{
				admission_probe(db, &config.ledger).await?;
				recovery::tripwire(db).await?;
				prefix_records = 0;
				prefix_bytes = 0;
				prefix_checked = std::time::Instant::now();
			}
			let witness = recovery::witness(db, hash, record.meta.ordinal).await?;
			let outcome = ip::reconstruct(
				record.meta.ordinal,
				tiered::spansh_system_key(&record.raw, config.world)
					.ok()
					.map(|k| k.address),
				record.meta.original_object_sha256,
				source::classify(&record.raw),
				witness.as_ref(),
			)?;
			let mut tx = db.begin().await?;
			rebuilt = recovery::apply(&mut tx, &rebuilt, &outcome, hash, false).await?;
			tx.commit().await?;
			if outcome.ordinal == prefix {
				ip::verify_rebuilt_accounting(
					&progress.accounting,
					&rebuilt,
					recovery::witness_count(db, hash).await?,
				)?;
				admission_probe(db, &config.ledger).await?;
				gated = true;
			}
			continue;
		}
		ensure!(gated, "source prefix ended before mandatory recovery gate");
		let row = prepare(&record, config, report)?;
		if !batch.is_empty()
			&& (batch.len() == config.batch_records
				|| bytes.checked_add(row.size + 1).context("batch overflow")? > config.batch_bytes)
		{
			flush(db, run, progress, &mut batch).await?;
			bytes = 2;
		}
		bytes = bytes.checked_add(row.size + 1).context("batch overflow")?;
		ensure!(
			bytes <= MAX_SYSTEM_BYTES,
			"indivisible batch input exceeds cap"
		);
		let ordinal = row.outcome.ordinal;
		batch.push(row);
		if hooks.stop_after.is_some_and(|limit| ordinal >= limit) {
			flush(db, run, progress, &mut batch).await?;
			return Ok(false);
		}
	}
	ensure!(gated, "source is shorter than committed prefix");
	// EOF integrity must be joined before the pending final batch is written.
	// Reader.finish consumes the handle, so the pending batch is returned via a
	// separate gate below: task result is observed here without dropping reader.
	let proof = reader.verify().await?;
	let pending = batch
		.iter()
		.filter(|r| r.outcome.index_reason.is_none())
		.count() as u64;
	report.verify_totals(
		proof,
		progress
			.accounting
			.index_committed_records
			.checked_add(pending)
			.context("pending index accounting overflow")?,
	)?;
	flush(db, run, progress, &mut batch).await?;
	Ok(true)
}
async fn wait_cancel(cancel: &Cancel) {
	while cancel.check().is_ok() {
		tokio::time::sleep(std::time::Duration::from_millis(25)).await;
	}
}

pub async fn execute(
	db: &mut PgConnection,
	config: &Config,
	cancel: Cancel,
	hooks: &Hooks,
) -> Result<Receipt> {
	config.validate()?;
	let report = Preflight::load(&config.report)?;
	let binding = binding(config, &report)?;
	let hash = semantic_hash(&binding)?;
	let files = checkpoint::Files::open(&config.checkpoint_dir)?;
	let database: String = sqlx::query_scalar("SELECT current_database()")
		.fetch_one(&mut *db)
		.await?;
	ensure!(
		!["postgres", "template0", "template1"].contains(&database.as_str()),
		"maintenance database refused"
	);
	let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
		.bind(ip::IMPORT_ADVISORY_LOCK)
		.fetch_one(&mut *db)
		.await?;
	ensure!(locked, "another import session holds exclusion");
	let result = async {
		tiered::audit_tiered(db).await?;
		let version: i32 = sqlx::query_scalar("SELECT max(version) FROM edda_galaxy_v1.migration")
			.fetch_one(&mut *db)
			.await?;
		ensure!(
			version >= 40,
			"source engine requires audited schema >=0040"
		);
		cancel.check()?;
		// Terminal receipt repair is metadata-only and precedes any source open.
		let progress = recovery::load(db, &binding, &hash, &files).await?;
		if progress.accounting.parser_eof && progress.accounting.decompressor_eof {
			report.verify_terminal(&progress.accounting)?;
			admission_probe(db, &config.ledger).await?;
			if hooks.cancel_terminal_publication {
				cancel.cancel();
			}
			cancel.check()?;
			files.publish(&binding, &progress)?;
			cancel.check()?;
			return Ok(Receipt {
				binding_hash: hash.clone(),
				already_terminal: true,
				progress,
				source_integrity_verified: true,
				decompressed_bytes: None,
			});
		}
		let file = report.open(&config.source)?;
		let run = Run {
			config,
			report: &report,
			file: &file,
			binding: &binding,
			hash: &hash,
			files: &files,
			hooks,
			cancel: &cancel,
		};
		body(db, &run, cancel.clone()).await
	}
	.await;
	let unlock = sqlx::query("SELECT pg_advisory_unlock($1)")
		.bind(ip::IMPORT_ADVISORY_LOCK)
		.execute(db)
		.await;
	match result {
		Err(e) => Err(e),
		Ok(value) => {
			unlock?;
			Ok(value)
		}
	}
}
// This boundary owns the connection: dropping a borrowed SQL future alone
// leaves its blocked query on the socket. Never run unlock/rollback SQL behind
// that query on cancellation, or return the connection to a pool.
async fn execute_owned(
	mut db: PgConnection,
	config: &Config,
	cancel: Cancel,
	hooks: &Hooks,
) -> Result<Receipt> {
	let result = tokio::select! {
		biased;
		() = wait_cancel(&cancel) => Err(anyhow::anyhow!("source engine cancelled")),
		r = async {
			cancel.check()?;
			sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'")
				.execute(&mut db).await?;
			execute(&mut db, config, cancel.clone(), hooks).await
		} => r,
	};
	// A commit may already have won the race. Its durable DB progress stays
	// authoritative; refuse success/file publication rather than undoing it.
	let result = cancel.check().and(result);
	let closed = db.close_hard().await;
	match result {
		Err(error) => Err(error),
		Ok(receipt) => {
			closed?;
			cancel.check()?;
			Ok(receipt)
		}
	}
}
pub async fn run(config: Config, cancel: Cancel) -> Result<Receipt> {
	let db = tokio::select! {
		biased;
		() = wait_cancel(&cancel) => anyhow::bail!("source engine cancelled"),
		r = async {
			let options = edda_pg_session::connect_options(Some(&config.database_url))?;
			PgConnection::connect_with(&options).await
		} => r?,
	};
	execute_owned(db, &config, cancel, &Hooks::default()).await
}
#[cfg(test)]
#[path = "tiered_import_tests.rs"]
mod tests;
