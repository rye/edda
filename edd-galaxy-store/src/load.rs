//! Filling an empty store from a complete dump.
use crate::{
	names::Names,
	record,
	rows::{Batch, Table},
	schema::LOAD_LOCK,
	send,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use edd_galaxy_model::spansh;
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::{
	collections::{HashMap, HashSet},
	io::BufRead,
	path::PathBuf,
	sync::{Arc, Mutex, mpsc},
	thread,
};

/// Systems in one transaction. The number of a batch follows from this, so it
/// must not change while a load is interrupted.
const BATCH: usize = 5_000;
const TASK: &str = "load";

/// What one run of a [`load()`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
	/// Batches that an earlier run had stored.
	pub skipped: u64,
	/// Batches that this run stored. A batch is up to 5,000 records of the dump.
	pub batches: u64,
	/// Systems that this run stored.
	pub systems: u64,
	/// Records that this run left out, because they could not be read or have no
	/// position. Those of the skipped batches are not counted here. The batch counts as
	/// stored all the same, so another run does not add them.
	pub rejected: u64,
}

impl std::ops::AddAssign for Loaded {
	fn add_assign(&mut self, rhs: Self) {
		self.skipped += rhs.skipped;
		self.batches += rhs.batches;
		self.systems += rhs.systems;
		self.rejected += rhs.rejected;
	}
}

/// How to read a dump. The default is one connection, every batch and no disk.
#[derive(Clone, Copy, Debug)]
pub struct LoadOptions<'a> {
	/// Connections that store batches at the same time. 0 is the same as 1.
	pub workers: usize,
	/// Take only every nth batch, which is a sample. 0 and 1 take all.
	pub every: usize,
	/// The disk to check before each batch. Without one, nothing notices a full disk
	/// early.
	pub disk: Option<&'a Disk>,
}

impl Default for LoadOptions<'_> {
	fn default() -> Self {
		Self {
			workers: 1,
			every: 1,
			disk: None,
		}
	}
}

/// Copies the records of a Spansh dump, one per line, into empty tables without
/// indexes.
///
/// Each batch is stored together with its number. If a load is interrupted, run
/// it again with the same dump, and it goes on where it stopped.
///
/// It blocks its thread until the load ends. In a program that does other things too, run
/// it on a thread for blocking work.
///
/// # Errors
/// Returns an error if the tables are missing or already have indexes, if the store belongs
/// to a pinned sync or is being finished, if a dump ends without the bracket that closes
/// it, if the input cannot be read, if the disk gets full, or if a statement fails. Records
/// that cannot be read are counted and printed to standard error.
pub async fn load(
	database: &PgConnectOptions,
	input: impl BufRead + Send,
	options: LoadOptions<'_>,
) -> Result<Loaded> {
	load_inner(database, input, options, None).await
}

/// Loads a dump that the store is bound to, and checks what earlier runs stored.
///
/// It is a step of [`baseline`](crate::baseline), which has to bind the store to `identity`
/// before. The input has one system on each line and no brackets around them. It is like
/// [`load()`] with two workers and every batch. Each batch is stored with a hash of its
/// text, and another run compares the hashes with its input.
///
/// # Errors
/// Returns the errors of [`load()`], and also an error if a record cannot be read or has no
/// position, if the store is not bound to `identity`, or if the input differs from a batch
/// that is stored.
pub async fn load_pinned(
	database: &PgConnectOptions,
	input: impl BufRead + Send,
	disk: &Disk,
	identity: &str,
) -> Result<Loaded> {
	let options = LoadOptions {
		workers: 2,
		every: 1,
		disk: Some(disk),
	};
	load_inner(database, input, options, Some(identity)).await
}

fn fingerprint(lines: &[u8]) -> String {
	format!("stream-batch {:x}", Sha256::digest(lines))
}

async fn replay(db: &mut PgConnection, identity: Option<&str>) -> Result<HashMap<i64, String>> {
	if let Some(identity) = identity {
		crate::baseline::verify(&mut *db, identity).await?;
		let rows: Vec<(i64, String)> = sqlx::query_as(
			"SELECT step, task FROM galaxy.progress WHERE task LIKE 'stream-batch %'",
		)
		.fetch_all(db)
		.await?;
		let mut saved = HashMap::new();
		for (number, digest) in rows {
			ensure!(
				saved.insert(number, digest).is_none(),
				"ambiguous stream batch {number}"
			);
		}
		return Ok(saved);
	}
	ensure!(
		!sqlx::query_scalar::<_, bool>(
			"SELECT EXISTS (SELECT FROM galaxy.progress WHERE task LIKE 'full-sync %')"
		)
		.fetch_one(&mut *db)
		.await?,
		"the store belongs to a pinned sync; resume it with the original command"
	);

	Ok(HashMap::new())
}

async fn load_inner(
	database: &PgConnectOptions,
	input: impl BufRead + Send,
	options: LoadOptions<'_>,
	identity: Option<&str>,
) -> Result<Loaded> {
	let LoadOptions {
		workers,
		every,
		disk,
	} = options;
	let mut db = PgConnection::connect_with(database).await?;
	lock(&mut db).await?;
	let (installed, indexed): (bool, bool) = sqlx::query_as(
		"SELECT to_regclass('galaxy.progress') IS NOT NULL,
			to_regclass('galaxy.system_cell') IS NOT NULL",
	)
	.fetch_one(&mut db)
	.await?;
	ensure!(installed, "create the tables first");
	ensure!(!indexed, "the store is already in use");
	let hashes = replay(&mut db, identity).await?;
	let pinned = identity.is_some();
	during_load(&mut db).await?;
	let done: Vec<i64> = sqlx::query_scalar("SELECT step FROM galaxy.progress WHERE task = $1")
		.bind(TASK)
		.fetch_all(&mut db)
		.await?;
	let done: HashSet<i64> = done.into_iter().collect();

	let (sender, receiver) = mpsc::sync_channel::<(i64, Vec<u8>)>(workers);
	let receiver = Arc::new(Mutex::new(receiver));
	// Buffers go back and forth. New ones would cost more than reading does.
	let (giver, returned) = mpsc::channel::<Vec<u8>>();
	let result = thread::scope(|scope| {
		let threads: Vec<_> = (0..workers.max(1))
			.map(|_| {
				let giver = giver.clone();
				let receiver = Arc::clone(&receiver);
				scope.spawn(move || work(database, &receiver, &giver, disk, pinned))
			})
			.collect();
		// Sending fails when the last worker stops, and does not wait forever.
		drop(receiver);
		let mut dump = Dump::new(input);
		dump.pinned = pinned;
		let mut lines = Vec::new();
		let mut total = Loaded::default();
		let mut end = Ok(());
		for number in 0.. {
			match dump.batch(&mut lines) {
				Ok(true) => {}
				Ok(false) => break,
				Err(error) => {
					end = Err(error);
					break;
				}
			}
			if usize::try_from(number)? % every.max(1) != 0 {
				continue;
			}
			if done.contains(&number) {
				if pinned && hashes.get(&number) != Some(&fingerprint(&lines)) {
					end = Err(anyhow!(
						"stream batch {number} differs from the committed input. Refusing to verify this store"
					));
					break;
				}
				total.skipped += 1;
			} else {
				let next = returned.try_recv().unwrap_or_default();
				if sender
					.send((number, std::mem::replace(&mut lines, next)))
					.is_err()
				{
					// Every worker has stopped, and one of them says why.
					break;
				}
			}
		}
		drop(sender);
		for thread in threads {
			total += thread
				.join()
				.map_err(|_panic| anyhow!("a worker panicked"))??;
		}
		// Only now it is known that the batches before the end are stored.
		end.map(|()| total)
	});
	// The workers had the lock too, so it does not matter if this one was lost.
	let _ = unlock(&mut db).await;
	let _ = db.close().await;
	result
}

/// Reads the lines of a dump in batches, and notices if the dump was cut off.
struct Dump<R> {
	input: R,
	/// Whether the first line opened an array. Files with only the records have no
	/// brackets, so nothing tells whether they are complete.
	is_array: Option<bool>,
	is_closed: bool,
	pinned: bool,
}

impl<R: BufRead> Dump<R> {
	fn new(input: R) -> Self {
		Self {
			input,
			is_array: None,
			is_closed: false,
			pinned: false,
		}
	}

	/// Puts the next batch into `lines`, or returns false at the end. The last batch
	/// of a dump that was cut off is an error, because if it were stored, the next
	/// run would pass over the rest of it.
	fn batch(&mut self, lines: &mut Vec<u8>) -> Result<bool> {
		lines.clear();
		let mut found = 0;
		while found < BATCH && self.input.read_until(b'\n', lines)? > 0 {
			found += 1;
			// Only pinned input has its own framing and bounded records.
			// Split deterministically at a record boundary on large systems.
			if self.pinned && lines.len() >= 16 << 20 {
				break;
			}
		}
		let text = lines.trim_ascii();
		let is_array = *self.is_array.get_or_insert_with(|| {
			text.split(|&byte| byte == b'\n')
				.next()
				.is_some_and(is_open)
		});
		if let Some(last) = text.rsplit(|&byte| byte == b'\n').next()
			&& !text.is_empty()
		{
			self.is_closed = last.trim_ascii() == b"]";
		}
		let is_last = found < BATCH || !lines.ends_with(b"\n");
		if is_array && is_last && !self.is_closed {
			bail!(
				"the dump was cut off: it ends without the bracket that closes it. The batches \
				before its end are stored. Run the load again with the complete dump"
			);
		}
		Ok(found > 0)
	}
}

fn is_open(line: &[u8]) -> bool {
	line.trim_ascii() == b"["
}

/// Keeps [`finish_load`](crate::finish_load) out while the session loads. Every
/// worker holds the lock as well, so it lasts as long as any of them.
async fn lock(db: &mut PgConnection) -> Result<()> {
	let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock_shared($1)")
		.bind(LOAD_LOCK)
		.fetch_one(db)
		.await?;
	ensure!(
		locked,
		"the store is being finished after a load, or being installed"
	);
	Ok(())
}

/// Lets go of the lock before the server has noticed the end of the session.
async fn unlock(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SELECT pg_advisory_unlock_shared($1)")
		.bind(LOAD_LOCK)
		.execute(db)
		.await?;
	Ok(())
}

/// The tables that get nearly all rows of a dump.
const LARGE: [&str; 5] = ["system", "body", "ring", "body_signal", "market"];

/// Has new pages frozen while they are still in memory, in large steps, so that
/// the vacuum at the end need not write every page again. Statistics can wait,
/// because collecting them reads all over the table.
async fn during_load(db: &mut PgConnection) -> Result<()> {
	for table in LARGE {
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"ALTER TABLE galaxy.{table} SET (autovacuum_freeze_min_age = 0,
				autovacuum_vacuum_insert_threshold = 2000000, autovacuum_vacuum_insert_scale_factor = 0,
				autovacuum_analyze_threshold = 2000000000)"
		)))
		.execute(&mut *db)
		.await?;
	}
	Ok(())
}

/// Gives the tables the settings for everyday use after a load.
///
/// [`finish_load`](crate::finish_load) does it too. Call it alone only if you want nothing
/// else of what that does.
///
/// # Errors
/// Returns an error if a statement fails.
pub async fn after_load(db: &mut PgConnection) -> Result<()> {
	for table in LARGE {
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"ALTER TABLE galaxy.{table} RESET (autovacuum_freeze_min_age,
				autovacuum_vacuum_insert_threshold, autovacuum_analyze_threshold);
			ALTER TABLE galaxy.{table} SET (autovacuum_vacuum_insert_scale_factor = 0.02)"
		)))
		.execute(&mut *db)
		.await?;
	}
	Ok(())
}

/// The disk of a database server on this machine, and how much has to stay free.
#[derive(Debug)]
pub struct Disk {
	path: PathBuf,
	reserve: u64,
}

impl Disk {
	/// The disk that a path on this machine is on. `reserve` is in bytes.
	///
	/// Unlike [`Disk::find`] this asks the server nothing, so the login needs no special
	/// rights.
	#[must_use]
	pub fn new(path: PathBuf, reserve: u64) -> Self {
		Self { path, reserve }
	}

	/// Finds the disk with the data of the server. `None` if this machine does not have
	/// that path, as when the server is on another one. `reserve` is in bytes.
	///
	/// # Errors
	/// Returns an error if the server does not say where its data is. A login needs a
	/// special right to ask for it.
	pub async fn find(db: &mut PgConnection, reserve: u64) -> Result<Option<Self>> {
		let path: String = sqlx::query_scalar("SELECT current_setting('data_directory')")
			.fetch_one(db)
			.await?;
		let path = PathBuf::from(path);
		Ok(path.exists().then_some(Self { path, reserve }))
	}

	/// Checks that the disk has at least the reserve free.
	///
	/// # Errors
	/// Returns an error if less than the reserve is free, or if the disk cannot be
	/// read.
	pub fn check(&self) -> Result<()> {
		let free = fs2::available_space(&self.path)
			.with_context(|| format!("cannot read the free space of {}", self.path.display()))?;
		ensure!(
			free >= self.reserve,
			"only {free} bytes are free, and {} have to stay free",
			self.reserve
		);
		Ok(())
	}
}

type Work = Mutex<mpsc::Receiver<(i64, Vec<u8>)>>;

fn work(
	options: &PgConnectOptions,
	batches: &Work,
	giver: &mpsc::Sender<Vec<u8>>,
	disk: Option<&Disk>,
	pinned: bool,
) -> Result<Loaded> {
	let runtime = tokio::runtime::Builder::new_current_thread()
		.enable_all()
		.build()?;
	// After a crash a load repeats the batches that were not on disk yet, so a
	// commit need not wait for it. Other programs then wait less for the log.
	let options = options.clone().options([("synchronous_commit", "off")]);
	let mut db = runtime.block_on(PgConnection::connect_with(&options))?;
	runtime.block_on(lock(&mut db))?;
	let mut names = Names::default();
	let mut loaded = Loaded::default();
	loop {
		let next = batches
			.lock()
			.map_err(|_poisoned| anyhow!("another worker panicked"))?
			.recv();
		let Ok((number, lines)) = next else {
			// Every batch is stored, also if this fails.
			let _ = runtime.block_on(unlock(&mut db));
			return Ok(loaded);
		};
		if let Some(disk) = disk {
			disk.check()?;
		}
		let mut reports = Vec::with_capacity(BATCH);
		for line in lines.split(|&byte| byte == b'\n') {
			let line = record(line);
			if line.is_empty() {
				continue;
			}
			match spansh::read(line) {
				Ok(report) if report.position.is_some() => reports.push(report),
				Ok(report) => {
					loaded.rejected += 1;
					eprintln!(
						"warning: batch {number}: left out system {}, because it has no position",
						report.address
					);
				}
				Err(error) => {
					loaded.rejected += 1;
					eprintln!(
						"warning: batch {number}: left out a record that cannot be read: {error:#}"
					);
				}
			}
		}
		ensure!(
			!pinned || loaded.rejected == 0,
			"refusing rejected rows in pinned batch {number}"
		);
		let hash = pinned.then(|| fingerprint(&lines));
		// The reader may be done already.
		let _ = giver.send(lines);
		runtime
			.block_on(async {
				// Committed at once, so that workers seldom wait for each other.
				let mut tx = db.begin().await?;
				names.resolve(&mut tx, &mut reports).await?;
				tx.commit().await?;
				let mut batch = Batch::new();
				for report in &reports {
					batch.add(report, &names);
				}
				let mut tx = db.begin().await?;
				for table in Table::ALL.into_iter().filter(|table| table.is_stored()) {
					let columns = table.columns().join(", ");
					let name = format!("galaxy.{} ({columns})", table.name());
					send(&mut tx, &name, batch.rows(table)).await?;
				}
				if let Some(hash) = hash {
					sqlx::query("INSERT INTO galaxy.progress (task, step) VALUES ($1, $2)")
						.bind(hash)
						.bind(number)
						.execute(&mut *tx)
						.await?;
				}
				sqlx::query("INSERT INTO galaxy.progress (task, step) VALUES ($1, $2)")
					.bind(TASK)
					.bind(number)
					.execute(&mut *tx)
					.await?;
				tx.commit().await?;
				anyhow::Ok(())
			})
			.with_context(|| format!("failed to load batch {number}"))?;
		loaded.batches += 1;
		loaded.systems += reports.len() as u64;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn pinned_batches_split_only_between_records_and_replay_exact_bytes() -> Result<()> {
		let mut input = vec![b'x'; 16 << 20];
		input.extend_from_slice(b"end\nsecond\n");
		let mut source = Dump::new(&input[..]);
		source.pinned = true;
		let mut lines = Vec::new();
		assert!(source.batch(&mut lines)?);
		assert!(lines.ends_with(b"end\n"));
		assert!(source.batch(&mut lines)?);
		assert_eq!(lines, b"second\n");
		assert_ne!(fingerprint(&lines), fingerprint(b"Second\n"));
		assert!(!source.batch(&mut lines)?);
		Ok(())
	}

	/// The number of lines in each batch, and whether the input was accepted.
	fn batches(input: &[u8]) -> (Vec<usize>, bool) {
		let (mut dump, mut lines, mut sizes) = (Dump::new(input), Vec::new(), Vec::new());
		loop {
			match dump.batch(&mut lines) {
				Ok(true) => sizes.push(lines.split_inclusive(|&byte| byte == b'\n').count()),
				Ok(false) => return (sizes, true),
				Err(error) => {
					assert!(error.to_string().contains("cut off"));
					return (sizes, false);
				}
			}
		}
	}

	#[test]
	fn the_end_of_a_dump_that_was_cut_off_is_not_a_batch() {
		let records = |count| "{},\n".repeat(count);
		for (input, sizes, is_accepted) in [
			(String::new(), vec![], true),
			("[\n]\n".into(), vec![2], true),
			("[\n{}\n]".into(), vec![3], true),
			(format!("[\n{}]\n\n", records(10)), vec![13], true),
			(format!("[\n{}]\n", records(BATCH)), vec![BATCH, 2], true),
			(format!("[\n{}]\n", records(BATCH - 2)), vec![BATCH], true),
			(format!("[\r\n{}]\r\n", records(1)), vec![3], true),
			// Cut between two records, in one, and at the end of a batch.
			("[\n".into(), vec![], false),
			(format!("[\n{}", records(10)), vec![], false),
			(format!("[\n{}{{\"a\"", records(10)), vec![], false),
			(format!("[\n{}", records(BATCH)), vec![BATCH], false),
			(format!("[\n{}", records(BATCH - 1)), vec![BATCH], false),
			(format!("[\n{}{{", records(BATCH - 2)), vec![], false),
			// Only records, without the brackets.
			(records(10), vec![10], true),
			(records(BATCH + 1), vec![BATCH, 1], true),
			("{}".into(), vec![1], true),
		] {
			let start = &input[..input.len().min(20)];
			let found = batches(input.as_bytes());
			assert_eq!(
				found,
				(sizes, is_accepted),
				"{} bytes: {start:?}",
				input.len()
			);
		}
	}

	#[test]
	fn a_disk_is_checked_without_a_server() {
		let here = std::env::temp_dir();
		Disk::new(here.clone(), 0).check().unwrap();
		let full = Disk::new(here.clone(), u64::MAX).check().unwrap_err();
		assert!(full.to_string().contains("have to stay free"), "{full}");
		let missing = Disk::new(here.join("eddington/no/such/place"), 0).check();
		assert!(missing.unwrap_err().to_string().contains("no/such/place"));
	}
}
