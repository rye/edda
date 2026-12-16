use super::*;
use crate::{
	Artifact, ImportMode, Ledger, MonthMode, ResourceGuard, StorageLimit, archive_url, budget,
	checkpoint, configure_scope, download, import_with_shutdown, init, patience::Patience,
	projection_db, reporting, retry_rejected, scope, spool, storage, worker,
};
use anyhow::{Context, Result};
use edda_eddn::{
	outcomes::{Classification, Entry},
	retry::{Gate, Step},
};
use edda_test_support::IsolatedPostgres;
use sqlx::PgConnection;
use std::{
	fs,
	io::Write,
	path::Path,
	sync::{
		Arc,
		atomic::{AtomicU32, Ordering::Relaxed},
	},
	time::{Duration, SystemTime},
};

#[test]
fn only_faults_in_the_data_are_refusals() {
	for code in [
		"22P05", "22021", "22003", "22008", "22P02", "23502", "23514", "54000",
	] {
		assert!(is_data_error(code), "{code}");
	}
	for code in [
		"08006", "0A000", "25P02", "40001", "40P01", "42501", "42703", "42P01", "53100", "53200",
		"53300", "54001", "54011", "54023", "55P03", "57014", "57P01", "58030", "P0001", "XX000",
		"XX001",
	] {
		assert!(!is_data_error(code), "{code}");
	}
	for error in [
		anyhow::anyhow!("SQLSTATE 22P05"),
		sqlx::Error::PoolClosed.into(),
		sqlx::Error::RowNotFound.into(),
		sqlx::Error::Encode("NUL".into()).into(),
		sqlx::Error::Protocol("22P05".into()).into(),
		sqlx::Error::Io(std::io::ErrorKind::ConnectionReset.into()).into(),
	] {
		assert_eq!(report(1, None, &error), None, "{error:#}");
	}
}

struct Fixture {
	root: tempfile::TempDir,
	url: String,
	replay: Option<u64>,
	db: PgConnection,
	_database: edda_test_support::IsolatedDatabase,
}
impl Fixture {
	async fn new(pg: &IsolatedPostgres) -> Result<Self> {
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		edda_galaxy::migrate_online(&mut db).await?;
		let mut url = reqwest::Url::parse("postgresql:///postgres")?;
		url.set_path(database.name());
		url.query_pairs_mut()
			.append_pair("host", pg.socket_dir().to_str().context("socket path")?)
			.append_pair("port", &database.options().get_port().to_string())
			.append_pair("user", database.options().get_username());
		Ok(Self {
			root: spool_root()?,
			url: url.into(),
			replay: None,
			db,
			_database: database,
		})
	}
	fn root(&self) -> &Path {
		self.root.path()
	}
	/// Remove the projection and start an empty spool with `messages`.
	async fn restart_with(&mut self, messages: &[Value]) -> Result<()> {
		self.sql(
			"TRUNCATE edda_galaxy.entity, edda_galaxy.evidence, edda_galaxy.body_signal, \
			 edda_galaxy.body_value, edda_galaxy.body_footfall, edda_galaxy.station_stock, \
			 edda_galaxy.body_organic CASCADE",
		)
		.await?;
		self.root = spool_root()?;
		self.capture(messages)
	}
	fn capture(&self, messages: &[Value]) -> Result<()> {
		let records = messages
			.iter()
			.map(|message| spool::Record::encode(message, SystemTime::now()))
			.collect::<Result<Vec<_>>>()?;
		spool::Queue::open(self.root(), u64::MAX, 0)?.push_batch(&records)?;
		Ok(())
	}
	fn guard(&self) -> ResourceGuard {
		ResourceGuard {
			no_skip_replays: false,
			root: self.root().into(),
			database_volume: None,
			reserve: 0,
			reporting: reporting::Config::new(None, None),
			fence: None,
			hosted: false,
		}
	}
	/// Run the real worker until it has read the spool. The ACK is due far more
	/// often than a run of refusals takes to stop the worker.
	async fn work(&self) -> Result<()> {
		self.work_with(Patience::standard()).await
	}
	async fn work_with(&self, patience: Patience) -> Result<()> {
		let policy = checkpoint::Policy {
			records: 10,
			interval: Duration::from_secs(3_600),
		};
		let guard = self.guard();
		Box::pin(worker(
			self.root(),
			Some(&self.url),
			true,
			self.replay,
			policy,
			None,
			&guard,
			patience,
		))
		.await
	}
	async fn sql(&mut self, sql: &str) -> Result<()> {
		sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
			.execute(&mut self.db)
			.await?;
		Ok(())
	}
	fn ack(&self) -> Result<u64> {
		storage::ack(self.root())
	}
	fn held(&self) -> Result<Vec<(u64, String, String)>> {
		Ok(Ledger::open(self.root())?
			.held(1, i64::MAX as u64, 1_000)?
			.into_iter()
			.map(|held| {
				(
					held.sequence,
					held.classification,
					held.reason.unwrap_or_default(),
				)
			})
			.collect())
	}
	fn quarantined(&self) -> Result<Vec<u64>> {
		let mut found: Vec<_> = spool::Reader::open(self.root())?
			.quarantined(1, i64::MAX as u64)?
			.into_iter()
			.collect();
		found.sort_unstable();
		Ok(found)
	}
	/// Every row that projection writes, including the side projections, apart
	/// from the receipt time.
	async fn projection(&mut self) -> Result<Vec<String>> {
		Ok(sqlx::query_scalar(
			"SELECT row FROM (
				SELECT 'entity ' || to_jsonb(e)::text FROM edda_galaxy.entity e
				UNION ALL SELECT 'evidence ' || (to_jsonb(e) - 'received_at')::text FROM edda_galaxy.evidence e
				UNION ALL SELECT 'signal ' || to_jsonb(e)::text FROM edda_galaxy.body_signal e
				UNION ALL SELECT 'value ' || to_jsonb(e)::text FROM edda_galaxy.body_value e
				UNION ALL SELECT 'footfall ' || to_jsonb(e)::text FROM edda_galaxy.body_footfall e
				UNION ALL SELECT 'stock ' || to_jsonb(e)::text FROM edda_galaxy.station_stock e
				UNION ALL SELECT 'organic ' || to_jsonb(e)::text FROM edda_galaxy.body_organic e
			) AS rows(row) ORDER BY row",
		)
		.fetch_all(&mut self.db)
		.await?)
	}
}

fn spool_root() -> Result<tempfile::TempDir> {
	let directory = tempfile::tempdir()?;
	let root = directory.path();
	init(root)?;
	configure_scope(root, scope::Scope::All { all: true })?;
	let baseline = root.join("baseline.part");
	fs::write(&baseline, [])?;
	budget::configure(
		root,
		&budget::tests::anchor(1),
		vec![],
		0,
		Some(baseline),
		StorageLimit::default(),
	)?;
	Ok(directory)
}

fn envelope(schema: &str, message: &Value) -> Value {
	json!({
		"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
		"header": {"gameversion": "4.0"}, "message": message,
	})
}
fn jump(address: u64) -> Value {
	envelope(
		"journal/1",
		&json!({
			"event": "FSDJump", "timestamp": "2026-10-31T00:00:00Z",
			"StarSystem": format!("Fixture {address}"), "SystemAddress": address, "StarPos": [address, 0, 0],
		}),
	)
}
fn scan(address: u64) -> Value {
	envelope(
		"journal/1",
		&json!({
			"event": "Scan", "timestamp": "2026-10-31T00:00:00Z",
			"StarSystem": format!("Fixture {address}"), "SystemAddress": address, "StarPos": [address, 0, 0],
			"BodyID": 1, "BodyName": format!("Fixture {address} 1"), "PlanetClass": "Earthlike body",
			"MassEM": 1.0, "SurfaceTemperature": 300.0, "SurfaceGravity": 9.8, "Radius": 6_000_000.0,
			"DistanceFromArrivalLS": 100.0, "TerraformState": "",
			"Landable": true, "WasDiscovered": true, "WasMapped": true, "WasFootfalled": true,
		}),
	)
}
fn signals(address: u64) -> Value {
	envelope(
		"fssbodysignals/1",
		&json!({
			"event": "FSSBodySignals", "timestamp": "2026-10-31T00:00:00Z",
			"StarSystem": format!("Fixture {address}"), "SystemAddress": address, "StarPos": [address, 0, 0],
			"BodyID": 1, "BodyName": format!("Fixture {address} 1"),
			"Signals": [{"Type": "$SAA_SignalType_Biological;", "Count": 2}],
		}),
	)
}
/// Located by a stored system.
fn outfitting(address: u64) -> Value {
	envelope(
		"outfitting/2",
		&json!({
			"timestamp": "2026-10-31T00:00:00Z", "systemName": format!("Fixture {address}"),
			"stationName": "Port", "marketId": 9, "modules": ["Hpt_Fixture_Small"],
		}),
	)
}
/// Return to the schema before the migration that creates the table.
const DROP_ORGANIC: &str = "DROP TABLE edda_galaxy.body_organic;
	DELETE FROM edda_galaxy.migration WHERE version=67";

fn organic(address: u64) -> Value {
	envelope(
		"scanorganic/1",
		&json!({
			"event": "ScanOrganic", "timestamp": "2026-10-31T00:00:00Z", "StarSystem": "Fixture",
			"SystemAddress": address, "StarPos": [address, 0, 0], "BodyID": 1, "ScanType": "Log",
			"Genus": "$Codex_Ent_Fixture_Genus_Name;", "Species": "$Codex_Ent_Fixture_01_Name;",
		}),
	)
}
fn unsupported() -> Value {
	envelope("unheard-of/1", &json!({}))
}
fn with(mut message: Value, field: &str, value: Value) -> Value {
	message["message"][field] = value;
	message
}
fn nested(levels: usize) -> Value {
	number(&format!("{}1{}", "[".repeat(levels), "]".repeat(levels)))
}
fn number(text: &str) -> Value {
	serde_json::from_str(text).expect("JSON number")
}
/// Letters that do not compress, so the index row keeps its size.
fn long_name(length: usize) -> String {
	let mut state = 7_u64;
	std::iter::repeat_with(|| {
		state = state
			.wrapping_mul(6_364_136_223_846_793_005)
			.wrapping_add(1_442_695_040_888_963_407);
		char::from(b'a' + u8::try_from((state >> 40) % 26).expect("a letter"))
	})
	.take(length)
	.collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_refused_message_is_held_and_rolled_back_and_the_next_one_applies() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	let market = envelope(
		"commodity/3",
		&json!({
			"timestamp": "2026-10-31T00:00:00Z", "systemName": "a\0b", "stationName": "Port",
			"marketId": 9, "commodities": [],
		}),
	);
	for (name, message, sqlstate) in [
		(
			"body name",
			with(scan(1), "BodyName", json!("a\0b")),
			"22P05",
		),
		(
			"system name",
			with(jump(1), "StarSystem", json!("a\0b")),
			"22P05",
		),
		(
			"nested text",
			with(scan(1), "Rings", json!([{"Name": "a\0b"}])),
			"22P05",
		),
		("system lookup", market, "22021"),
		(
			"year 0",
			with(jump(1), "timestamp", json!("0000-01-01T00:00:00Z")),
			"22008",
		),
		(
			"long system name",
			with(jump(1), "StarSystem", json!(long_name(3_000))),
			"54000",
		),
	] {
		fixture.restart_with(&[jump(2), jump(3)]).await?;
		fixture.work().await?;
		let expected = fixture.projection().await?;

		fixture.restart_with(&[jump(2), message, jump(3)]).await?;
		fixture.work().await.context(name)?;
		assert_eq!(fixture.ack()?, 3, "{name}");
		let held = fixture.held()?;
		let [(2, classification, reason)] = held.as_slice() else {
			anyhow::bail!("{name}: {held:?}");
		};
		assert_eq!(classification, "rejected");
		let prefix = format!("the database refused the message (SQLSTATE {sqlstate}): ");
		assert!(reason.starts_with(&prefix), "{name}: {reason}");
		assert!(reason.len() <= prefix.len() + MESSAGE_CHARS, "{name}");
		assert_eq!(fixture.quarantined()?, [2], "{name}");
		assert_eq!(fixture.projection().await?, expected, "{name}");

		// A restart continues after the refused message.
		fixture.capture(&[jump(4)])?;
		fixture.work().await?;
		assert_eq!(fixture.ack()?, 4, "{name}");
		assert_eq!(fixture.held()?, held, "{name}");
	}
	Ok(())
}

/// Each of these used to be stored or to stop the worker. A later message for
/// the same body must still apply.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn an_implausible_message_is_rejected_without_asking_the_database() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	for (what, message) in [
		("coordinates", with(scan(1), "StarPos", json!([0, 0, 5e60]))),
		("number", with(scan(1), "MassEM", number("1e200000"))),
		(
			"number",
			with(scan(1), "Parents", json!([number("1e-16000")])),
		),
		("nesting", with(scan(1), "MassEM", nested(123))),
	] {
		// A run longer than the guard allows does not stop the worker.
		let run = MAX_RUN as usize + 1;
		let mut messages = vec![message; run];
		messages.push(with(scan(1), "timestamp", json!("2026-10-31T01:00:00Z")));
		fixture.restart_with(&messages).await?;
		fixture.work().await.context(what)?;
		assert_eq!(fixture.ack()?, messages.len() as u64, "{what}");
		let held = fixture.held()?;
		assert_eq!(held.len(), run, "{what}");
		assert_eq!(held[0].2, format!("implausible {what}"));
		let bodies: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.entity WHERE kind='body'")
				.fetch_one(&mut fixture.db)
				.await?;
		assert_eq!(bodies, 1, "{what}");
	}
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn an_archive_import_skips_and_counts_implausible_records() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	let source = fixture.root().join("archive.gz");
	let mut encoder =
		flate2::write::GzEncoder::new(fs::File::create(&source)?, flate2::Compression::fast());
	for record in [
		jump(1),
		with(jump(2), "StarPos", json!([0, 1e7, 0])),
		with(jump(3), "Population", number("1e300")),
		jump(4),
	] {
		writeln!(encoder, "{record}")?;
	}
	encoder.finish()?;
	let start = chrono::DateTime::UNIX_EPOCH;
	let artifact = Artifact {
		url: archive_url(start.date_naive(), "Journal.FSDJump"),
		bytes: source.metadata()?.len(),
		sha256: None,
		etag: "\"fixture\"".into(),
		encoding: "gzip".into(),
		kind: "archive".into(),
		coverage_start: start,
		coverage_end: start + chrono::Duration::days(1),
	};
	download::adopt(fixture.root(), &artifact, &source)?;
	Box::pin(import_with_shutdown(
		fixture.root(),
		Some(&fixture.url),
		&artifact,
		65_536,
		&fixture.guard(),
		ImportMode::Local {
			month_mode: MonthMode::Normal,
		},
		std::future::pending(),
	))
	.await?;
	let scope = scope::Scope::load(fixture.root())?;
	let progress: Value = storage::load(&fixture.root().join("imports").join(format!(
		"{}-{}.json",
		artifact.id(),
		scope.id()
	)))?;
	assert_eq!(progress["complete"], true);
	assert_eq!(progress["ordinal"], 4);
	assert_eq!(progress["selected"], 2);
	assert_eq!(progress["implausible"], 2);
	let systems: Vec<String> =
		sqlx::query_scalar("SELECT key FROM edda_galaxy.entity WHERE kind='system' ORDER BY key")
			.fetch_all(&mut fixture.db)
			.await?;
	assert_eq!(systems, ["1", "4"]);
	Ok(())
}

/// Faults that the database or the projection would otherwise report as errors.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn an_archive_import_passes_over_bad_exobiology_records() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	let records = [
		with(organic(1), "BodyID", json!(-1)),
		with(organic(1), "Species", json!("a\0b")),
		with(organic(1), "ScanType", json!("Analyse")),
		with(organic(1), "timestamp", json!("1970-01-01T00:00:00Z")),
		organic(4),
	];
	let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
	for record in &records {
		writeln!(encoder, "{record}")?;
	}
	let body = encoder.finish()?;
	let source = fixture.root().join("organic.jsonl.bz2");
	fs::write(&source, &body)?;
	let start = "2026-10-31T00:00:00Z".parse()?;
	let archive = Artifact {
		url: "https://example.invalid/Journal.ScanOrganic-2026-10-31.jsonl.bz2".into(),
		bytes: body.len() as u64,
		sha256: Some(storage::hash(&source)?),
		etag: "\"fixture\"".into(),
		encoding: "bzip2".into(),
		kind: "archive".into(),
		coverage_start: start,
		coverage_end: start + chrono::Duration::days(1),
	};
	download::adopt(fixture.root(), &archive, &source)?;
	let root = fixture.root().to_owned();
	let guard = fixture.guard();
	let url = fixture.url.clone();
	let import = || crate::import(&root, Some(&url), &archive, 1 << 20, &guard);

	// Without the table the import stops, and it can run again afterward.
	fixture.sql(DROP_ORGANIC).await?;
	let error = format!("{:#}", import().await.unwrap_err());
	assert!(error.contains("migration 0067"), "{error}");
	edda_galaxy::migrate(&mut fixture.db).await?;
	import().await?;
	let stored: Vec<String> =
		sqlx::query_scalar("SELECT system_address FROM edda_galaxy.body_organic")
			.fetch_all(&mut fixture.db)
			.await?;
	assert_eq!(stored, ["4"]);
	Ok(())
}

/// No message is known to pass `apply` and fail later, so constraints stand in
/// for one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_refusal_in_a_side_projection_undoes_the_whole_message() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	for (table, message) in [
		("body_signal", signals(1)),
		("body_value", scan(1)),
		("body_footfall", scan(1)),
		("station_stock", outfitting(2)),
		("body_organic", organic(1)),
		("body_footfall", organic(1)),
	] {
		// Old footfall reports are not stored.
		let message = with(message, "timestamp", json!(chrono::Utc::now().to_rfc3339()));
		fixture.restart_with(&[jump(2), jump(3)]).await?;
		fixture.work().await?;
		let expected = fixture.projection().await?;
		fixture
			.restart_with(&[jump(2), message.clone(), jump(3)])
			.await?;
		fixture
			.sql(&format!(
				"ALTER TABLE edda_galaxy.{table} ADD CONSTRAINT refuse CHECK (false)"
			))
			.await?;
		fixture.work().await.context(table)?;
		assert_eq!(fixture.ack()?, 3, "{table}");
		let held = fixture.held()?;
		assert_eq!(held.len(), 1, "{table}: {held:?}");
		assert!(held[0].2.contains("(SQLSTATE 23514)"), "{held:?}");
		assert_eq!(fixture.projection().await?, expected, "{table}");

		// With the cause gone the same message is new to the database.
		fixture
			.sql(&format!(
				"ALTER TABLE edda_galaxy.{table} DROP CONSTRAINT refuse"
			))
			.await?;
		let scope = scope::Scope::All { all: true };
		let outcome = scope::ingest(&mut fixture.db, &scope, &message, "eddn-live").await?;
		assert_eq!(outcome["report"]["duplicate"], false, "{outcome}");
		let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
			"SELECT count(*) FROM edda_galaxy.{table}"
		)))
		.fetch_one(&mut fixture.db)
		.await?;
		assert_eq!(rows, 1, "{table}");
	}
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_fault_outside_the_message_stops_the_worker_without_recording_it() -> Result<()> {
	const RENAME: &str = "ALTER TABLE edda_galaxy.evidence RENAME TO evidence_away";
	const RESTORE: &str = "ALTER TABLE edda_galaxy.evidence_away RENAME TO evidence";
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	fixture
		.sql(
			"CREATE FUNCTION public.slow() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN PERFORM pg_sleep(10); RETURN NEW; END $$;
			CREATE FUNCTION public.raise_full() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN RAISE EXCEPTION 'disk full' USING ERRCODE = '53100'; END $$",
		)
		.await?;
	for (sqlstate, before, after) in [
		("42P01", RENAME, RESTORE),
		(
			"55P03",
			"BEGIN; LOCK TABLE edda_galaxy.evidence IN ACCESS EXCLUSIVE MODE",
			"ROLLBACK",
		),
		(
			"57014",
			"CREATE TRIGGER fault BEFORE INSERT ON edda_galaxy.evidence FOR EACH ROW EXECUTE FUNCTION public.slow()",
			"DROP TRIGGER fault ON edda_galaxy.evidence",
		),
		(
			"53100",
			"CREATE TRIGGER fault BEFORE INSERT ON edda_galaxy.evidence FOR EACH ROW EXECUTE FUNCTION public.raise_full()",
			"DROP TRIGGER fault ON edda_galaxy.evidence",
		),
	] {
		fixture.restart_with(&[jump(1)]).await?;
		fixture.work().await?;
		fixture.capture(&[jump(2)])?;
		fixture.sql(before).await?;
		let plain = fixture.url.clone();
		let limit = if sqlstate == "57014" {
			"statement_timeout"
		} else {
			"lock_timeout"
		};
		fixture.url = format!("{plain}&options=-c%20{limit}%3D300ms");
		let error = fixture.work().await.expect_err(sqlstate);
		fixture.url = plain;
		let code = error
			.downcast_ref::<sqlx::Error>()
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code);
		assert_eq!(code.as_deref(), Some(sqlstate), "{error:#}");
		assert_eq!(fixture.ack()?, 1, "{sqlstate}");
		assert_eq!(fixture.held()?, [], "{sqlstate}");
		assert_eq!(fixture.quarantined()?, [0_u64; 0], "{sqlstate}");

		fixture.sql(after).await?;
		fixture.work().await?;
		assert_eq!(fixture.ack()?, 2, "{sqlstate}");
	}
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_database_that_refuses_everything_stops_the_worker_before_the_run() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	let run = u64::from(MAX_RUN);
	fixture.restart_with(&[jump(1), jump(2)]).await?;
	fixture.work().await?;
	// Messages the database is not asked about do not end the run.
	let mut messages = Vec::new();
	for address in 3..run + 10 {
		messages.extend([jump(address), unsupported()]);
	}
	let last = 2 + messages.len() as u64;
	fixture.capture(&messages)?;
	fixture
		.sql("ALTER TABLE edda_galaxy.evidence ADD CONSTRAINT refuse CHECK (false) NOT VALID")
		.await?;
	for _ in 0..2 {
		let error = format!("{:#}", fixture.work().await.expect_err("guard"));
		assert!(
			error.contains(&format!("refused {run} messages")),
			"{error}"
		);
		assert!(error.contains("after sequence 2."), "{error}");
		assert!(error.contains("(SQLSTATE 23514)"), "{error}");
		assert_eq!(fixture.ack()?, 2);
		assert_eq!(fixture.held()?, []);
	}
	fixture
		.sql("ALTER TABLE edda_galaxy.evidence DROP CONSTRAINT refuse")
		.await?;
	fixture.work().await?;
	assert_eq!(fixture.ack()?, last);
	assert!(
		fixture
			.held()?
			.iter()
			.all(|(_, kind, _)| kind == "unsupported_schema")
	);

	// Shorter runs with an accepted message in between are data faults.
	let poison = |count: u32| (0..count).map(|_| with(jump(1), "StarSystem", json!("a\0b")));
	let mut messages: Vec<_> = poison(MAX_RUN - 1).collect();
	messages.push(jump(5_000));
	messages.extend(poison(MAX_RUN - 1));
	fixture.restart_with(&messages).await?;
	fixture.work().await?;
	assert_eq!(fixture.ack()?, messages.len() as u64);
	assert_eq!(fixture.held()?.len(), messages.len() - 1);
	Ok(())
}

/// A message that changes nothing is a duplicate after the first restart. It
/// must not end the run then, or each restart records another part of it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn restarts_do_not_advance_through_a_run_with_messages_that_change_nothing() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	fixture.restart_with(&[jump(1)]).await?;
	fixture.work().await?;
	let mut messages = Vec::new();
	for group in 0..12 {
		messages.extend((0..40).map(|n| jump(1_000 + group * 100 + n)));
		messages.push(with(
			jump(1),
			"timestamp",
			json!(format!("2026-10-30T00:00:{group:02}Z")),
		));
	}
	fixture.capture(&messages)?;
	fixture
		.sql("ALTER TABLE edda_galaxy.entity ADD CONSTRAINT refuse CHECK (false) NOT VALID")
		.await?;
	for restart in 0..4 {
		let error = format!("{:#}", fixture.work().await.expect_err("guard"));
		assert!(error.contains("after sequence 1."), "{restart}: {error}");
		assert_eq!(fixture.ack()?, 1, "{restart}");
		assert_eq!(fixture.held()?, [], "{restart}");
	}
	fixture
		.sql("ALTER TABLE edda_galaxy.entity DROP CONSTRAINT refuse")
		.await?;
	fixture.work().await?;
	assert_eq!(fixture.ack()?, 1 + messages.len() as u64);
	assert_eq!(fixture.held()?, []);
	Ok(())
}

/// Between duplicates, refusals that the ledger already holds would otherwise
/// add up to the bound.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_rewound_worker_passes_over_refusals_it_already_holds() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	let messages: Vec<_> = (1..=u64::from(MAX_RUN) + 10)
		.flat_map(|n| [with(jump(1_000 + n), "StarSystem", json!("a\0b")), jump(n)])
		.collect();
	fixture.restart_with(&messages).await?;
	fixture.work().await?;
	let held = fixture.held()?;
	assert_eq!(held.len(), messages.len() / 2);
	fixture.replay = Some(1);
	fixture.work().await?;
	assert_eq!(fixture.ack()?, messages.len() as u64);
	assert_eq!(fixture.held()?, held);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_nested_schema_reference_does_not_reach_the_stored_report() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	let mut message = jump(1);
	message["$schemaRef"] = nested(120);
	fixture.restart_with(&[message]).await?;
	fixture.work().await?;
	let state: Value = storage::load(&fixture.root().join("worker-state.json"))?;
	assert_eq!(state["processed_through"], 1);
	assert_eq!(state["last_outcome"]["schema"], Value::Null);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn the_ack_waits_for_the_end_of_a_run_of_refusals() -> Result<()> {
	fn entry(sequence: u64) -> Entry {
		Entry {
			sequence,
			schema: None,
			event: None,
			classification: Classification::Rejected,
			reason: None,
			bytes: 1,
			captured_at: 0,
			checksum: [0; 32],
		}
	}
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let fixture = Fixture::new(&pg).await?;
	let mut db = projection_db(Some(&fixture.url)).await?;
	let policy = checkpoint::Policy {
		records: 1,
		interval: Duration::from_secs(3_600),
	};
	let mut patience = Patience::standard();
	let mut checkpoint = checkpoint::Worker::open(fixture.root(), "scope".into(), 0, policy)?;
	let outside = json!({"report": {"scope": "outside"}});
	let refused = json!({"sqlstate": "22P05", "error": "refused"});
	let accepted =
		json!({"report": {"scope": "selected", "report": {"ignored": false, "duplicate": false}}});
	let mut sequence = 0;
	for (report, durable) in [
		(&outside, 1),
		(&refused, 1),
		(&outside, 1),
		(&refused, 1),
		(&accepted, 5),
		(&refused, 5),
	] {
		sequence += 1;
		checkpoint
			.watch_refusals(&mut db, &mut patience, report)
			.await?;
		checkpoint.completed(entry(sequence), report.clone())?;
		checkpoint.publish_if_due(&mut db, &mut patience).await?;
		// An interrupted worker publishes unconditionally.
		checkpoint.publish(&mut db, &mut patience).await?;
		assert_eq!(fixture.ack()?, durable, "after {sequence}");
	}
	// Other messages do not hold the ACK back without end.
	for _ in 1..MAX_HELD_BACK {
		assert_eq!(checkpoint.durable(), 5);
		sequence += 1;
		checkpoint.completed(entry(sequence), outside.clone())?;
		checkpoint.publish_if_due(&mut db, &mut patience).await?;
	}
	assert_eq!(checkpoint.durable(), sequence);
	Ok(())
}

/// Refuse each of `steps` `times` times, from the second refused message on.
fn refusing_in_a_run(steps: &'static [Step], times: u32) -> Gate {
	let rejected = AtomicU32::new(0);
	let left: Vec<_> = steps.iter().map(|_| AtomicU32::new(times)).collect();
	Gate::new(move |step| {
		if step == Step::Rejected {
			rejected.fetch_add(1, Relaxed);
		}
		let due = steps.iter().zip(&left).any(|(due, left)| {
			*due == step
				&& rejected.load(Relaxed) >= 2
				&& left
					.try_update(Relaxed, Relaxed, |left| left.checked_sub(1))
					.is_ok()
		});
		if due {
			return Err(std::io::ErrorKind::PermissionDenied.into());
		}
		Ok(())
	})
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn refused_storage_never_records_an_undecided_run() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	let poison = || with(jump(9), "StarSystem", json!("a\0b"));
	fixture
		.restart_with(&[jump(1), jump(2), poison(), poison()])
		.await?;
	let mut rest = Some([jump(5), jump(6)]);
	let hour = Duration::from_hours(1);
	let second = Duration::from_secs(1);
	let forever = || std::future::pending::<std::io::Result<()>>();
	let gone = |steps, times| {
		let mut patience = Patience::new(hour, forever()).looking_for_executable(|| true);
		patience.gate = refusing_in_a_run(steps, times);
		patience
	};
	let given_up = |steps| {
		let mut patience = Patience::new(second, forever());
		patience.gate = refusing_in_a_run(steps, u32::MAX);
		patience
	};
	let shutdown = {
		let in_run = Arc::new(tokio::sync::Notify::new());
		let signal = in_run.clone();
		let mut patience = Patience::new(hour, async move {
			signal.notified().await;
			Ok(())
		});
		let gate = refusing_in_a_run(&[Step::Read], u32::MAX);
		patience.gate = Gate::new(move |step| gate.pass(step).inspect_err(|_| in_run.notify_one()));
		patience
	};
	for (what, patience, message) in [
		(
			"executable gone at the end of the queue",
			gone(&[Step::Rejected], 2),
			"executable was removed",
		),
		("read", given_up(&[Step::Read]), "kept failing"),
		("ledger lookup", given_up(&[Step::Outcomes]), "kept failing"),
		("quarantine", given_up(&[Step::Rejected]), "kept failing"),
		(
			"executable gone",
			gone(&[Step::Read], u32::MAX),
			"executable was removed",
		),
		(
			"executable gone, but stored",
			gone(&[Step::Rejected], 2),
			"executable was removed",
		),
		("shutdown", shutdown, "interrupted"),
	] {
		let error = format!("{:#}", fixture.work_with(patience).await.expect_err(what));
		assert!(error.contains(message), "{what}: {error}");
		// The first refusal published what came before it, and nothing since.
		assert_eq!(fixture.ack()?, 2, "{what}");
		assert_eq!(fixture.held()?, [], "{what}");
		let ledger = Ledger::open(fixture.root())?;
		assert_eq!(ledger.unrecorded(1, 2)?, 0, "{what}");
		assert_eq!(ledger.unrecorded(3, 6)?, 4, "{what}");
		if let Some(rest) = rest.take() {
			fixture.capture(&rest)?;
		}
	}

	// Storage that works again lets the run end with the next accepted message.
	let mut patience = Patience::new(hour, forever());
	patience.gate = refusing_in_a_run(&[Step::Read, Step::Rejected, Step::Outcomes, Step::Ack], 3);
	fixture.work_with(patience).await?;
	assert_eq!(fixture.ack()?, 6);
	assert_eq!(Ledger::open(fixture.root())?.unrecorded(1, 6)?, 0);
	let held: Vec<_> = fixture.held()?.into_iter().map(|held| held.0).collect();
	assert_eq!(held, [3, 4]);
	assert_eq!(fixture.quarantined()?, [3, 4]);
	let systems: Vec<String> =
		sqlx::query_scalar("SELECT key FROM edda_galaxy.entity WHERE kind='system' ORDER BY key")
			.fetch_all(&mut fixture.db)
			.await?;
	assert_eq!(systems, ["1", "2", "5", "6"]);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn retry_rejected_passes_over_a_file_the_database_refuses() -> Result<()> {
	let pg = IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let mut fixture = Fixture::new(&pg).await?;
	let rejected = fixture.root().join("rejected");
	fs::create_dir_all(&rejected)?;
	let files = [
		("a", with(jump(1), "StarSystem", json!("a\0b")), false),
		("b", jump(2), true),
		("c", with(jump(3), "StarPos", json!([0, 0, 1e7])), false),
		("d", jump(4), true),
	];
	for (name, message, _) in &files {
		let file = fs::File::create(rejected.join(name).with_extension("zlib"))?;
		let mut encoder = flate2::write::ZlibEncoder::new(file, flate2::Compression::fast());
		encoder.write_all(&serde_json::to_vec(message)?)?;
		encoder.finish()?;
	}
	// A message without its table stays rejected.
	let held = rejected.join("e.zlib");
	let mut encoder =
		flate2::write::ZlibEncoder::new(fs::File::create(&held)?, flate2::Compression::fast());
	encoder.write_all(&serde_json::to_vec(&organic(5))?)?;
	encoder.finish()?;
	fixture.sql(DROP_ORGANIC).await?;
	let guard = fixture.guard();
	retry_rejected(fixture.root(), Some(&fixture.url), 65_536, &guard).await?;
	assert!(!held.with_extension("projected.json").exists());
	edda_galaxy::migrate(&mut fixture.db).await?;
	retry_rejected(fixture.root(), Some(&fixture.url), 65_536, &guard).await?;
	assert!(held.with_extension("projected.json").exists());
	for (name, _, projected) in files {
		let receipt = rejected.join(name).with_extension("projected.json");
		assert_eq!(receipt.exists(), projected, "{name}");
	}
	Ok(())
}
