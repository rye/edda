//! Merging captured messages and downloaded dumps into the typed `galaxy` schema.
//!
//! This only reads the root. Its position is in the database, so the worker and
//! `maintain` go on as if it were not there.
use crate::{Artifact, ResourceGuard, storage, store::Store};
use anyhow::{Context, Result, ensure};
use edda_eddn::spool;
use edda_galaxy::storage_limit::StorageLimit;
use edda_galaxy_model::{
	eddn::{self, Message},
	spansh,
};
use edda_galaxy_store::{DAYS_KEPT, Writer, Written, dump_lines, thin_history};
use flate2::read::MultiGzDecoder;
use sqlx::PgConnection;
use std::{
	fs::{self, File},
	io::BufReader,
	path::Path,
	sync::atomic::{AtomicBool, Ordering},
	time::Duration,
};

/// Records of a dump in one merge.
const PAGE: usize = 1_000;
/// Messages in one merge.
const MESSAGES: usize = 4_000;
const POLL: Duration = Duration::from_secs(2);
/// How long to wait before starting again after an error.
const RECOVERY: Duration = Duration::from_secs(30);
const THIN: Duration = Duration::from_hours(1);
const EDDN: &str = "eddn";

/// Follows both sources until it is interrupted, or with `once` until nothing is
/// left to merge.
pub(super) async fn run(
	root: &Path,
	url: Option<&str>,
	once: bool,
	guard: &ResourceGuard,
) -> Result<()> {
	let limit = StorageLimit::load(root)?;
	let check = || {
		ensure_followed(root)?;
		guard.check(&limit)
	};
	loop {
		ensure_followed(root)?;
		// Dumps go on only while no messages wait. The spool deletes messages after
		// some time, but a dump stays.
		let caught_up = AtomicBool::new(false);
		let outcome = tokio::select! {
			signal = tokio::signal::ctrl_c() => return Ok(signal?),
			outcome = async {
				tokio::try_join!(
					messages(root, url, once, &check, &caught_up),
					dumps(root, url, once, &check, &caught_up),
					thin(url, once),
				)
			} => outcome,
		};
		match outcome {
			Ok(_) => return Ok(()),
			Err(error) if once => return Err(error),
			Err(error) => {
				eprintln!(
					"galaxy: {error:#}; trying again in {} s",
					RECOVERY.as_secs()
				);
				tokio::select! {
					signal = tokio::signal::ctrl_c() => return Ok(signal?),
					() = tokio::time::sleep(RECOVERY) => {}
				}
			}
		}
	}
}

/// With the typed tables in use, `maintain` merges into them itself.
fn ensure_followed(root: &Path) -> Result<()> {
	ensure!(
		Store::load(root)? == Store::Retained,
		"maintain merges into the typed tables of this root itself; there is nothing to follow"
	);
	Ok(())
}

async fn writer(url: Option<&str>) -> Result<Writer> {
	crate::projection::writer(crate::projection_db(url).await?).await
}

async fn messages(
	root: &Path,
	url: Option<&str>,
	once: bool,
	check: &impl Fn() -> Result<()>,
	caught_up: &AtomicBool,
) -> Result<()> {
	let mut writer = writer(url).await?;
	let mut after = match writer.position(EDDN).await? {
		Some(position) => u64::try_from(position)?,
		None => 0,
	};
	let mut unreported = (0_usize, Written::default());
	loop {
		let page = {
			let queue = spool::Reader::open(root)?;
			queue.retained_after(after, u64::MAX >> 1, MESSAGES)?
		};
		caught_up.store(page.len() < MESSAGES, Ordering::Relaxed);
		let Some(&(last, _)) = page.last() else {
			if once {
				report(after, &mut unreported);
				return Ok(());
			}
			tokio::time::sleep(POLL).await;
			continue;
		};
		check()?;
		let first = page[0].0;
		if after > 0 && first > after + 1 {
			eprintln!(
				"galaxy: the spool no longer had messages {} to {}",
				after + 1,
				first - 1
			);
		}
		let payloads: Vec<_> = page.iter().map(|(_, payload)| payload).collect();
		unreported.0 += payloads.len();
		unreported.1 += writer.lines(&payloads, eddn::read).await?;
		after = last;
		writer.set_position(EDDN, i64::try_from(after)?).await?;
		if unreported.0 >= 10 * MESSAGES {
			report(after, &mut unreported);
		}
	}
}

fn report(after: u64, (count, written): &mut (usize, Written)) {
	eprintln!("galaxy: merged {count} messages through {after}: {written:?}");
	*count = 0;
	*written = Written::default();
}

async fn dumps(
	root: &Path,
	url: Option<&str>,
	once: bool,
	check: &impl Fn() -> Result<()>,
	caught_up: &AtomicBool,
) -> Result<()> {
	let mut writer = writer(url).await?;
	let mut db = crate::projection_db(url).await?;
	loop {
		for artifact in complete_artifacts(root)? {
			let name = format!("spansh {}", artifact.id());
			if writer.position(&name).await?.is_none() {
				eprintln!("galaxy: merging {}", artifact.url);
				let written = dump(root, &artifact, (&mut writer, &mut db), check, caught_up)
					.await
					.with_context(|| format!("failed to merge {}", artifact.url))?;
				writer.set_position(&name, 1).await?;
				eprintln!("galaxy: merged {}: {written:?}", artifact.url);
			}
		}
		if once {
			return Ok(());
		}
		tokio::time::sleep(60 * POLL).await;
	}
}

/// Thins the history of days that are long over, soon after another one is.
pub(crate) async fn thin(url: Option<&str>, once: bool) -> Result<()> {
	let mut db = crate::projection_db(url).await?;
	loop {
		let deleted = thin_history(&mut db, DAYS_KEPT).await?;
		if deleted > 0 {
			eprintln!("galaxy: thinned old history by {deleted} rows");
		}
		if once {
			return Ok(());
		}
		tokio::time::sleep(THIN).await;
	}
}

/// Dumps of recent changes that `maintain` has downloaded and imported, oldest
/// first. A complete dump is loaded, not merged.
fn complete_artifacts(root: &Path) -> Result<Vec<Artifact>> {
	let mut artifacts = Vec::new();
	for entry in fs::read_dir(root.join("artifacts"))? {
		let path = entry?.path();
		let Some(id) = path
			.file_name()
			.and_then(|name| name.to_str()?.strip_suffix(".manifest.json"))
		else {
			continue;
		};
		let file = |suffix: &str| path.with_file_name(format!("{id}.{suffix}"));
		// Old dumps are deleted, and only their descriptions stay.
		if file("artifact").try_exists()? && file("complete.json").try_exists()? {
			artifacts.push(storage::load::<Artifact>(&path)?);
		}
	}
	artifacts.retain(|artifact| matches!(artifact.kind.as_str(), "day" | "week" | "month"));
	artifacts.sort_by_key(|artifact| artifact.coverage_end);
	Ok(artifacts)
}

/// If `maintain` is importing a dump into the tables in use. Two dumps at a time
/// are slow on one disk, and that import keeps the worker waiting.
async fn import_runs(db: &mut PgConnection) -> Result<bool> {
	let known: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.maintenance_status') IS NOT NULL")
			.fetch_one(&mut *db)
			.await?;
	Ok(known
		&& sqlx::query_scalar(
			"SELECT EXISTS (SELECT FROM edda_galaxy.maintenance_status WHERE phase = 'importing')",
		)
		.fetch_one(db)
		.await?)
}

async fn dump(
	root: &Path,
	artifact: &Artifact,
	(writer, db): (&mut Writer, &mut PgConnection),
	check: &impl Fn() -> Result<()>,
	caught_up: &AtomicBool,
) -> Result<Written> {
	// The open file stays readable if the dump is deleted meanwhile.
	let file = File::open(
		root.join("artifacts")
			.join(format!("{}.artifact", artifact.id())),
	)?;
	let file = BufReader::with_capacity(1 << 20, file);
	let mut input = BufReader::with_capacity(1 << 20, MultiGzDecoder::new(file));
	let mut written = Written::default();
	for page in 1_u64.. {
		let lines = dump_lines(&mut input, PAGE)?;
		if lines.is_empty() {
			break;
		}
		check()?;
		while !caught_up.load(Ordering::Relaxed) || import_runs(db).await? {
			tokio::time::sleep(POLL).await;
		}
		written += writer
			.lines(&lines, |line| {
				Ok(Message::Systems(vec![spansh::read(line)?]))
			})
			.await?;
		if page % 500 == 0 {
			eprintln!("galaxy: {written:?} so far");
		}
	}
	Ok(written)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{init, reporting, storage::atomic};
	use edda_galaxy_store::install;
	use serde_json::{Value, json};
	use std::{io::Write as _, time::SystemTime};

	const NAME: &str = "Col 359 Sector IL-V c3-9";
	const ADDRESS: u64 = 2_557_351_138_058;

	fn push(root: &Path, at: &str, population: i64) -> Result<()> {
		let message = json!({
			"$schemaRef": "https://eddn.edcd.io/schemas/journal/1",
			"header": {"gameversion": "4.5.0.0"},
			"message": {"event": "FSDJump", "timestamp": at, "StarSystem": NAME,
				"SystemAddress": ADDRESS, "StarPos": [-251.25, 130.75, 294.6875],
				"Population": population, "SystemAllegiance": "Independent",
				"SystemGovernment": "$government_Democracy;", "SystemEconomy": "$economy_HighTech;",
				"SystemSecondEconomy": "$economy_Refinery;", "SystemSecurity": "$SYSTEM_SECURITY_low;"},
		});
		let mut queue = spool::Queue::open(root, u64::MAX, 0)?;
		queue.push_batch(&[spool::Record::encode(&message, SystemTime::now())?])?;
		Ok(())
	}

	/// Puts a dump of one system where `maintain` leaves it.
	fn artifact(root: &Path, day: u32, at: &str, population: i64) -> Result<()> {
		let record = json!({
			"id64": ADDRESS, "name": NAME, "date": at, "bodyCount": 1, "population": population,
			"allegiance": "Independent", "government": "Democracy", "primaryEconomy": "High Tech",
			"secondaryEconomy": "Refinery", "security": "Low",
			"coords": {"x": -251.25, "y": 130.75, "z": 294.6875}, "bodies": [], "stations": [],
		});
		let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
		writeln!(encoder, "[\n{record}\n]")?;
		let start = chrono::NaiveDate::from_ymd_opt(2026, 12, day)
			.and_then(|day| day.and_hms_opt(0, 0, 0))
			.context("date")?
			.and_utc();
		let artifact = Artifact {
			url: format!("https://example.invalid/{day}.json.gz"),
			bytes: 1,
			sha256: None,
			etag: format!("\"{day}\""),
			encoding: "gzip".into(),
			kind: "day".into(),
			coverage_start: start,
			coverage_end: start + chrono::Duration::days(1),
		};
		let path = |suffix| {
			root.join("artifacts")
				.join(format!("{}.{suffix}", artifact.id()))
		};
		fs::write(path("artifact"), encoder.finish()?)?;
		atomic(&path("manifest.json"), &artifact)?;
		atomic(&path("complete.json"), &json!({}))
	}

	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn messages_and_dumps_are_merged_once_and_the_root_stays_as_it_was() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		let database = pg.create_database().await?;
		let url = format!(
			"postgresql:///{}?host={}&port={}&user={}",
			database.name(),
			pg.socket_dir().to_str().context("socket path")?,
			database.options().get_port(),
			database.options().get_username()
		);
		let url = Some(url.as_str());
		let directory = tempfile::tempdir()?;
		let root = directory.path();
		init(root)?;
		fs::create_dir_all(root.join("artifacts"))?;
		let guard = ResourceGuard {
			no_skip_replays: false,
			root: root.into(),
			database_volume: None,
			reserve: 0,
			reporting: reporting::Config::default(),
			fence: None,
			hosted: false,
		};
		let mut db = database.connect().await?;
		// It doesn't create the schema: a first load has to come before it.
		assert!(run(root, url, true, &guard).await.is_err());
		install(&mut db).await?;

		push(root, "2026-12-10T12:00:00Z", 1_000)?;
		artifact(root, 10, "2026-12-10T18:00:00Z", 1_100)?;
		artifact(root, 9, "2026-12-09T18:00:00Z", 900)?;
		// This one is not imported yet.
		fs::write(root.join("artifacts/unfinished.manifest.json"), "{}")?;
		run(root, url, true, &guard).await?;
		let state = "SELECT (SELECT population FROM galaxy.system),
			(SELECT jsonb_object_agg(source, position) FROM galaxy.source_position)";
		let (population, positions): (i64, Value) =
			sqlx::query_as(state).fetch_one(&mut db).await?;
		assert_eq!(population, 1_100);
		assert_eq!(positions[EDDN], 1);
		assert_eq!(positions.as_object().context("positions")?.len(), 3);

		push(root, "2026-12-11T12:00:00Z", 1_200)?;
		run(root, url, true, &guard).await?;
		run(root, url, true, &guard).await?;
		let (population, positions): (i64, Value) =
			sqlx::query_as(state).fetch_one(&mut db).await?;
		assert_eq!((population, &positions[EDDN]), (1_200, &json!(2)));
		assert_eq!(positions.as_object().context("positions")?.len(), 3);

		// A dump waits until no messages do.
		artifact(root, 12, "2026-12-12T18:00:00Z", 1_300)?;
		let behind = AtomicBool::new(false);
		let nothing = || Ok(());
		let waiting = dumps(root, url, true, &nothing, &behind);
		assert!(
			tokio::time::timeout(Duration::from_secs(2), waiting)
				.await
				.is_err()
		);
		let (population, _): (i64, Value) = sqlx::query_as(state).fetch_one(&mut db).await?;
		assert_eq!(population, 1_200);

		// It also waits while `maintain` imports one.
		sqlx::raw_sql(
			"CREATE SCHEMA edda_galaxy;
			CREATE TABLE edda_galaxy.maintenance_status AS SELECT 'importing' AS phase",
		)
		.execute(&mut db)
		.await?;
		let ready = AtomicBool::new(true);
		let waiting = dumps(root, url, true, &nothing, &ready);
		assert!(
			tokio::time::timeout(Duration::from_secs(2), waiting)
				.await
				.is_err()
		);
		let (population, _): (i64, Value) = sqlx::query_as(state).fetch_one(&mut db).await?;
		assert_eq!(population, 1_200);
		sqlx::query("UPDATE edda_galaxy.maintenance_status SET phase = 'idle'")
			.execute(&mut db)
			.await?;
		run(root, url, true, &guard).await?;
		let (population, _): (i64, Value) = sqlx::query_as(state).fetch_one(&mut db).await?;
		assert_eq!(population, 1_300);

		assert_eq!(storage::ack(root)?, 0);
		assert_eq!(spool::Reader::open(root)?.retained_after(0, 9, 9)?.len(), 2);
		pg.stop().await?;
		Ok(())
	}
}
