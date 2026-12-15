//! `explorer-tiles`: build one galaxy explorer tile generation from the stored
//! systems and publish it (docs/design/GALAXY-EXPLORER.md, "Build").
//!
//! Phases, each resumable from `state.json` in the scratch directory:
//! 1. **scan**: read the heap of systems in block ranges and append compact
//!    records to one scratch file per level-6 partition;
//! 2. **dedupe**: sort each partition by address, keep the last read of each
//!    address, and summarize it at level-5 cell size;
//! 3. **partitions**: build and insert each partition's subtree, unless an
//!    ancestor at levels 0–5 is small enough to be a leaf;
//! 4. **top**: build levels 0–5 from the summaries;
//! 5. **publish**: mark the generation ready with its manifest;
//! 6. **prune**: delete generations older than the previous ready one.
use crate::{ImportInterrupted, ResourceGuard, db, finish_import, import_signals};
use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use clap::{Args as ClapArgs, Subcommand};
use edda_eddn::storage::{atomic, load, lock};
use edda_galaxy::explorer::{
	self, AgeEdges, CellSum, Encoded, FORMAT, Fine, LEAF_RECORD_BYTES, Manifest, PARTITION_LEVEL,
	PARTITIONS, Pyramid, SUMMARY_RECORD_BYTES, ScanStats, Summary, System, TileCounts, TileId,
	UNKNOWN_DAY, YRange, coarsen, day_number,
};
use edda_galaxy::storage_limit::check_space;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
	collections::{BTreeMap, HashMap},
	fs::{self, OpenOptions},
	io::Write,
	path::{Path, PathBuf},
	sync::atomic::{AtomicBool, Ordering},
	time::{Duration, Instant},
};

/// The table that a build reads its systems from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
	/// `edda_galaxy.entity`.
	#[default]
	Entity,
	/// `galaxy.system`.
	Typed,
}

impl Source {
	/// The typed table if it is filled, because it has more systems.
	async fn find(db: &mut PgConnection) -> Result<Self> {
		let typed = edda_galaxy_store::is_ready(db).await?
			&& sqlx::query_scalar("SELECT EXISTS (SELECT FROM galaxy.system)")
				.fetch_one(db)
				.await?;
		Ok(if typed { Self::Typed } else { Self::Entity })
	}

	const fn table(self) -> &'static str {
		match self {
			Self::Entity => "edda_galaxy.entity",
			Self::Typed => "galaxy.system",
		}
	}

	const fn scan(self) -> &'static str {
		match self {
			Self::Entity => include_str!("explorer_scan.sql"),
			Self::Typed => include_str!("explorer_scan_typed.sql"),
		}
	}
}

const STATE: &str = "state.json";
const STATE_VERSION: u32 = 1;
/// Scratch bytes buffered in memory before a checkpoint.
const FLUSH_BYTES: usize = 64 << 20;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(30);
const PROGRESS_INTERVAL: Duration = Duration::from_secs(15);
const WRITE_BATCH_TILES: usize = 256;
const WRITE_BATCH_BYTES: usize = 16 << 20;
const DELETE_BATCH_TILES: i64 = 2000;
const MAX_RETRIES: u32 = 5;
/// Session advisory lock key; only one builder runs against a database.
const LOCK_SQL: &str =
	"SELECT pg_try_advisory_lock(hashtextextended('edda_galaxy.explorer_tiles', 0))";

#[derive(ClapArgs)]
pub(crate) struct Args {
	#[command(subcommand)]
	action: Action,
}

#[derive(Subcommand)]
enum Action {
	/// Scan the stored systems, write one tile generation and publish it. Rerun to resume.
	Build(BuildOptions),
	/// Report the scratch checkpoint and the stored generations.
	Status {
		/// Scratch directory (default ROOT/explorer-tiles).
		#[arg(long)]
		scratch: Option<PathBuf>,
	},
}

#[derive(ClapArgs, Clone)]
pub(crate) struct BuildOptions {
	/// Scratch directory for partitions and the checkpoint (default ROOT/explorer-tiles).
	#[arg(long)]
	scratch: Option<PathBuf>,
	/// Heap blocks read per range transaction (8 KiB each by default).
	#[arg(long, default_value_t = 1024, value_parser = clap::value_parser!(u64).range(8..=131_072))]
	range_blocks: u64,
	/// Delay after each range read and each tile write batch, in milliseconds.
	#[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u64).range(0..=10_000))]
	delay_ms: u64,
	/// Maximum number of ranges this invocation reads; the build stays resumable.
	#[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
	limit_ranges: Option<u64>,
	/// Sample ranges spread across the heap and report rates and projections.
	/// Writes no scratch, tiles or generation. Reads 64 ranges unless limited.
	#[arg(long)]
	dry_run: bool,
	/// Discard any unfinished build (its building generation and this scratch) first.
	#[arg(long, conflicts_with = "dry_run")]
	restart: bool,
	/// Statement timeout for each range read, below the 30-second shutdown deadline.
	#[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u64).range(1..=25))]
	statement_timeout_seconds: u64,
	/// Leaf capacity; only tests change it.
	#[arg(long, default_value_t = explorer::LEAF_CAP, hide = true)]
	leaf_cap: usize,
	/// Stop after this many tile write batches, for interruption tests.
	#[arg(skip)]
	stop_after_batches: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
	Scan,
	Dedupe,
	Partitions,
	Top,
	Publish,
	Prune,
	Done,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PartitionState {
	/// Checkpointed length of the raw scratch file.
	#[serde(default)]
	raw_bytes: u64,
	/// Systems after duplicate removal; set by the dedupe phase.
	#[serde(default)]
	systems: Option<u64>,
	#[serde(default)]
	duplicates: u64,
	/// Length of the level-5 summary file.
	#[serde(default)]
	summary_bytes: u64,
	#[serde(default)]
	min_y: Option<f32>,
	#[serde(default)]
	max_y: Option<f32>,
	/// Every tile of this partition's subtree is committed.
	#[serde(default)]
	written: bool,
	#[serde(default)]
	tiles: TileCounts,
	#[serde(default)]
	payload_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
	version: u32,
	generation: i64,
	#[serde(default)]
	source: Source,
	started_at: String,
	midnight: NaiveDate,
	leaf_cap: usize,
	block_size: u64,
	end_block: u64,
	next_block: u64,
	phase: Phase,
	rows: u64,
	outside: u64,
	without_coordinates: u64,
	invalid_keys: u64,
	/// Live system rows whose `data` or `provenance` is stored out of line.
	#[serde(default)]
	out_of_line: u64,
	scan_seconds: f64,
	partitions: BTreeMap<u16, PartitionState>,
	#[serde(default)]
	top_tiles: TileCounts,
	#[serde(default)]
	top_payload_bytes: u64,
	#[serde(default)]
	completed_at: Option<String>,
}

impl State {
	fn tiles(&self) -> TileCounts {
		self.partitions
			.values()
			.fold(self.top_tiles, |total, p| TileCounts {
				aggregate: total.aggregate + p.tiles.aggregate,
				leaf: total.leaf + p.tiles.leaf,
			})
	}

	fn payload_bytes(&self) -> u64 {
		self.top_payload_bytes
			+ self
				.partitions
				.values()
				.map(|p| p.payload_bytes)
				.sum::<u64>()
	}

	fn systems(&self) -> u64 {
		self.partitions.values().filter_map(|p| p.systems).sum()
	}

	fn manifest(&self) -> Result<Manifest> {
		let mut manifest = Manifest::new(&AgeEdges::new(self.midnight)?);
		manifest.leaf_cap = u32::try_from(self.leaf_cap)?;
		manifest.systems = self.systems().to_string();
		manifest.outside = self.outside.to_string();
		manifest.without_coordinates = self.without_coordinates.to_string();
		let min = self
			.partitions
			.values()
			.filter_map(|p| p.min_y)
			.reduce(f32::min);
		let max = self
			.partitions
			.values()
			.filter_map(|p| p.max_y)
			.reduce(f32::max);
		manifest.y = YRange {
			min: min.map_or(0., f64::from),
			max: max.map_or(0., f64::from),
		};
		manifest.tiles = self.tiles();
		manifest.payload_bytes = self.payload_bytes().to_string();
		manifest.scan = ScanStats {
			rows: self.rows.to_string(),
			duplicates: self
				.partitions
				.values()
				.map(|p| p.duplicates)
				.sum::<u64>()
				.to_string(),
			invalid_keys: self.invalid_keys.to_string(),
			blocks: self.end_block.to_string(),
		};
		Ok(manifest)
	}

	fn report(&self) -> Value {
		#[expect(clippy::cast_precision_loss, reason = "approximate progress")]
		let percent = if self.end_block == 0 {
			100.
		} else {
			100. * self.next_block as f64 / self.end_block as f64
		};
		let count =
			|f: fn(&PartitionState) -> bool| self.partitions.values().filter(|p| f(p)).count();
		json!({
			"generation": self.generation.to_string(), "source": self.source.table(), "phase": self.phase,
			"started_at": self.started_at,
			"completed_at": self.completed_at, "midnight": self.midnight,
			"next_block": self.next_block, "end_block": self.end_block, "scan_percent": percent,
			"heap_bytes": self.end_block * self.block_size, "rows": self.rows, "outside": self.outside,
			"without_coordinates": self.without_coordinates, "invalid_keys": self.invalid_keys,
			"out_of_line": self.out_of_line, "scan_seconds": self.scan_seconds,
			"partitions": self.partitions.len(), "partitions_deduped": count(|p| p.systems.is_some()),
			"partitions_written": count(|p| p.written), "systems": self.systems(),
			"tiles": self.tiles(), "payload_bytes": self.payload_bytes(),
		})
	}
}

/// What one scanned row contributes.
enum Read {
	Placed(u16, System),
	Outside,
	WithoutCoordinates,
	InvalidKey,
}

/// Whether a scanned row's `data` or `provenance` is stored out of line.
fn out_of_line(row: &sqlx::postgres::PgRow) -> Result<bool> {
	Ok(row.try_get(6)?)
}

fn classify(row: &sqlx::postgres::PgRow) -> Result<Read> {
	let key: String = row.try_get(0)?;
	let Ok(address) = key.parse::<u64>() else {
		return Ok(Read::InvalidKey);
	};
	let coords: [Option<f64>; 3] = [row.try_get(1)?, row.try_get(2)?, row.try_get(3)?];
	let [Some(x), Some(y), Some(z)] = coords else {
		return Ok(Read::WithoutCoordinates);
	};
	#[expect(
		clippy::cast_possible_truncation,
		reason = "tiles store f32 coordinates; the scan clamps to ±1e9"
	)]
	let (x, y, z) = (x as f32, y as f32, z as f32);
	let Some(fine) = Fine::locate(x, z) else {
		return Ok(Read::Outside);
	};
	let seen: Option<String> = row.try_get(4)?;
	let day = seen
		.and_then(|date| NaiveDate::parse_from_str(&date, "%Y-%m-%d").ok())
		.map_or(UNKNOWN_DAY, day_number);
	let flags: i16 = row.try_get(5)?;
	Ok(Read::Placed(
		fine.partition(),
		System {
			address,
			x,
			y,
			z,
			day,
			flags: u8::try_from(flags)?,
		},
	))
}

/// Sorts records by address and keeps the last read of each one, which is the
/// newest version of its row. Returns the number removed.
fn dedupe(systems: &mut Vec<System>) -> usize {
	let read = systems.len();
	// The stable sort keeps the last read of an address first.
	systems.reverse();
	systems.sort_by_key(|system| system.address);
	systems.dedup_by_key(|system| system.address);
	read - systems.len()
}

fn sqlstate(error: &anyhow::Error, codes: &[&str]) -> bool {
	error.chain().any(|cause| {
		cause
			.downcast_ref::<sqlx::Error>()
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code)
			.is_some_and(|code| codes.contains(&code.as_ref()))
	})
}

/// Lock and statement timeouts, deadlocks and serialization failures.
fn transient(error: &anyhow::Error) -> bool {
	sqlstate(error, &["55P03", "57014", "40P01", "40001"])
}

async fn read_range_once(
	db: &mut PgConnection,
	source: Source,
	start: u64,
	end: u64,
	timeout_seconds: u64,
) -> Result<Vec<sqlx::postgres::PgRow>> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT set_config('statement_timeout', $1, true)")
		.bind(format!("{timeout_seconds}s"))
		.execute(&mut *tx)
		.await?;
	let rows = sqlx::query(source.scan())
		.bind(format!("({start},0)"))
		.bind(format!("({end},0)"))
		.fetch_all(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(rows)
}

/// Reads `start..end`, or a shorter prefix of it: a range that hits the
/// statement timeout, for example one dense with out-of-line rows, is halved
/// down to one block before ordinary retries. Returns the rows and the end
/// actually read.
async fn read_range(
	db: &mut PgConnection,
	source: Source,
	start: u64,
	mut end: u64,
	options: &BuildOptions,
	stop: &AtomicBool,
) -> Result<(Vec<sqlx::postgres::PgRow>, u64)> {
	let mut retries = 0;
	loop {
		match read_range_once(db, source, start, end, options.statement_timeout_seconds).await {
			Err(error)
				if end - start > 1
					&& sqlstate(&error, &["57014"])
					&& !stop.load(Ordering::Relaxed) =>
			{
				end = start + (end - start) / 2;
				eprintln!("Explorer range read timed out; retrying blocks {start}..{end}");
			}
			Err(error)
				if retries < MAX_RETRIES && transient(&error) && !stop.load(Ordering::Relaxed) =>
			{
				retries += 1;
				eprintln!(
					"Retrying explorer range {start}..{end} ({retries}/{MAX_RETRIES}): {error:#}"
				);
				tokio::time::sleep(Duration::from_millis(250 << retries)).await;
			}
			result => return result.map(|rows| (rows, end)),
		}
	}
}

async fn heap_blocks(db: &mut PgConnection, source: Source) -> Result<(u64, u64)> {
	let (blocks, size): (i64, i64) = sqlx::query_as(
		"SELECT pg_relation_size($1::regclass) / current_setting('block_size')::int8,
			current_setting('block_size')::int8",
	)
	.bind(source.table())
	.fetch_one(db)
	.await?;
	Ok((u64::try_from(blocks)?, u64::try_from(size)?))
}

async fn preflight(db: &mut PgConnection) -> Result<()> {
	let layout: Option<String> =
		sqlx::query_scalar("SELECT current_setting('edda.galaxy_layout', true)")
			.fetch_one(&mut *db)
			.await?;
	ensure!(
		matches!(layout.as_deref(), None | Some("" | "legacy")),
		"explorer tiles read the legacy galaxy layout only"
	);
	let installed: bool = sqlx::query_scalar(
		"SELECT to_regclass('edda_galaxy.explorer_generation') IS NOT NULL
			AND to_regclass('edda_galaxy.explorer_tile') IS NOT NULL",
	)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		installed,
		"explorer tile tables are missing; run edda-galaxy-sync migrate (migration 0057)"
	);
	let version: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::int")
		.fetch_one(&mut *db)
		.await?;
	ensure!(
		version >= 170_000,
		"explorer tiles need PostgreSQL 17 or later to find out-of-line rows (server {version})"
	);
	Ok(())
}

fn partition_file(scratch: &Path, dir: &str, partition: u16) -> PathBuf {
	scratch.join(dir).join(format!("{partition:04}.bin"))
}

/// Scratch data files are not synced one by one: the checkpoint records
/// their lengths and is synced, and every read checks the length. A file lost
/// to a system crash stops the build and asks for a restart.
fn read_scratch(path: &Path, expected: u64) -> Result<Vec<u8>> {
	let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
	ensure!(
		bytes.len() as u64 == expected,
		"{} has {} bytes, not the {expected} its checkpoint records; scratch data was lost, pass --restart",
		path.display(),
		bytes.len()
	);
	Ok(bytes)
}

/// Replaces a scratch file by rename, so a reader never sees a partial file.
fn replace_scratch(path: &Path, bytes: &[u8]) -> Result<()> {
	let tmp = path.with_extension("tmp");
	fs::write(&tmp, bytes)?;
	fs::rename(tmp, path)?;
	Ok(())
}

fn read_records(path: &Path, systems: u64) -> Result<Vec<System>> {
	let bytes = read_scratch(path, systems * LEAF_RECORD_BYTES as u64)?;
	Ok(bytes
		.as_chunks::<LEAF_RECORD_BYTES>()
		.0
		.iter()
		.map(|record| System::from_bytes(record))
		.collect())
}

fn read_summary(path: &Path, length: u64) -> Result<Summary> {
	let bytes = read_scratch(path, length)?;
	ensure!(
		bytes.len() % SUMMARY_RECORD_BYTES == 0,
		"{} is not a whole summary",
		path.display()
	);
	Ok(bytes
		.as_chunks::<SUMMARY_RECORD_BYTES>()
		.0
		.iter()
		.map(|record| CellSum::from_bytes(record))
		.collect())
}

/// System counts of every node at levels 0 through 6, from partition counts.
struct NodeCounts(HashMap<TileId, u64>);

impl NodeCounts {
	fn new(state: &State) -> Self {
		let mut counts = HashMap::new();
		for (&partition, p) in &state.partitions {
			let count = p.systems.unwrap_or(0);
			if count == 0 {
				continue;
			}
			let tile = TileId::of_partition(partition);
			for level in 0..=PARTITION_LEVEL {
				let shift = PARTITION_LEVEL - level;
				let id = TileId {
					level,
					x: tile.x >> shift,
					z: tile.z >> shift,
				};
				*counts.entry(id).or_insert(0) += count;
			}
		}
		Self(counts)
	}

	fn get(&self, id: TileId) -> u64 {
		self.0.get(&id).copied().unwrap_or(0)
	}

	/// Partitions whose subtree is built on its own: every ancestor above
	/// level 6 holds more than `leaf_cap` systems.
	fn roots(&self, leaf_cap: usize) -> Vec<u16> {
		let mut roots: Vec<u16> = self
			.0
			.keys()
			.filter(|id| id.level == PARTITION_LEVEL)
			.filter(|id| {
				(0..PARTITION_LEVEL).all(|level| {
					let shift = PARTITION_LEVEL - level;
					self.get(TileId {
						level,
						x: id.x >> shift,
						z: id.z >> shift,
					}) > leaf_cap as u64
				})
			})
			.filter_map(|id| id.partition())
			.collect();
		roots.sort_unstable();
		roots
	}
}

struct Progress {
	started: Instant,
	last: Instant,
}

impl Progress {
	fn new() -> Self {
		let now = Instant::now();
		Self {
			started: now,
			last: now,
		}
	}

	fn due(&mut self) -> bool {
		if self.last.elapsed() >= PROGRESS_INTERVAL {
			self.last = Instant::now();
			return true;
		}
		false
	}
}

/// One build invocation.
struct Builder<'a> {
	db: PgConnection,
	options: &'a BuildOptions,
	scratch: PathBuf,
	volume: Option<&'a Path>,
	reserve: u64,
	stop: &'a AtomicBool,
	batches: u64,
	ranges: u64,
	progress: Progress,
}

/// Outcome of one invocation: whether every phase finished.
pub(crate) struct Outcome {
	pub(crate) complete: bool,
	pub(crate) report: Value,
}

impl Builder<'_> {
	fn stopped(&self) -> bool {
		self.stop.load(Ordering::Relaxed)
	}

	fn save(&self, state: &State) -> Result<()> {
		atomic(&self.scratch.join(STATE), state)
	}

	async fn delay(&self) {
		if self.options.delay_ms != 0 && !self.stopped() {
			tokio::time::sleep(Duration::from_millis(self.options.delay_ms)).await;
		}
	}

	/// Deletes a generation's tiles in batches, then its row. Returns false if stopped.
	async fn delete_generation(&mut self, generation: i64) -> Result<bool> {
		loop {
			if self.stopped() {
				return Ok(false);
			}
			let deleted = sqlx::query(
				"DELETE FROM edda_galaxy.explorer_tile WHERE (generation, level, x, z) IN (
					SELECT generation, level, x, z FROM edda_galaxy.explorer_tile
					WHERE generation = $1 LIMIT $2)",
			)
			.bind(generation)
			.bind(DELETE_BATCH_TILES)
			.execute(&mut self.db)
			.await?
			.rows_affected();
			if deleted == 0 {
				break;
			}
			self.delay().await;
		}
		sqlx::query("DELETE FROM edda_galaxy.explorer_generation WHERE generation = $1")
			.bind(generation)
			.execute(&mut self.db)
			.await?;
		eprintln!("Deleted explorer generation {generation}");
		Ok(true)
	}

	async fn building(&mut self) -> Result<Vec<i64>> {
		Ok(sqlx::query_scalar(
			"SELECT generation FROM edda_galaxy.explorer_generation WHERE status = 'building' ORDER BY generation",
		)
		.fetch_all(&mut self.db)
		.await?)
	}

	fn clear_scratch(&self) -> Result<()> {
		for dir in ["raw", "sorted", "summary"] {
			let dir = self.scratch.join(dir);
			if dir.try_exists()? {
				fs::remove_dir_all(dir)?;
			}
		}
		Ok(())
	}

	/// A checkpoint resumes only its own generation, in the status its phase implies.
	async fn verify_resume(&mut self, state: &State) -> Result<()> {
		let row: Option<(String, String)> = sqlx::query_as(
			"SELECT status, to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
			FROM edda_galaxy.explorer_generation WHERE generation = $1",
		)
		.bind(state.generation)
		.fetch_optional(&mut self.db)
		.await?;
		let expected = if state.phase >= Phase::Prune {
			"ready"
		} else {
			"building"
		};
		ensure!(
			row.as_ref()
				.is_some_and(|(status, started)| status == expected && *started == state.started_at),
			"generation {} in the scratch checkpoint is not a matching {expected} generation; pass --restart to discard this build",
			state.generation
		);
		Ok(())
	}

	/// Loads the checkpoint, or starts a generation. `None` if stopped while discarding.
	async fn start(&mut self) -> Result<Option<State>> {
		let path = self.scratch.join(STATE);
		let existing: Option<State> = path.try_exists()?.then(|| load(&path)).transpose()?;
		if let Some(state) = existing.as_ref() {
			ensure!(
				state.version == STATE_VERSION,
				"scratch checkpoint version {} is not {STATE_VERSION}; pass --restart",
				state.version
			);
		}
		let active = existing.filter(|state| state.phase != Phase::Done);
		if self.options.restart {
			for generation in self.building().await? {
				if !self.delete_generation(generation).await? {
					return Ok(None);
				}
			}
			self.clear_scratch()?;
			if path.try_exists()? {
				fs::remove_file(&path)?;
			}
		} else if let Some(state) = active {
			self.verify_resume(&state).await?;
			return Ok(Some(state));
		} else {
			let unfinished = self.building().await?;
			ensure!(
				unfinished.is_empty(),
				"unfinished explorer generation(s) {unfinished:?} exist; resume with their scratch directory or pass --restart to discard them"
			);
		}
		self.clear_scratch()?;
		fs::create_dir_all(self.scratch.join("raw"))?;
		let source = Source::find(&mut self.db).await?;
		let (blocks, block_size) = heap_blocks(&mut self.db, source).await?;
		let (generation, started_at, midnight): (i64, String, NaiveDate) = sqlx::query_as(
			"INSERT INTO edda_galaxy.explorer_generation (generation, started_at, format, status)
			SELECT coalesce(max(generation), 0) + 1, transaction_timestamp(), $1, 'building'
			FROM edda_galaxy.explorer_generation
			RETURNING generation,
				to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),
				(started_at AT TIME ZONE 'UTC')::date",
		)
		.bind(FORMAT)
		.fetch_one(&mut self.db)
		.await?;
		AgeEdges::new(midnight)?;
		let state = State {
			version: STATE_VERSION,
			generation,
			source,
			started_at,
			midnight,
			leaf_cap: self.options.leaf_cap,
			block_size,
			end_block: blocks,
			next_block: 0,
			phase: Phase::Scan,
			rows: 0,
			outside: 0,
			without_coordinates: 0,
			invalid_keys: 0,
			out_of_line: 0,
			scan_seconds: 0.,
			partitions: BTreeMap::new(),
			top_tiles: TileCounts::default(),
			top_payload_bytes: 0,
			completed_at: None,
		};
		self.save(&state)?;
		eprintln!(
			"{}",
			json!({"event": "explorer_generation_started", "generation": generation.to_string(),
				"source": source.table(), "end_block": state.end_block, "heap_bytes": state.end_block * block_size})
		);
		Ok(Some(state))
	}

	/// Appends buffered records and checkpoints the cursor.
	fn checkpoint(&self, state: &mut State, buffers: &mut [Vec<u8>]) -> Result<()> {
		check_space(&self.scratch, self.reserve)?;
		for (partition, buffer) in (0u16..).zip(buffers.iter_mut()) {
			if buffer.is_empty() {
				continue;
			}
			let mut file = OpenOptions::new()
				.create(true)
				.append(true)
				.open(partition_file(&self.scratch, "raw", partition))?;
			file.write_all(buffer)?;
			state.partitions.entry(partition).or_default().raw_bytes += buffer.len() as u64;
			buffer.clear();
		}
		self.save(state)
	}

	/// Truncates raw files to the checkpoint so a partial append is discarded.
	fn rewind_scan(&self, state: &State) -> Result<()> {
		let raw = self.scratch.join("raw");
		fs::create_dir_all(&raw)?;
		for entry in fs::read_dir(&raw)? {
			let path = entry?.path();
			let known = path
				.file_stem()
				.and_then(|stem| stem.to_str())
				.and_then(|stem| stem.parse::<u16>().ok())
				.filter(|_| path.extension().is_some_and(|ext| ext == "bin"))
				.and_then(|partition| state.partitions.get(&partition));
			match known {
				Some(p) => {
					let file = OpenOptions::new().write(true).open(&path)?;
					let length = file.metadata()?.len();
					ensure!(
						length >= p.raw_bytes,
						"{} is shorter than its checkpoint",
						path.display()
					);
					file.set_len(p.raw_bytes)?;
					file.sync_all()?;
				}
				None => fs::remove_file(&path)?,
			}
		}
		for (&partition, p) in &state.partitions {
			ensure!(
				p.raw_bytes == 0 || partition_file(&self.scratch, "raw", partition).try_exists()?,
				"scratch partition {partition} is missing; pass --restart"
			);
		}
		Ok(())
	}

	async fn scan(&mut self, state: &mut State) -> Result<()> {
		self.rewind_scan(state)?;
		check_space(&self.scratch, self.reserve)?;
		let mut buffers = vec![Vec::new(); PARTITIONS];
		let mut buffered = 0usize;
		let mut last_checkpoint = Instant::now();
		let limit = self.options.limit_ranges.unwrap_or(u64::MAX);
		let resumed_at = state.next_block;
		let started = Instant::now();
		let base_seconds = state.scan_seconds;
		while state.next_block < state.end_block && !self.stopped() && self.ranges < limit {
			let start = state.next_block;
			let end = (start + self.options.range_blocks).min(state.end_block);
			let (rows, end) = read_range(
				&mut self.db,
				state.source,
				start,
				end,
				self.options,
				self.stop,
			)
			.await?;
			for row in &rows {
				state.rows += 1;
				state.out_of_line += u64::from(out_of_line(row)?);
				match classify(row)? {
					Read::Placed(partition, system) => {
						buffers[usize::from(partition)].extend_from_slice(&system.to_bytes());
						buffered += LEAF_RECORD_BYTES;
					}
					Read::Outside => state.outside += 1,
					Read::WithoutCoordinates => state.without_coordinates += 1,
					Read::InvalidKey => state.invalid_keys += 1,
				}
			}
			state.next_block = end;
			self.ranges += 1;
			state.scan_seconds = base_seconds + started.elapsed().as_secs_f64();
			if buffered >= FLUSH_BYTES || last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
				self.checkpoint(state, &mut buffers)?;
				buffered = 0;
				last_checkpoint = Instant::now();
			}
			if self.progress.due() {
				let blocks = state.next_block - resumed_at;
				let seconds = started.elapsed().as_secs_f64();
				#[expect(clippy::cast_precision_loss, reason = "approximate telemetry")]
				let (rate, eta) = {
					let rate = blocks as f64 * state.block_size as f64 / seconds;
					let left =
						(state.end_block - state.next_block) as f64 * state.block_size as f64;
					(rate, (rate > 0.).then(|| left / rate))
				};
				eprintln!(
					"{}",
					json!({"event": "explorer_scan_progress", "generation": state.generation.to_string(),
						"next_block": state.next_block, "end_block": state.end_block, "rows": state.rows,
						"out_of_line": state.out_of_line, "read_bytes_per_second": rate, "eta_seconds": eta})
				);
			}
			if state.next_block < state.end_block {
				self.delay().await;
			}
		}
		self.checkpoint(state, &mut buffers)?;
		if state.next_block >= state.end_block {
			state.phase = Phase::Dedupe;
			self.save(state)?;
		}
		Ok(())
	}

	fn dedupe(&self, state: &mut State, pyramid: &Pyramid) -> Result<()> {
		for dir in ["sorted", "summary"] {
			fs::create_dir_all(self.scratch.join(dir))?;
		}
		let pending: Vec<u16> = state
			.partitions
			.iter()
			.filter(|(_, p)| p.systems.is_none())
			.map(|(&partition, _)| partition)
			.collect();
		let mut last_save = Instant::now();
		for partition in pending {
			if self.stopped() {
				self.save(state)?;
				return Ok(());
			}
			check_space(&self.scratch, self.reserve)?;
			let p = state.partitions.get_mut(&partition).expect("pending");
			let mut systems = if p.raw_bytes == 0 {
				Vec::new()
			} else {
				let bytes = read_scratch(
					&partition_file(&self.scratch, "raw", partition),
					p.raw_bytes,
				)?;
				ensure!(
					bytes.len() % LEAF_RECORD_BYTES == 0,
					"scratch partition {partition} is torn"
				);
				bytes
					.as_chunks::<LEAF_RECORD_BYTES>()
					.0
					.iter()
					.map(|record| System::from_bytes(record))
					.collect()
			};
			let duplicates = dedupe(&mut systems);
			let bytes: Vec<u8> = systems.iter().flat_map(System::to_bytes).collect();
			replace_scratch(&partition_file(&self.scratch, "sorted", partition), &bytes)?;
			let summary: Vec<u8> = pyramid
				.summarize(&systems, PARTITION_LEVEL - 1)
				.iter()
				.flat_map(|(&(gx, gz), sum)| sum.to_bytes(gx, gz))
				.collect();
			replace_scratch(
				&partition_file(&self.scratch, "summary", partition),
				&summary,
			)?;
			p.summary_bytes = summary.len() as u64;
			p.systems = Some(systems.len() as u64);
			p.duplicates = duplicates as u64;
			p.min_y = systems.iter().map(|s| s.y).reduce(f32::min);
			p.max_y = systems.iter().map(|s| s.y).reduce(f32::max);
			if last_save.elapsed() >= Duration::from_secs(2) {
				self.save(state)?;
				last_save = Instant::now();
			}
		}
		state.phase = Phase::Partitions;
		self.save(state)?;
		let raw = self.scratch.join("raw");
		if raw.try_exists()? {
			fs::remove_dir_all(raw)?;
		}
		Ok(())
	}

	/// Inserts tiles in bounded transactions. Returns false if stopped first.
	async fn write_tiles(&mut self, generation: i64, tiles: &[Encoded]) -> Result<bool> {
		let mut rest = tiles;
		while !rest.is_empty() {
			if self.stopped() {
				return Ok(false);
			}
			if let Some(volume) = self.volume {
				check_space(volume, self.reserve)?;
			}
			let mut take = 0;
			let mut bytes = 0;
			while take < rest.len()
				&& take < WRITE_BATCH_TILES
				&& (take == 0 || bytes + rest[take].payload.len() <= WRITE_BATCH_BYTES)
			{
				bytes += rest[take].payload.len();
				take += 1;
			}
			let (batch, tail) = rest.split_at(take);
			rest = tail;
			let mut systems = Vec::with_capacity(take);
			let mut xs = Vec::with_capacity(take);
			let mut zs = Vec::with_capacity(take);
			let mut levels = Vec::with_capacity(take);
			let mut kinds = Vec::with_capacity(take);
			let mut payloads = Vec::with_capacity(take);
			for tile in batch {
				systems.push(i64::try_from(tile.systems)?);
				xs.push(i32::try_from(tile.id.x)?);
				zs.push(i32::try_from(tile.id.z)?);
				levels.push(i16::from(tile.id.level));
				kinds.push(tile.kind.code());
				payloads.push(tile.payload.as_slice());
			}
			let mut tx = self.db.begin().await?;
			sqlx::query(
				"INSERT INTO edda_galaxy.explorer_tile (generation, systems, x, z, level, kind, payload)
				SELECT $1, * FROM unnest($2::int8[], $3::int4[], $4::int4[], $5::int2[], $6::int2[], $7::bytea[])
				ON CONFLICT (generation, level, x, z) DO UPDATE
					SET systems = EXCLUDED.systems, kind = EXCLUDED.kind, payload = EXCLUDED.payload",
			)
			.bind(generation)
			.bind(&systems)
			.bind(&xs)
			.bind(&zs)
			.bind(&levels)
			.bind(&kinds)
			.bind(&payloads)
			.execute(&mut *tx)
			.await?;
			tx.commit().await?;
			self.batches += 1;
			if self
				.options
				.stop_after_batches
				.is_some_and(|limit| self.batches >= limit)
			{
				self.stop.store(true, Ordering::Relaxed);
			}
			self.delay().await;
		}
		Ok(true)
	}

	fn counted(tiles: &[Encoded]) -> (TileCounts, u64) {
		let mut counts = TileCounts::default();
		for tile in tiles {
			match tile.kind {
				explorer::Kind::Aggregate => counts.aggregate += 1,
				explorer::Kind::Leaf => counts.leaf += 1,
			}
		}
		(
			counts,
			tiles.iter().map(|tile| tile.payload.len() as u64).sum(),
		)
	}

	async fn partitions(&mut self, state: &mut State, pyramid: &Pyramid) -> Result<()> {
		let roots = NodeCounts::new(state).roots(state.leaf_cap);
		let total = roots.len();
		for (done, partition) in roots.into_iter().enumerate() {
			if state.partitions[&partition].written {
				continue;
			}
			if self.stopped() {
				return Ok(());
			}
			let count = state.partitions[&partition].systems.unwrap_or(0);
			let systems = read_records(&partition_file(&self.scratch, "sorted", partition), count)?;
			let mut tiles = Vec::new();
			pyramid.subtree(TileId::of_partition(partition), &systems, &mut |tile| {
				tiles.push(tile);
				Ok(())
			})?;
			if !self.write_tiles(state.generation, &tiles).await? {
				return Ok(());
			}
			let p = state
				.partitions
				.get_mut(&partition)
				.expect("root partition");
			(p.tiles, p.payload_bytes) = Self::counted(&tiles);
			p.written = true;
			self.save(state)?;
			if self.progress.due() {
				eprintln!(
					"{}",
					json!({"event": "explorer_partition_progress", "generation": state.generation.to_string(),
						"done": done + 1, "total": total, "payload_bytes": state.payload_bytes()})
				);
			}
		}
		state.phase = Phase::Top;
		self.save(state)
	}

	/// Builds node `id` at levels 0–5 and returns its cells at its parent's cell size.
	fn top_node(
		&self,
		id: TileId,
		state: &State,
		counts: &NodeCounts,
		pyramid: &Pyramid,
		out: &mut Vec<Encoded>,
	) -> Result<Summary> {
		let count = counts.get(id);
		if count == 0 {
			return Ok(Summary::new());
		}
		if id.level == PARTITION_LEVEL {
			let partition = id.partition().expect("level 6");
			let length = state
				.partitions
				.get(&partition)
				.map_or(0, |p| p.summary_bytes);
			return read_summary(&partition_file(&self.scratch, "summary", partition), length);
		}
		let parent_level = id.level.saturating_sub(1);
		if count <= pyramid.leaf_cap as u64 {
			let shift = PARTITION_LEVEL - id.level;
			let mut systems = Vec::new();
			for pz in id.z << shift..(id.z + 1) << shift {
				for px in id.x << shift..(id.x + 1) << shift {
					let partition = TileId {
						level: PARTITION_LEVEL,
						x: px,
						z: pz,
					}
					.partition()
					.expect("level 6");
					let count = counts.get(TileId::of_partition(partition));
					if count != 0 {
						systems.extend(read_records(
							&partition_file(&self.scratch, "sorted", partition),
							count,
						)?);
					}
				}
			}
			systems.sort_by_key(|system| system.address);
			systems.dedup_by_key(|system| system.address);
			out.push(pyramid.leaf(id, &systems)?);
			return Ok(pyramid.summarize(&systems, parent_level));
		}
		let mut cells = Summary::new();
		let mut mask = 0u8;
		for i in 0..4 {
			let child = self.top_node(id.child(i), state, counts, pyramid, out)?;
			if !child.is_empty() {
				mask |= 1 << i;
			}
			for (key, sum) in child {
				cells.entry(key).or_default().merge(&sum);
			}
		}
		out.push(pyramid.aggregate(id, &cells, mask)?);
		Ok(coarsen(&cells))
	}

	async fn top(&mut self, state: &mut State, pyramid: &Pyramid) -> Result<()> {
		let mut tiles = Vec::new();
		let counts = NodeCounts::new(state);
		self.top_node(TileId::ROOT, state, &counts, pyramid, &mut tiles)?;
		if counts.get(TileId::ROOT) == 0 {
			// An empty store publishes an empty root leaf, so readers find a root.
			tiles.push(pyramid.leaf(TileId::ROOT, &[])?);
		}
		if !self.write_tiles(state.generation, &tiles).await? {
			return Ok(());
		}
		(state.top_tiles, state.top_payload_bytes) = Self::counted(&tiles);
		state.phase = Phase::Publish;
		self.save(state)
	}

	async fn publish(&mut self, state: &mut State) -> Result<()> {
		let manifest = serde_json::to_value(state.manifest()?)?;
		let mut tx = self.db.begin().await?;
		let updated = sqlx::query(
			"UPDATE edda_galaxy.explorer_generation
			SET status = 'ready', completed_at = clock_timestamp(), manifest = $2
			WHERE generation = $1 AND status = 'building'",
		)
		.bind(state.generation)
		.bind(sqlx::types::Json(&manifest))
		.execute(&mut *tx)
		.await?
		.rows_affected();
		let completed: Option<String> = sqlx::query_scalar(
			"SELECT to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
			FROM edda_galaxy.explorer_generation WHERE generation = $1 AND status = 'ready'",
		)
		.bind(state.generation)
		.fetch_optional(&mut *tx)
		.await?;
		tx.commit().await?;
		ensure!(
			completed.is_some(),
			"generation {} could not be published",
			state.generation
		);
		if updated == 1 {
			eprintln!(
				"{}",
				json!({"event": "explorer_generation_published", "generation": state.generation.to_string()})
			);
		}
		state.completed_at = completed;
		state.phase = Phase::Prune;
		self.save(state)
	}

	async fn prune(&mut self, state: &mut State) -> Result<()> {
		let rows: Vec<(i64, String)> = sqlx::query_as(
			"SELECT generation, status FROM edda_galaxy.explorer_generation ORDER BY generation DESC",
		)
		.fetch_all(&mut self.db)
		.await?;
		let previous = rows
			.iter()
			.find(|(generation, status)| *generation < state.generation && status == "ready")
			.map(|(generation, _)| *generation);
		for (generation, _) in rows {
			if generation == state.generation || Some(generation) == previous {
				continue;
			}
			if !self.delete_generation(generation).await? {
				return Ok(());
			}
		}
		self.clear_scratch()?;
		state.phase = Phase::Done;
		self.save(state)
	}

	async fn run(&mut self) -> Result<Outcome> {
		let Some(mut state) = self.start().await? else {
			return Ok(Outcome {
				complete: false,
				report: json!({"phase": "restart", "interrupted": true}),
			});
		};
		let mut pyramid = Pyramid::new(AgeEdges::new(state.midnight)?);
		pyramid.leaf_cap = state.leaf_cap;
		while !self.stopped() {
			let before = state.phase;
			match state.phase {
				Phase::Scan => self.scan(&mut state).await?,
				Phase::Dedupe => self.dedupe(&mut state, &pyramid)?,
				Phase::Partitions => self.partitions(&mut state, &pyramid).await?,
				Phase::Top => self.top(&mut state, &pyramid).await?,
				Phase::Publish => self.publish(&mut state).await?,
				Phase::Prune => self.prune(&mut state).await?,
				Phase::Done => break,
			}
			if state.phase == before {
				// Bounded by --limit-ranges or stopped.
				break;
			}
		}
		let mut report = state.report();
		report["ranges_this_run"] = json!(self.ranges);
		report["elapsed_seconds"] = json!(self.progress.started.elapsed().as_secs_f64());
		report["interrupted"] = json!(self.stopped());
		Ok(Outcome {
			complete: state.phase == Phase::Done,
			report,
		})
	}

	/// Reads ranges spread across the heap and builds tiles in memory.
	async fn sample(&mut self) -> Result<Outcome> {
		let source = Source::find(&mut self.db).await?;
		let (blocks, block_size) = heap_blocks(&mut self.db, source).await?;
		let midnight: NaiveDate =
			sqlx::query_scalar("SELECT (transaction_timestamp() AT TIME ZONE 'UTC')::date")
				.fetch_one(&mut self.db)
				.await?;
		let total_ranges = blocks.div_ceil(self.options.range_blocks);
		let wanted = self.options.limit_ranges.unwrap_or(64).min(total_ranges);
		let mut systems = Vec::new();
		let (mut rows, mut outside, mut without, mut invalid, mut read_blocks) = (0u64, 0, 0, 0, 0);
		let mut out_of_line_rows = 0u64;
		let started = Instant::now();
		let mut reading = Duration::ZERO;
		for i in 0..wanted {
			if self.stopped() {
				break;
			}
			let start = i * total_ranges / wanted * self.options.range_blocks;
			let end = (start + self.options.range_blocks).min(blocks);
			let read = Instant::now();
			let (batch, end) =
				read_range(&mut self.db, source, start, end, self.options, self.stop).await?;
			reading += read.elapsed();
			read_blocks += end - start;
			self.ranges += 1;
			for row in &batch {
				rows += 1;
				out_of_line_rows += u64::from(out_of_line(row)?);
				match classify(row)? {
					Read::Placed(_, system) => systems.push(system),
					Read::Outside => outside += 1,
					Read::WithoutCoordinates => without += 1,
					Read::InvalidKey => invalid += 1,
				}
			}
			self.delay().await;
		}
		let read = systems.len();
		let duplicates = dedupe(&mut systems);
		let mut pyramid = Pyramid::new(AgeEdges::new(midnight)?);
		pyramid.leaf_cap = self.options.leaf_cap;
		let mut tiles = TileCounts::default();
		let (mut leaf_bytes, mut aggregate_bytes) = (0u64, 0u64);
		pyramid.subtree(TileId::ROOT, &systems, &mut |tile| {
			match tile.kind {
				explorer::Kind::Aggregate => {
					tiles.aggregate += 1;
					aggregate_bytes += tile.payload.len() as u64;
				}
				explorer::Kind::Leaf => {
					tiles.leaf += 1;
					leaf_bytes += tile.payload.len() as u64;
				}
			}
			Ok(())
		})?;
		#[expect(clippy::cast_precision_loss, reason = "approximate projections")]
		let report = {
			let fraction = if blocks == 0 {
				0.
			} else {
				read_blocks as f64 / blocks as f64
			};
			let seconds = reading.as_secs_f64();
			let rate = (seconds > 0.).then(|| (read_blocks * block_size) as f64 / seconds);
			let projected_rows = (fraction > 0.).then(|| rows as f64 / fraction);
			let projected_systems = (fraction > 0.).then(|| systems.len() as f64 / fraction);
			let projected_out_of_line = (fraction > 0.).then(|| out_of_line_rows as f64 / fraction);
			let leaf_per_system =
				(!systems.is_empty()).then(|| leaf_bytes as f64 / systems.len() as f64);
			json!({
				"dry_run": true, "source": source.table(), "interrupted": self.stopped(), "heap_blocks": blocks, "block_size": block_size,
				"heap_bytes": blocks * block_size, "ranges": self.ranges, "range_blocks": self.options.range_blocks,
				"blocks_read": read_blocks, "bytes_read": read_blocks * block_size, "read_seconds": seconds,
				"elapsed_seconds": started.elapsed().as_secs_f64(),
				"read_bytes_per_second": rate, "rows_per_second": (seconds > 0.).then(|| rows as f64 / seconds),
				"rows": rows, "placed": read, "duplicates": duplicates, "outside": outside,
				"without_coordinates": without, "invalid_keys": invalid, "out_of_line_rows": out_of_line_rows,
				"projected_rows": projected_rows, "projected_systems": projected_systems,
				"projected_out_of_line_rows": projected_out_of_line,
				"projected_scan_seconds": rate.map(|rate| (blocks * block_size) as f64 / rate),
				"projected_scratch_bytes": projected_systems.map(|n| n * LEAF_RECORD_BYTES as f64),
				"sample_tiles": tiles, "sample_leaf_payload_bytes": leaf_bytes,
				"sample_aggregate_payload_bytes": aggregate_bytes,
				"leaf_payload_bytes_per_system": leaf_per_system,
				"projected_leaf_payload_bytes": projected_systems.zip(leaf_per_system).map(|(n, b)| n * b),
				"note": "aggregate size and tile counts in a sample are not representative of a full build",
			})
		};
		Ok(Outcome {
			complete: !self.stopped(),
			report,
		})
	}
}

/// Runs one `build` invocation against `url`.
pub(crate) async fn build(
	url: Option<&str>,
	options: &BuildOptions,
	scratch: &Path,
	volume: Option<&Path>,
	reserve: u64,
	stop: &AtomicBool,
) -> Result<Outcome> {
	ensure!(
		(1..=explorer::MAX_LEAF_RECORDS).contains(&options.leaf_cap),
		"leaf cap must be 1..{}",
		explorer::MAX_LEAF_RECORDS
	);
	let mut db = db(url).await?;
	preflight(&mut db).await?;
	if !options.dry_run {
		let locked: bool = sqlx::query_scalar(LOCK_SQL).fetch_one(&mut db).await?;
		ensure!(
			locked,
			"another explorer tile build holds the database lock"
		);
	}
	let mut builder = Builder {
		db,
		options,
		scratch: scratch.to_path_buf(),
		volume,
		reserve,
		stop,
		batches: 0,
		ranges: 0,
		progress: Progress::new(),
	};
	if options.dry_run {
		return builder.sample().await;
	}
	fs::create_dir_all(scratch)?;
	let _lock = lock(scratch, "build.lock").context("another build uses this scratch directory")?;
	builder.run().await
}

async fn status(scratch: &Path, url: Option<&str>) -> Result<()> {
	let path = scratch.join(STATE);
	let state: Option<State> = path.try_exists()?.then(|| load(&path)).transpose()?;
	println!("{}", json!({"scratch": state.as_ref().map(State::report)}));
	if url.is_some() {
		let mut db = db(url).await?;
		preflight(&mut db).await?;
		let rows: Vec<(i64, String, String, Option<String>, i64, Value)> = sqlx::query_as(
			"SELECT g.generation, g.status,
				to_char(g.started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),
				to_char(g.completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),
				(SELECT count(*) FROM edda_galaxy.explorer_tile t WHERE t.generation = g.generation),
				g.manifest
			FROM edda_galaxy.explorer_generation g ORDER BY g.generation",
		)
		.fetch_all(&mut db)
		.await?;
		let generations: Vec<Value> = rows
			.into_iter()
			.map(
				|(generation, status, started, completed, tiles, manifest)| {
					json!({"generation": generation.to_string(), "status": status, "started_at": started,
					"completed_at": completed, "tile_rows": tiles, "systems": manifest.get("systems"),
					"payload_bytes": manifest.get("payload_bytes")})
				},
			)
			.collect();
		println!("{}", json!({"generations": generations}));
	}
	Ok(())
}

pub(crate) async fn run(
	args: &Args,
	root: &Path,
	url: Option<&str>,
	guard: &ResourceGuard,
) -> Result<()> {
	let default_scratch = root.join("explorer-tiles");
	match &args.action {
		Action::Status { scratch } => {
			status(scratch.as_deref().unwrap_or(&default_scratch), url).await
		}
		Action::Build(options) => {
			let volume = guard.database_volume.as_deref();
			ensure!(
				options.dry_run || volume.is_some(),
				"explorer-tiles build requires --database-volume"
			);
			let scratch = options.scratch.clone().unwrap_or(default_scratch);
			let shutdown = import_signals()?;
			let stop = AtomicBool::new(false);
			let work = build(url, options, &scratch, volume, guard.reserve, &stop);
			let (interrupted, outcome) = finish_import(Box::pin(work), &stop, shutdown).await?;
			let mut report = outcome.report;
			report["complete"] = json!(outcome.complete);
			println!("{report}");
			if interrupted || stop.load(Ordering::Relaxed) {
				return Err(ImportInterrupted.into());
			}
			if !outcome.complete && !options.dry_run && options.limit_ranges.is_none() {
				bail!("explorer tile build stopped before completion; rerun to resume");
			}
			Ok(())
		}
	}
}

#[cfg(test)]
#[path = "explorer_tiles_tests.rs"]
mod tests;
