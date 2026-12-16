//! The typed tables as the only ones that a root fills. None of these databases
//! has the tables that they replace.
use crate::{
	Artifact, ImportMode, MonthMode, Patience, Progress, ResourceGuard, atomic, checkpoint,
	configure_scope, db, import_with_shutdown, init, maintenance, replay, reporting,
	scope::Scope,
	spansh_chain, spool, storage,
	store::{self, Store},
	worker,
};
use anyhow::{Context, Result, ensure};
use clap::Parser;
use edda_galaxy::write_timing::{Phase, observe};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs, io::Write as _, path::Path, time::Duration, time::SystemTime};

const ADDRESS: u64 = 2_557_351_138_058;
const PORT: i64 = 128_000_000;

/// Everything that the typed tables replace.
const RETAINED: [&str; 9] = [
	"entity",
	"evidence",
	"system_record_chunk",
	"system_record_location",
	"body_signal",
	"body_value",
	"body_footfall",
	"body_organic",
	"station_stock",
];

/// A system beside the one at [`ADDRESS`], which has the number 9.
fn address(number: u64) -> u64 {
	(ADDRESS & ((1 << 38) - 1)) | (number << 38)
}

fn name(number: u64) -> String {
	format!("Col 359 Sector IL-V c3-{number}")
}

fn envelope(schema: &str, message: &Value) -> Value {
	json!({"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
		"header": {"gameversion": "4.5.0.0"}, "message": message})
}

pub(crate) fn jump(number: u64, at: &str, population: i64) -> Value {
	envelope(
		"journal/1",
		&json!({"event": "FSDJump", "timestamp": at, "StarSystem": name(number),
			"SystemAddress": address(number), "StarPos": [-251.25, 130.75, 294.6875],
			"Population": population, "SystemAllegiance": "Independent",
			"SystemGovernment": "$government_Democracy;", "SystemEconomy": "$economy_HighTech;",
			"SystemSecondEconomy": "$economy_Refinery;", "SystemSecurity": "$SYSTEM_SECURITY_low;"}),
	)
}

fn trade(number: u64, at: &str, price: i32) -> Value {
	envelope(
		"commodity/3",
		&json!({"timestamp": at, "systemName": name(number), "stationName": "Example Port",
			"marketId": PORT, "commodities": [{"name": "gold", "meanPrice": 1, "buyPrice": price,
				"stock": 5, "stockBracket": 1, "sellPrice": price - 1, "demand": 0, "demandBracket": 0}]}),
	)
}

fn record(number: u64, at: &str, population: i64) -> Value {
	json!({"id64": address(number), "name": name(number), "date": at, "bodyCount": 1,
		"population": population, "allegiance": "Independent", "government": "Democracy",
		"primaryEconomy": "High Tech", "secondaryEconomy": "Refinery", "security": "Low",
		"coords": {"x": -251.25, "y": 130.75, "z": 294.6875}, "bodies": [], "stations": []})
}

pub(crate) struct Fixture {
	pub(crate) url: String,
	db: PgConnection,
	directory: tempfile::TempDir,
	pub(crate) guard: ResourceGuard,
}

impl Fixture {
	pub(crate) async fn start(pg: &IsolatedPostgres) -> Result<Self> {
		let database = pg.create_database().await?;
		let url = format!(
			"postgresql:///{}?host={}&port={}&user={}",
			database.name(),
			pg.socket_dir().to_str().context("socket path")?,
			database.options().get_port(),
			database.options().get_username()
		);
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		for table in RETAINED {
			sqlx::raw_sql(&format!("DROP TABLE edda_galaxy.{table} CASCADE"))
				.execute(&mut db)
				.await?;
		}
		edda_galaxy_store::install(&mut db).await?;
		let directory = tempfile::tempdir()?;
		let root = directory.path();
		init(root)?;
		configure_scope(root, Scope::All { all: true })?;
		let guard = ResourceGuard {
			no_skip_replays: false,
			root: root.into(),
			database_volume: Some(root.into()),
			reserve: 1,
			reporting: reporting::Config::default(),
			fence: None,
			hosted: false,
		};
		let limit = guard.storage_limit(None, true, Some(1))?;
		let anchor = crate::budget::tests::anchor(1);
		crate::budget::configure(root, &anchor, vec![], 0, None, limit)?;
		store::configure(root, Store::Typed, &mut db).await?;
		Ok(Self {
			url,
			db,
			directory,
			guard,
		})
	}

	pub(crate) fn root(&self) -> &Path {
		self.directory.path()
	}

	pub(crate) fn push(&self, message: &Value) -> Result<()> {
		let mut queue = spool::Queue::open(self.root(), u64::MAX, 0)?;
		queue.push_batch(&[spool::Record::encode(message, SystemTime::now())?])?;
		Ok(())
	}

	/// Merges the messages that wait.
	pub(crate) async fn drain(&self) -> Result<()> {
		worker(
			self.root(),
			Some(&self.url),
			true,
			None,
			checkpoint::Policy::default(),
			None,
			&self.guard,
			Patience::standard(),
		)
		.await
	}

	fn artifact(&self, kind: &str, records: &[Value]) -> Result<Artifact> {
		let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
		if kind == "archive" {
			for record in records {
				writeln!(encoder, "{record}")?;
			}
		} else {
			serde_json::to_writer(&mut encoder, records)?;
		}
		let bytes = encoder.finish()?;
		let end: chrono::DateTime<chrono::Utc> = "2026-12-11T04:00:00Z".parse()?;
		let artifact = Artifact {
			url: match kind {
				"archive" => crate::archive_url(end.date_naive(), "Commodity"),
				_ => format!("https://example.invalid/{kind}.gz"),
			},
			bytes: bytes.len() as u64,
			sha256: None,
			etag: format!("\"{kind} {}\"", records.len()),
			encoding: "gzip".into(),
			kind: kind.into(),
			coverage_start: end - chrono::Duration::days(1),
			coverage_end: end,
		};
		// The artifact keeps the file.
		let input = self.root().join(format!("{kind}.gz"));
		fs::write(&input, bytes)?;
		crate::download::adopt(self.root(), &artifact, &input)?;
		Ok(artifact)
	}

	async fn import(&self, artifact: &Artifact) -> Result<()> {
		import_with_shutdown(
			self.root(),
			Some(&self.url),
			artifact,
			16_777_216,
			&self.guard,
			ImportMode::Local {
				month_mode: MonthMode::Bootstrap,
			},
			std::future::pending(),
		)
		.await
		.map(|_| ())
	}

	fn progress(&self, artifact: &Artifact) -> Result<Progress> {
		let intake = store::intake(self.root(), &Scope::All { all: true })?;
		let path = format!("imports/{}-{intake}.json", artifact.id());
		Progress::load(&self.root().join(path), &intake)
	}

	async fn replay(&self) -> Result<Value> {
		#[derive(Parser)]
		struct Arguments {
			#[command(flatten)]
			options: replay::Options,
		}
		let options = Arguments::parse_from(["replay", "--apply"]).options;
		let run = replay::run(
			self.root(),
			Some(&self.url),
			&options,
			&self.guard,
			std::future::pending(),
		);
		Ok(run.await?.0)
	}

	pub(crate) async fn population(&mut self, number: u64) -> Result<i64> {
		Ok(
			sqlx::query_scalar("SELECT population FROM galaxy.system WHERE address = $1")
				.bind(address(number).cast_signed())
				.fetch_one(&mut self.db)
				.await?,
		)
	}

	pub(crate) async fn count(&mut self, sql: &str) -> Result<i64> {
		Ok(sqlx::query_scalar(sql).fetch_one(&mut self.db).await?)
	}

	/// The stored galaxy, without numbers that the database gives out.
	async fn galaxy(&mut self) -> Result<Value> {
		Ok(sqlx::query_scalar(
			"SELECT jsonb_build_object(
				'systems', (SELECT jsonb_agg(to_jsonb(s) ORDER BY address) FROM galaxy.system s),
				'stations', (SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM galaxy.station s),
				'market', (SELECT jsonb_agg(to_jsonb(m) ORDER BY station_id, commodity_id)
					FROM galaxy.market m))",
		)
		.fetch_one(&mut self.db)
		.await?)
	}
}

#[derive(Clone, Copy, Debug)]
enum Step {
	Messages,
	Dump,
	Archive,
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL fixture"]
async fn a_dump_messages_and_an_archive_give_the_same_rows_in_any_order() -> Result<()> {
	use Step::{Archive, Dump, Messages};
	let mut pg = IsolatedPostgres::start().await?;
	let mut results = Vec::new();
	for steps in [
		[Messages, Dump, Archive],
		[Messages, Archive, Dump],
		[Dump, Messages, Archive],
		[Dump, Archive, Messages],
		[Archive, Messages, Dump],
		[Archive, Dump, Messages],
	] {
		let mut fixture = Fixture::start(&pg).await?;
		// Each of them has the newest report of something.
		fixture.push(&trade(9, "2026-12-10T15:00:00Z", 200))?;
		fixture.push(&jump(9, "2026-12-10T12:00:00Z", 1_000))?;
		fixture.push(&jump(10, "2026-12-10T22:00:00Z", 2_200))?;
		let dump = fixture.artifact(
			"day",
			&[
				record(9, "2026-12-10T18:00:00Z", 1_100),
				record(10, "2026-12-10T18:00:00Z", 2_000),
				record(11, "2026-12-10T18:00:00Z", 3_000),
			],
		)?;
		let archive = fixture.artifact(
			"archive",
			&[
				trade(9, "2026-12-10T16:00:00Z", 300),
				jump(11, "2026-12-10T20:00:00Z", 3_300),
			],
		)?;
		for step in steps {
			match step {
				Messages => fixture.drain().await?,
				Dump => fixture.import(&dump).await?,
				Archive => fixture.import(&archive).await?,
			}
		}
		// A trade can arrive before its system. The tables then hold it, so neither
		// the spool nor another pass over the archive has to.
		assert_eq!(fixture.replay().await?["selected"], 0, "{steps:?}");
		assert_eq!(fixture.progress(&archive)?.deferred, 0, "{steps:?}");
		let held = "SELECT count(*) FROM galaxy.held_message";
		assert_eq!(fixture.count(held).await?, 0, "{steps:?}");
		assert_eq!(fixture.population(9).await?, 1_100, "{steps:?}");
		assert_eq!(fixture.population(10).await?, 2_200, "{steps:?}");
		assert_eq!(fixture.population(11).await?, 3_300, "{steps:?}");
		let price = "SELECT buy_price::bigint FROM galaxy.market";
		assert_eq!(fixture.count(price).await?, 300, "{steps:?}");
		assert_eq!(storage::ack(fixture.root())?, 3);
		results.push((steps, fixture.galaxy().await?));
	}
	pg.stop().await?;
	for (steps, galaxy) in &results[1..] {
		assert_eq!(galaxy, &results[0].1, "{steps:?}");
	}
	Ok(())
}

/// Lets the database fail, as it would if it were stopped, at one system.
async fn fail_at(db: &mut PgConnection, number: u64) -> Result<()> {
	sqlx::raw_sql(&format!(
		"CREATE FUNCTION public.fail() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN RAISE EXCEPTION 'fixture stops here' USING ERRCODE = '57P01'; END $$;
		CREATE TRIGGER fail BEFORE INSERT ON galaxy.system FOR EACH ROW
			WHEN (NEW.address = {}) EXECUTE FUNCTION public.fail()",
		address(number)
	))
	.execute(db)
	.await?;
	Ok(())
}

async fn recover(db: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql("DROP FUNCTION public.fail() CASCADE")
		.execute(db)
		.await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL fixture"]
async fn a_failure_at_any_point_loses_no_message_and_no_dump() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	for number in 20..24 {
		fixture.push(&jump(number, "2026-12-10T12:00:00Z", 1_000))?;
	}
	fail_at(&mut fixture.db, 22).await?;
	assert!(fixture.drain().await.is_err());
	assert_eq!(storage::ack(fixture.root())?, 0);
	let queued = spool::Reader::open(fixture.root())?.retained_after(0, 9, 9)?;
	assert_eq!(queued.len(), 4);
	recover(&mut fixture.db).await?;
	fixture.drain().await?;
	assert_eq!(storage::ack(fixture.root())?, 4);
	let systems = "SELECT count(*) FROM galaxy.system";
	assert_eq!(fixture.count(systems).await?, 4);

	// The database can also be an older copy than the spool.
	sqlx::raw_sql(&format!(
		"DELETE FROM galaxy.system WHERE address = {};
		UPDATE galaxy.source_position SET position = 3 WHERE source = 'eddn'",
		address(23)
	))
	.execute(&mut fixture.db)
	.await?;
	fixture.drain().await?;
	assert_eq!(fixture.count(systems).await?, 4);

	// The second part of a dump fails, and the first is not read again.
	let records: Vec<_> = (100..2_600)
		.map(|number| record(number, "2026-12-10T18:00:00Z", 1_000))
		.collect();
	let dump = fixture.artifact("day", &records)?;
	fail_at(&mut fixture.db, 100 + 1_500).await?;
	assert!(fixture.import(&dump).await.is_err());
	assert_eq!(fixture.progress(&dump)?.ordinal, 1_000);
	assert_eq!(fixture.count(systems).await?, 1_004);
	recover(&mut fixture.db).await?;
	fail_at(&mut fixture.db, 100).await?;
	fixture.import(&dump).await?;
	let progress = fixture.progress(&dump)?;
	assert!(progress.complete);
	assert_eq!((progress.ordinal, progress.selected), (2_500, 2_500));
	assert_eq!(fixture.count(systems).await?, 2_504);
	let merged = "SELECT count(*) FROM galaxy.source_position
		WHERE source LIKE 'spansh %' AND position = 1";
	assert_eq!(fixture.count(merged).await?, 1);
	drop(fixture);
	pg.stop().await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL fixture"]
async fn a_dump_waits_while_a_worker_is_behind() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.eddn_worker_status
			(host, root, scope_hash, ack, captured_through, started_at, updated_at)
		VALUES ('fixture', '/fixture', 'fixture', 1, 5000, now(), now())",
	)
	.execute(&mut fixture.db)
	.await?;
	let dump = fixture.artifact("day", &[record(9, "2026-12-10T18:00:00Z", 1_100)])?;
	{
		let import = fixture.import(&dump);
		tokio::pin!(import);
		let wait = tokio::time::timeout(Duration::from_secs(3), &mut import);
		assert!(wait.await.is_err());
		let mut other = db(Some(&fixture.url)).await?;
		let systems: i64 = sqlx::query_scalar("SELECT count(*) FROM galaxy.system")
			.fetch_one(&mut other)
			.await?;
		assert_eq!(systems, 0);
		// One that stopped reporting holds nothing up.
		sqlx::raw_sql(
			"UPDATE edda_galaxy.eddn_worker_status SET updated_at = now() - interval '1 hour'",
		)
		.execute(&mut other)
		.await?;
		import.await?;
	}
	assert_eq!(fixture.population(9).await?, 1_100);
	drop(fixture);
	pg.stop().await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL fixture"]
async fn a_change_of_tables_takes_over_what_they_have() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let switch =
		async |fixture: &mut Fixture, store| store::configure(&root, store, &mut fixture.db).await;
	switch(&mut fixture, Store::Retained).await?;
	for number in 20..24 {
		fixture.push(&jump(number, "2026-12-10T12:00:00Z", 1_000))?;
	}
	// The other tables have three messages, and the typed ones have two.
	atomic(&root.join("ack.json"), &3)?;
	let merged = fixture.artifact("day", &[record(9, "2026-12-10T18:00:00Z", 1_100)])?;
	let skipped = fixture.artifact("week", &[record(9, "2026-12-10T18:00:00Z", 1_100)])?;
	for (source, position) in [
		("eddn".into(), 2),
		(spansh_chain::source(&merged.id()), 1),
		(spansh_chain::source(&skipped.id()), 0),
		(spansh_chain::source("unknown"), 1),
	] {
		sqlx::query("INSERT INTO galaxy.source_position (source, position) VALUES ($1, $2)")
			.bind(source)
			.bind(position)
			.execute(&mut fixture.db)
			.await?;
	}

	let busy = storage::lock(&root, "worker.lock")?;
	assert!(switch(&mut fixture, Store::Typed).await.is_err());
	drop(busy);
	let report = switch(&mut fixture, Store::Typed).await?;
	assert_eq!(report["ack"], 3);
	assert_eq!(report["dumps"]["known"], 2);
	assert_eq!(report["dumps"]["without_manifest"], json!(["unknown"]));
	assert_eq!(report["dumps"]["covered_until"], "2026-12-10T22:00:00Z");
	assert_eq!(switch(&mut fixture, Store::Typed).await?["changed"], false);

	// Neither dump is merged again, and the one left out stays marked.
	fixture.import(&merged).await?;
	fixture.import(&skipped).await?;
	assert_eq!(
		fixture.count("SELECT count(*) FROM galaxy.system").await?,
		0
	);
	let zero = "SELECT count(*) FROM galaxy.source_position WHERE position = 0";
	assert_eq!(fixture.count(zero).await?, 1);

	fixture.drain().await?;
	assert_eq!(storage::ack(&root)?, 4);
	let systems = "SELECT count(*) FROM galaxy.system";
	assert_eq!(fixture.count(systems).await?, 2);

	let status = store::status(&root, &mut fixture.db).await?;
	assert_eq!(status["store"], "typed");
	assert_eq!(status["typed_ready"], true);
	assert_eq!(status["typed"]["messages_through"], 4);
	assert_eq!(status["typed"]["dumps_left_out"], 1);

	// On the way back, the other tables get what they missed.
	let report = switch(&mut fixture, Store::Retained).await?;
	assert_eq!(
		(&report["ack"], &report["deleted_messages"]),
		(&json!(3), &json!(0))
	);
	drop(fixture);
	pg.stop().await?;
	Ok(())
}

/// Serves one dump for every tier until it is dropped.
fn serve(body: Vec<u8>) -> Result<String> {
	use std::io::{BufRead, BufReader};
	let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
	let address = format!("http://{}", listener.local_addr()?);
	std::thread::spawn(move || -> Result<()> {
		for socket in listener.incoming() {
			let mut socket = BufReader::new(socket?);
			let mut request = String::new();
			socket.read_line(&mut request)?;
			let mut line = String::new();
			while socket.read_line(&mut line)? > 2 {
				line.clear();
			}
			let tier = request.split_whitespace().nth(1).context("path")?;
			let mut socket = socket.into_inner();
			write!(
				socket,
				"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\nETag: \"{tier}\"\r\nLast-Modified: Fri, 11 Dec 2026 04:39:29 GMT\r\n\r\n",
				body.len()
			)?;
			if request.starts_with("GET") {
				socket.write_all(&body)?;
			}
		}
		Ok(())
	});
	Ok(address)
}

async fn until(db: &mut PgConnection, condition: &str) -> Result<()> {
	for _ in 0..300 {
		if sqlx::query_scalar(&format!("SELECT coalesce(({condition}), false)"))
			.fetch_one(&mut *db)
			.await?
		{
			return Ok(());
		}
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	anyhow::bail!("not reached: {condition}")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit loopback HTTP and isolated PostgreSQL fixture"]
async fn maintain_merges_messages_and_dumps_and_reports_both() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut fixture = Fixture::start(&pg).await?;
	let root = fixture.root().to_owned();
	let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
	let records = [record(9, "2026-12-10T21:59:00Z", 1_100)];
	serde_json::to_writer(&mut encoder, &records)?;
	let address = serve(encoder.finish()?)?;
	let settings = maintenance::Settings {
		root: root.clone(),
		day_url: format!("{address}/day"),
		week_url: format!("{address}/week"),
		month_url: format!("{address}/month"),
		reserve_bytes: 1,
		bootstrap_month: true,
		allow_loopback_http: true,
		..maintenance::Settings::default()
	};
	fixture.push(&jump(9, "2026-12-10T12:00:00Z", 1_000))?;
	fixture.push(&jump(10, "2026-12-10T12:00:00Z", 2_000))?;
	fixture.push(&envelope("journal/1/test", &json!({})))?;
	// Its system comes only after the dump.
	fixture.push(&trade(11, "2026-12-10T12:30:00Z", 300))?;
	let (stop, mut stopping) = tokio::sync::watch::channel(false);
	let (url, guard) = (fixture.url.clone(), fixture.guard.clone());
	let config = |once| {
		maintenance::Config::cli(
			settings.clone(),
			Some(url.clone()),
			guard.clone(),
			once,
			false,
		)
	};
	let running = maintenance::run(config(false), async move {
		let _ = stopping.wait_for(|stopping| *stopping).await;
		Ok(())
	});
	let watching = async {
		let idle = "SELECT phase = 'idle' FROM edda_galaxy.maintenance_status";
		until(&mut fixture.db, idle).await?;
		let held = "SELECT count(*) = 1 FROM galaxy.held_message WHERE NOT is_ready";
		until(&mut fixture.db, held).await?;
		// It goes on with messages while it waits for the next dump.
		fixture.push(&jump(11, "2026-12-10T12:00:00Z", 3_000))?;
		let merged = "SELECT ack = 5 FROM edda_galaxy.eddn_worker_status";
		until(&mut fixture.db, merged).await?;
		stop.send_replace(true);
		Ok(())
	};
	tokio::try_join!(running, watching)?;

	assert_eq!(storage::ack(&root)?, 5);
	assert_eq!(fixture.population(9).await?, 1_100);
	assert_eq!(fixture.population(11).await?, 3_000);
	let traded = "SELECT buy_price::bigint FROM galaxy.market";
	assert_eq!(fixture.count(traded).await?, 300);
	let held = "SELECT count(*) FROM galaxy.held_message";
	assert_eq!(fixture.count(held).await?, 0);
	let outcomes: Vec<(i64, String)> = sqlx::query_as(
		"SELECT sequence, classification FROM edda_galaxy.eddn_recent_outcome ORDER BY sequence",
	)
	.fetch_all(&mut fixture.db)
	.await?;
	let outcomes: Vec<_> = outcomes.iter().map(|(_, text)| text.as_str()).collect();
	let expected = ["applied", "applied", "test_message", "applied", "applied"];
	assert_eq!(outcomes, expected);
	// The dashboard joins the two by their scope.
	let imported = "SELECT count(*) FROM edda_galaxy.import_progress p
		JOIN edda_galaxy.maintenance_status m ON m.chain_state->>'scope_hash' = p.scope_hash
		WHERE p.complete AND p.ordinal = 1";
	assert_eq!(fixture.count(imported).await?, 1);
	assert!(!root.join("spansh-coverage.json").exists());

	// A new process has nothing left to do.
	maintenance::run(config(true), std::future::pending()).await?;
	let state: Value = storage::load(&root.join("maintenance.json"))?;
	ensure!(state["result"] == "no newer snapshot", "{state}");

	// The time of each merge counts as that of applying messages.
	fixture.push(&jump(12, "2026-12-10T12:00:00Z", 4_000))?;
	let (send, receive) = std::sync::mpsc::channel();
	let observer = Box::new(move |sample| {
		if let Some((Phase::Apply, _, rows, false)) = sample {
			let _ = send.send(rows);
		}
	});
	observe(observer, fixture.drain()).await?;
	assert_eq!(receive.iter().collect::<Vec<u64>>(), [1]);
	drop(fixture);
	pg.stop().await?;
	Ok(())
}
