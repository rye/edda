//! Filling an empty store from a complete dump.
use crate::{
	names::Names,
	record,
	rows::{Batch, Table},
	schema::LOAD_LOCK,
	send,
};
use anyhow::{Context, Result, anyhow, ensure};
use edd_galaxy_model::spansh;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::{
	collections::HashSet,
	io::BufRead,
	path::PathBuf,
	sync::{Arc, Mutex, mpsc},
	thread,
};

/// Systems in one transaction. The number of a batch follows from this, so it
/// must not change while a load is interrupted.
const BATCH: usize = 5_000;
const TASK: &str = "load";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
	/// Batches that an earlier run had stored.
	pub skipped: u64,
	pub batches: u64,
	pub systems: u64,
	pub rejected: u64,
}

impl std::ops::AddAssign for Loaded {
	fn add_assign(&mut self, other: Self) {
		self.skipped += other.skipped;
		self.batches += other.batches;
		self.systems += other.systems;
		self.rejected += other.rejected;
	}
}

/// Copies the records of a Spansh dump, one per line, into empty tables without
/// indexes. With `every` above 1 it takes only every nth batch, which is a sample.
///
/// Each batch is stored together with its number. If a load is interrupted, run
/// it again with the same dump, and it goes on where it stopped.
///
/// # Errors
/// Returns an error if the tables already have indexes, if the store is being
/// finished, if the input cannot be read, if the disk gets full, or if a statement
/// fails. Records that cannot be read are counted and printed to standard error.
pub async fn load(
	options: &PgConnectOptions,
	input: impl BufRead + Send,
	workers: usize,
	every: usize,
	disk: Option<&Disk>,
) -> Result<Loaded> {
	load_inner(options, input, workers, every, disk, None).await
}

/// Load canonical one-system-per-line input, with no framing lines or sampling.
/// Batch numbers refer only to this pinned stream.
///
/// # Errors
/// As for [`load`]. Also refuses to mix in progress from a different stream.
pub async fn load_pinned(
	options: &PgConnectOptions,
	input: impl BufRead + Send,
	disk: &Disk,
	identity: &str,
) -> Result<Loaded> {
	load_inner(options, input, 2, 1, Some(disk), Some(identity)).await
}

async fn load_inner(
	options: &PgConnectOptions,
	mut input: impl BufRead + Send,
	workers: usize,
	every: usize,
	disk: Option<&Disk>,
	identity: Option<&str>,
) -> Result<Loaded> {
	let mut db = PgConnection::connect_with(options).await?;
	lock(&mut db).await?;
	let (installed, indexed): (bool, bool) = sqlx::query_as(
		"SELECT to_regclass('galaxy.progress') IS NOT NULL,
			to_regclass('galaxy.system_cell') IS NOT NULL",
	)
	.fetch_one(&mut db)
	.await?;
	ensure!(installed, "create the tables first");
	ensure!(!indexed, "the store is already in use");
	if let Some(identity) = identity {
		crate::baseline::bind(&mut db, identity, false).await?;
	} else {
		ensure!(
			!sqlx::query_scalar::<_, bool>(
				"SELECT EXISTS (SELECT FROM galaxy.progress WHERE task LIKE 'full-sync %')"
			)
			.fetch_one(&mut db)
			.await?,
			"the store belongs to a pinned sync; resume it with the original command"
		);
	}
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
				scope.spawn(move || work(options, &receiver, &giver, disk))
			})
			.collect();
		// Sending fails when the last worker stops, and does not wait forever.
		drop(receiver);
		let mut lines = Vec::new();
		let mut total = Loaded::default();
		for number in 0.. {
			lines.clear();
			let found = (0..BATCH)
				.map(|_| {
					let read = input.read_until(b'\n', &mut lines)?;
					// A record bound alone still allows thousands of large systems
					// to be buffered by each worker on a small host. Never split
					// a batch here, as that would change all subsequent step IDs.
					if identity.is_some() && lines.len() > 96 << 20 {
						return Err(std::io::Error::other("stream batch exceeds 96 MiB"));
					}
					Ok(read)
				})
				.take_while(|read| !matches!(read, Ok(0)))
				.collect::<Result<Vec<_>, _>>()?
				.len();
			if found == 0 {
				break;
			}
			if usize::try_from(number)? % every.max(1) != 0 {
				continue;
			}
			if done.contains(&number) {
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
			total += thread.join().map_err(|_| anyhow!("a worker panicked"))??;
		}
		Ok(total)
	});
	// The workers had the lock too, so it does not matter if this one was lost.
	unlock(&mut db).await.ok();
	db.close().await.ok();
	result
}

/// Keeps [`finish_load`](crate::finish_load) out while the session loads. Every
/// worker holds the lock as well, so it lasts as long as any of them.
async fn lock(db: &mut PgConnection) -> Result<()> {
	let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock_shared($1)")
		.bind(LOAD_LOCK)
		.fetch_one(db)
		.await?;
	ensure!(locked, "the store is being finished after a load");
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
pub struct Disk {
	path: PathBuf,
	reserve: u64,
}

impl Disk {
	/// The disk that a path on this machine is on. Unlike [`Disk::find`] this asks
	/// the server nothing, so the login needs no special rights.
	#[must_use]
	pub fn new(path: PathBuf, reserve: u64) -> Self {
		Self { path, reserve }
	}

	/// Finds the disk, or nothing if the server is on another machine.
	///
	/// # Errors
	/// Returns an error if the server does not say where its data is.
	pub async fn find(db: &mut PgConnection, reserve: u64) -> Result<Option<Self>> {
		let path: String = sqlx::query_scalar("SELECT current_setting('data_directory')")
			.fetch_one(db)
			.await?;
		let path = PathBuf::from(path);
		Ok(path.exists().then_some(Self { path, reserve }))
	}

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
			.map_err(|_| anyhow!("another worker panicked"))?
			.recv();
		let Ok((number, lines)) = next else {
			// Every batch is stored, also if this fails.
			runtime.block_on(unlock(&mut db)).ok();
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
					eprintln!("batch {number}: system {} has no position", report.address);
				}
				Err(error) => {
					loaded.rejected += 1;
					eprintln!("batch {number}: {error:#}");
				}
			}
		}
		// The reader may be done already.
		giver.send(lines).ok();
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
	fn a_disk_is_checked_without_a_server() {
		let here = std::env::temp_dir();
		assert!(Disk::new(here.clone(), 0).check().is_ok());
		let full = Disk::new(here.clone(), u64::MAX).check().unwrap_err();
		assert!(full.to_string().contains("have to stay free"), "{full}");
		let missing = Disk::new(here.join("eddington/no/such/place"), 0).check();
		assert!(missing.unwrap_err().to_string().contains("no/such/place"));
	}
}
