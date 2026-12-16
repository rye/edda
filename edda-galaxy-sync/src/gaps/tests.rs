use super::*;
use std::io::Write;

fn instant(value: &str) -> DateTime<Utc> {
	value.parse().unwrap()
}

fn day(value: &str) -> NaiveDate {
	value.parse().unwrap()
}

fn capture(root: &Path, kind: &str, at: &str) -> Result<()> {
	capture_at(root, kind, instant(at))
}

fn capture_at(root: &Path, kind: &str, at: DateTime<Utc>) -> Result<()> {
	crate::spool::CaptureLock::acquire(root)?.record_event(kind, "fixture", at, None)
}

fn options() -> FillOptions {
	FillOptions {
		max_days: 7,
		from: None,
		reserve_bytes: 0,
		max_record_bytes: 4096,
	}
}

fn probe(day: NaiveDate, family: &str) -> download::Artifact {
	archive_probe(
		day,
		format!("https://example.invalid/{family}-{day}.jsonl.bz2"),
	)
}

#[tokio::test]
async fn plans_overlapping_finalized_days_and_discovers_later_gaps() -> Result<()> {
	let root = tempfile::tempdir()?;
	let root = root.path();
	let now = instant("2024-05-07T03:00:00Z");
	for (kind, at) in [
		("capture_receipt", "2024-05-01T12:00:00Z"),
		("capture_stop", "2024-05-01T23:59:00Z"),
		("capture_start", "2024-05-02T00:00:00Z"),
		("capture_receipt", "2024-05-02T00:00:00Z"),
		("capture_loss", "2024-05-06T23:59:00Z"),
		("capture_failed", "2024-05-07T00:01:00Z"),
		("reconnect", "2024-05-07T00:00:00Z"),
		("capture_receipt", "2024-05-07T00:02:00Z"),
	] {
		capture(root, kind, at)?;
	}
	let history = read_gaps(root, now)?.unwrap();
	assert_eq!(history.gaps.len(), 2);
	assert_eq!(history.gaps[0].from, instant("2024-05-01T23:59:00Z"));
	assert_eq!(history.gaps[0].until, Some(instant("2024-05-02T00:00:00Z")));
	assert_eq!(history.gaps[1].until, Some(instant("2024-05-07T00:02:00Z")));
	let days = gap_days(&history.gaps, now);
	assert_eq!(
		days,
		["2024-05-01", "2024-05-02", "2024-05-06", "2024-05-07"]
			.map(day)
			.into()
	);
	let available = async |day, family| Ok(Some(probe(day, family)));
	let work = discover_work(
		days.clone(),
		finalized_before(now),
		&Receipts::new(),
		&options(),
		available,
	)
	.await?;
	let mut expected = Vec::new();
	for family in edda_galaxy::projected_archive_families() {
		expected.extend(["2024-05-01", "2024-05-02", "2024-05-06"].map(|date| (day(date), family)));
	}
	expected.sort_unstable_by_key(|&(day, family)| {
		let by_name = ["Commodity", "Outfitting", "Shipyard"].contains(&family);
		(family.ends_with(".FCMaterials"), by_name, day, family)
	});
	assert_eq!(
		work.archives
			.iter()
			.map(|&(d, f, _)| (d, f))
			.collect::<Vec<_>>(),
		expected
	);
	let receipts = expected
		.into_iter()
		.map(|(day, family)| (day, family.into()))
		.collect();
	let work = discover_work(
		days,
		finalized_before(now),
		&receipts,
		&options(),
		available,
	)
	.await?;
	assert_eq!(work.probed, 0);

	capture(root, "reconnect", "2024-05-08T01:00:00Z")?;
	capture(root, "capture_receipt", "2024-05-08T02:00:00Z")?;
	let early = instant("2024-05-09T01:59:59Z");
	let ready = instant("2024-05-09T02:00:00Z");
	let days = gap_days(&read_gaps(root, ready)?.unwrap().gaps, ready);
	let work = discover_work(
		days.clone(),
		finalized_before(early),
		&receipts,
		&options(),
		available,
	)
	.await?;
	assert!(
		work.archives
			.iter()
			.all(|&(d, _, _)| d == day("2024-05-07"))
	);
	let work = discover_work(
		days,
		finalized_before(ready),
		&receipts,
		&options(),
		available,
	)
	.await?;
	assert_eq!(
		work.archives
			.iter()
			.map(|&(day, _, _)| day)
			.collect::<BTreeSet<_>>(),
		[day("2024-05-07"), day("2024-05-08")].into()
	);
	Ok(())
}

#[test]
fn messages_abandoned_before_midnight_keep_their_day() -> Result<()> {
	let root = tempfile::tempdir()?;
	let root = root.path();
	let now = instant("2024-05-09T03:00:00Z");
	capture(root, "capture_receipt", "2024-05-01T12:00:00Z")?;
	// Capture waits for storage from 23:56 on and gives up after midnight. The
	// loss carries the receive time of the first abandoned message.
	capture(root, "capture_loss", "2024-05-01T23:56:00Z")?;
	capture(root, "capture_failed", "2024-05-02T00:04:00Z")?;
	crate::spool::CaptureLock::acquire(root)?.record_event(
		"capture_start",
		"fixture",
		instant("2024-05-02T00:05:00Z"),
		Some(instant("2024-05-01T23:55:59Z")),
	)?;
	capture(root, "capture_receipt", "2024-05-02T00:05:10Z")?;
	let gaps = read_gaps(root, now)?.unwrap().gaps;
	assert_eq!(gaps.len(), 1);
	assert_eq!(gaps[0].from, instant("2024-05-01T23:56:00Z"));
	assert_eq!(
		gap_days(&gaps, now),
		["2024-05-01", "2024-05-02"].map(day).into()
	);
	Ok(())
}

#[test]
fn restart_without_stop_uses_durable_spool_tail_or_last_receipt() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	crate::init(root)?;
	let restart = instant("2024-05-08T12:00:00Z");
	let until = "2024-05-08T13:00:00Z";
	let now = instant("2024-05-09T03:00:00Z");
	capture(root, "capture_start", "2024-05-01T11:00:00Z")?;
	capture(root, "capture_receipt", "2024-05-01T12:00:00Z")?;
	capture(root, "capture_start", "2024-05-08T12:00:00Z")?;
	capture(root, "capture_receipt", until)?;
	let history = read_gaps(root, now)?.unwrap();
	assert_eq!(history.gaps[0].from, instant("2024-05-01T12:00:00Z"));
	assert_eq!(gap_days(&history.gaps, now).len(), 8);

	// Retain the exact spool evidence from when the first process was killed.
	fs::remove_file(root.join("capture-events.jsonl"))?;
	capture(root, "capture_start", "2024-05-01T11:00:00Z")?;
	capture(root, "capture_receipt", "2024-05-01T12:00:00Z")?;
	let tail = instant("2024-05-05T12:00:00Z");
	let mut queue = crate::spool::Queue::open(root, 10_000, 0)?;
	queue.push_batch(&[crate::spool::Record::encode(&json!({}), tail.into())?])?;
	let stamp = queue.last_capture_before(restart)?;
	assert_eq!(stamp, Some(tail));
	drop(queue);
	crate::spool::CaptureLock::acquire(root)?.record_event(
		"capture_start",
		"fixture",
		restart,
		stamp,
	)?;
	capture(root, "capture_receipt", until)?;
	let history = read_gaps(root, now)?.unwrap();
	assert_eq!(
		history.gaps,
		[Gap {
			from: tail,
			until: Some(instant(until))
		}]
	);
	assert_eq!(
		gap_days(&history.gaps, now),
		["2024-05-05", "2024-05-06", "2024-05-07", "2024-05-08"]
			.map(day)
			.into()
	);
	Ok(())
}

#[tokio::test]
async fn reports_bad_lines_and_ignores_legacy_history() -> Result<()> {
	let root = tempfile::tempdir()?;
	let root = root.path();
	capture(root, "capture_start", "2024-01-01T01:00:00Z")?;
	capture(root, "reconnect", "2024-02-01T01:00:00Z")?;
	let legacy = super::status(root, None).await?.unwrap();
	assert_eq!(legacy["archive_gaps"]["has_receipt_history"], false);
	assert_eq!(legacy["archive_gaps"]["pending_days"], json!([]));
	capture(root, "capture_receipt", "2024-05-01T12:00:00Z")?;
	let mut log = fs::OpenOptions::new()
		.append(true)
		.open(root.join("capture-events.jsonl"))?;
	writeln!(log, "malformed event")?;
	let now = Utc::now();
	capture_at(root, "capture_loss", now - Duration::days(1))?;
	log.write_all(b"{\"kind\":\"capture_rece")?;
	let report = super::status(root, None).await?.unwrap();
	let gaps = &report["archive_gaps"];
	assert_eq!(gaps["has_receipt_history"], true);
	assert_eq!(gaps["invalid_capture_event_lines"], 1);
	assert_eq!(gaps["filled_days"], json!([]));
	assert_eq!(gaps["interruptions"].as_array().unwrap().len(), 1);
	assert_eq!(gaps["interruptions"][0]["until"], Value::Null);
	assert_eq!(
		gaps["pending_days"].as_array().unwrap().last().unwrap()["state"],
		"gap pending archive"
	);
	capture_at(root, "capture_receipt", now)?;
	let history = read_gaps(root, now)?.unwrap();
	assert_eq!(history.invalid_lines, 2);
	assert_eq!(history.gaps[0].until, Some(now));
	Ok(())
}

#[tokio::test]
async fn unavailable_days_do_not_starve_later_downloads() -> Result<()> {
	let first = day("2024-05-01");
	let second = day("2024-05-02");
	let third = day("2024-05-03");
	let families = || edda_galaxy::projected_archive_families();
	let filled = families()
		.filter(|&f| f != "Journal.Scan")
		.map(|f| (first, f.into()))
		.chain(
			families()
				.filter(|&f| !["Journal.Docked", "Commodity"].contains(&f))
				.map(|f| (second, f.into())),
		)
		.collect();
	let work = discover_work(
		[first, second, third].into(),
		day("2024-05-04"),
		&filled,
		&FillOptions {
			max_days: 1,
			..options()
		},
		async |d, family| Ok((d == third && family != "Journal.Scan").then(|| probe(d, family))),
	)
	.await?;
	assert!(work.archives.iter().all(|&(d, _, _)| d == third));
	assert!(
		work.archives
			.iter()
			.map(|&(_, family, _)| family)
			.collect::<Vec<_>>()
			.ends_with(&[
				"Commodity",
				"Outfitting",
				"Shipyard",
				"CAPI.FCMaterials",
				"Journal.FCMaterials"
			])
	);
	assert_eq!(
		work.pending
			.iter()
			.map(|row| row["state"].as_str().unwrap())
			.collect::<Vec<_>>(),
		[
			"gap pending archive",
			"gap pending archive",
			"gap pending location archive",
			"gap pending archive"
		]
	);
	assert_eq!(work.probed, families().count() + 2);
	Ok(())
}

#[test]
fn bounds_gap_download_retention_without_touching_manual_archives() -> Result<()> {
	let root = tempfile::tempdir()?;
	let cache = root.path().join("gap-archives");
	let old = "a".repeat(64);
	let current = "b".repeat(64);
	fs::create_dir_all(cache.join(&old))?;
	fs::create_dir_all(cache.join(&current))?;
	let manual = root.path().join("artifacts").join(&old);
	fs::create_dir_all(&manual)?;
	retain_download(&cache, Some(&current))?;
	assert!(!cache.join(&old).exists());
	assert!(cache.join(current).exists());
	retain_download(&cache, None)?;
	assert_eq!(fs::read_dir(cache)?.count(), 0);
	assert!(manual.exists());
	Ok(())
}

#[cfg(unix)]
mod postgres {
	use super::*;
	use crate::{StorageLimit, budget, configure_scope, init, reporting, storage::atomic};
	use bzip2::{Compression, write::BzEncoder};
	use std::{cell::RefCell, collections::HashMap, time::Duration};

	fn archive(records: &[Value]) -> Result<Vec<u8>> {
		let mut encoder = BzEncoder::new(Vec::new(), Compression::fast());
		for record in records {
			writeln!(encoder, "{record}")?;
		}
		Ok(encoder.finish()?)
	}

	struct Fixture {
		files: HashMap<(NaiveDate, &'static str), Vec<u8>>,
		requests: RefCell<Vec<(&'static str, String)>>,
		unavailable: RefCell<HashSet<(NaiveDate, &'static str)>>,
		empty: Vec<u8>,
	}

	impl Fixture {
		fn new(files: HashMap<(NaiveDate, &'static str), Vec<u8>>) -> Result<Self> {
			Ok(Self {
				files,
				requests: RefCell::default(),
				unavailable: RefCell::default(),
				empty: archive(&[])?,
			})
		}

		fn probe(&self, day: NaiveDate, family: &'static str) -> Option<download::Artifact> {
			let mut artifact = probe(day, family);
			self.requests
				.borrow_mut()
				.push(("HEAD", artifact.url.clone()));
			if self.unavailable.borrow().contains(&(day, family)) {
				return None;
			}
			artifact.bytes = self.files.get(&(day, family)).unwrap_or(&self.empty).len() as u64;
			Some(artifact)
		}

		fn fetch(&self, root: &Path, artifact: &download::Artifact) -> Result<()> {
			let archive = root
				.join("artifacts")
				.join(format!("{}.artifact", artifact.id()));
			if archive.try_exists()? {
				return Ok(());
			}
			self.requests
				.borrow_mut()
				.push(("GET", artifact.url.clone()));
			let body = self
				.files
				.iter()
				.find_map(|(&(day, family), bytes)| {
					(probe(day, family).url == artifact.url).then_some(bytes)
				})
				.unwrap_or(&self.empty);
			let source = root.join("fixture.bz2");
			fs::write(&source, body)?;
			download::adopt(root, artifact, &source)?;
			Ok(())
		}

		fn drain_requests(&self) -> Vec<(&'static str, String)> {
			self.requests.take()
		}
	}

	fn observation(event: &str, timestamp: &str, population: u64) -> Value {
		json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
			"header":{"gameversion":"4.0"},
			"message":{"event":event,"timestamp":timestamp,"StarSystem":"Fixture",
				"SystemAddress":1,"StarPos":[0,0,0],"Population":population},
		})
	}

	async fn population(connection: &mut PgConnection) -> Result<i64> {
		Ok(sqlx::query_scalar("SELECT (data->>'population')::bigint FROM edda_galaxy.entity WHERE kind = 'system' AND key = '1'")
			.fetch_one(connection).await?)
	}

	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL and injected archive fixture proof"]
	#[expect(
		clippy::too_many_lines,
		reason = "one fixture walks the failure, resume, rerun and status sequence"
	)]
	async fn gap_fill_preserves_precedence_and_resumes_after_commit() -> Result<()> {
		let pg =
			edda_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
		let database = pg.create_database().await?;
		let mut connection = database.connect().await?;
		let mut socket_url = reqwest::Url::parse("postgresql:///postgres")?;
		socket_url.set_path(database.name());
		socket_url
			.query_pairs_mut()
			.append_pair(
				"host",
				pg.socket_dir().to_str().context("fixture socket path")?,
			)
			.append_pair("port", &database.options().get_port().to_string())
			.append_pair("user", database.options().get_username());
		let url = Some(socket_url.to_string());
		edda_galaxy::migrate(&mut connection).await?;
		edda_galaxy::migrate(&mut connection).await?;
		let root = tempfile::tempdir()?;
		let root = root.path();
		init(root)?;
		configure_scope(root, Scope::All { all: true })?;
		let baseline = root.join("baseline.part");
		std::fs::write(&baseline, [])?;
		budget::configure(
			root,
			&budget::tests::anchor(1),
			vec![],
			0,
			Some(baseline),
			StorageLimit::default(),
		)?;
		let pinned = json!({"fixture": "existing manual catch-up plan"});
		atomic(&root.join("catch-up-plan.json"), &pinned)?;
		let first = day("2024-05-01");
		let now = instant("2024-05-02T03:00:00Z");
		capture(root, "capture_receipt", "2024-05-01T02:00:00Z")?;
		capture(root, "capture_stop", "2024-05-01T03:00:00Z")?;
		capture(root, "capture_receipt", "2024-05-01T09:00:00Z")?;
		let live = observation("FSDJump", "2024-05-01T07:00:00Z", 70);
		{
			let mut queue = crate::spool::Queue::open(root, 10_000, 0)?;
			queue.push_batch(&[crate::spool::Record::encode(
				&live,
				instant("2024-05-01T07:01:00Z").into(),
			)?])?;
		}
		let guard = ResourceGuard {
			no_skip_replays: false,
			root: root.into(),
			database_volume: None,
			reserve: 0,
			reporting: reporting::Config::new(None, None),
			fence: None,
			hosted: false,
		};
		crate::worker(
			root,
			url.as_deref(),
			true,
			None,
			crate::checkpoint::Policy::default(),
			None,
			&guard,
			crate::Patience::standard(),
		)
		.await?;
		let mut archived_live = live;
		archived_live["header"]["gatewayTimestamp"] = json!("2024-05-01T07:01:00Z");
		let earlier = observation("FSDJump", "2024-05-01T06:00:00Z", 60);
		let later = observation("Location", "2024-05-01T08:00:00Z", 80);
		let location_url = || probe(first, "Journal.Location").url;
		// In the order of the projector's list, which is also that of the probes.
		let by_name_urls = || {
			[
				"Commodity",
				"Outfitting",
				"Shipyard",
				"CAPI.FCMaterials",
				"Journal.FCMaterials",
			]
			.map(|f| probe(first, f).url)
		};
		let [commodity_url, stock_urls @ ..] = by_name_urls();
		let request = |method| move |url| (method, url);
		let probes = || {
			[location_url()]
				.into_iter()
				.chain(by_name_urls())
				.map(request("HEAD"))
		};
		let fixture = Fixture::new(HashMap::from([
			(
				(first, "Journal.FSDJump"),
				archive(&[archived_live, earlier])?,
			),
			((first, "Journal.Location"), archive(&[later])?),
			(
				(first, "Commodity"),
				archive(&[json!({
					"$schemaRef": "https://eddn.edcd.io/schemas/commodity/3",
					"header": {"gameversion": "4.0"},
					"message": {"marketId": 9, "systemName": "Unknown fixture system", "timestamp": "2024-05-01T08:00:00Z"},
				})])?,
			),
			(
				(first, "Outfitting"),
				archive(&[json!({
					"$schemaRef": "https://eddn.edcd.io/schemas/outfitting/2",
					"header": {"gameversion": "4.0"},
					"message": {"marketId": 9, "systemName": "Fixture", "stationName": "Port",
						"timestamp": "2024-05-01T08:00:00Z", "modules": ["Int_Fixture"]},
				})])?,
			),
			// The same day's outfitting file is the first to name this station.
			(
				(first, "CAPI.FCMaterials"),
				archive(&[json!({
					"$schemaRef": "https://eddn.edcd.io/schemas/fcmaterials_capi/1",
					"header": {"gameversion": "CAPI-Live-market"},
					"message": {"event": "FCMaterials", "MarketID": 9, "CarrierID": "AAA-00A",
						"timestamp": "2024-05-01T08:00:00Z",
						"Items": {"sales": {"1": {"id": 1, "name": "a", "price": 1, "stock": 1}}}},
				})])?,
			),
		]))?;
		fixture
			.unavailable
			.borrow_mut()
			.insert((first, "Journal.Location"));
		let run = || {
			fill_at(
				&guard,
				url.as_deref(),
				options(),
				now,
				async |date, family| Ok(fixture.probe(date, family)),
				async |cache, artifact, _, _| fixture.fetch(cache, artifact),
			)
		};
		let report = run().await?;
		assert_eq!(
			report["archive_gap_fill"]["pending_archives"][0]["state"],
			"gap pending archive"
		);
		assert_eq!(population(&mut connection).await?, 70);
		let duplicate_count: i64 = sqlx::query_scalar("SELECT duplicate_messages FROM edda_galaxy.archive_receipt WHERE day=$1 AND family='Journal.FSDJump'")
			.bind(first).fetch_one(&mut connection).await?;
		assert_eq!(duplicate_count, 1);
		let initial_requests = fixture.drain_requests();
		assert!(
			!initial_requests
				.iter()
				.any(|(_, file)| by_name_urls().contains(file))
		);

		// Fail between committing projection and inserting its ledger receipt.
		sqlx::raw_sql(
			"ALTER TABLE edda_galaxy.archive_receipt ADD CHECK (family <> 'Journal.Location')",
		)
		.execute(&mut connection)
		.await?;
		fixture.unavailable.borrow_mut().clear();
		assert!(format!("{:#}", run().await.unwrap_err()).contains("archive_receipt"));
		assert_eq!(population(&mut connection).await?, 80);
		assert_eq!(fs::read_dir(root.join("gap-archives"))?.count(), 1);
		let interrupted_requests = fixture.drain_requests();
		assert_eq!(
			interrupted_requests,
			probes()
				.chain([("GET", location_url())])
				.collect::<Vec<_>>()
		);

		sqlx::raw_sql(
			"ALTER TABLE edda_galaxy.archive_receipt DROP CONSTRAINT archive_receipt_family_check",
		)
		.execute(&mut connection)
		.await?;
		// Without their table, station lists stay pending and the rest completes.
		sqlx::raw_sql(
			"DROP TABLE edda_galaxy.station_stock;
			 DELETE FROM edda_galaxy.migration WHERE version=63",
		)
		.execute(&mut connection)
		.await?;
		let report = run().await?;
		assert_eq!(report["archive_gap_fill"]["completed_artifacts"], 2);
		assert_eq!(
			report["archive_gap_fill"]["pending_archives"],
			json!(
				[
					"Outfitting",
					"Shipyard",
					"CAPI.FCMaterials",
					"Journal.FCMaterials"
				]
				.map(
					|family| json!({"day":first,"family":family,"state":"gap pending migration 0063"})
				)
			)
		);
		assert_eq!(
			report["archive_gap_fill"]["deferred_archives"],
			json!([{"day": first, "family": "Commodity", "deferred_messages": 1}])
		);
		let requests = fixture.drain_requests();
		assert_eq!(
			requests,
			probes()
				.chain([("GET", commodity_url.clone())])
				.collect::<Vec<_>>()
		);
		edda_galaxy::migrate(&mut connection).await?;
		let report = run().await?;
		assert_eq!(report["archive_gap_fill"]["completed_artifacts"], 4);
		assert_eq!(
			fixture.drain_requests(),
			["HEAD", "GET"]
				.into_iter()
				.flat_map(|method| stock_urls.iter().cloned().map(request(method)))
				.collect::<Vec<_>>()
		);
		let stored: Vec<String> =
			sqlx::query_scalar("SELECT symbols[1] FROM edda_galaxy.station_stock ORDER BY kind")
				.fetch_all(&mut connection)
				.await?;
		assert_eq!(stored, ["a", "int_fixture"]);
		let duplicate_count: i64 = sqlx::query_scalar("SELECT duplicate_messages FROM edda_galaxy.archive_receipt WHERE day=$1 AND family='Journal.Location'")
			.bind(first).fetch_one(&mut connection).await?;
		assert_eq!(duplicate_count, 1);
		assert_eq!(population(&mut connection).await?, 80);
		assert_eq!(run().await?["archive_gap_fill"]["completed_artifacts"], 0);
		assert_eq!(fixture.drain_requests(), []);
		assert_eq!(fs::read_dir(root.join("gap-archives"))?.count(), 0);

		let pending_at = Utc::now()
			.date_naive()
			.and_hms_opt(0, 0, 0)
			.unwrap()
			.and_utc();
		capture_at(root, "capture_loss", pending_at)?;
		let status = super::super::status(root, Some(&mut connection))
			.await?
			.unwrap();
		assert_eq!(status["archive_gaps"]["filled_days"], json!([first]));
		assert_eq!(
			status["archive_gaps"]["pending_days"][0]["state"],
			"gap pending archive"
		);
		assert_eq!(
			crate::storage::load::<Value>(&root.join("catch-up-plan.json"))?,
			pinned
		);

		drop(connection);
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"DROP DATABASE {} WITH (FORCE)",
			database.name()
		)))
		.execute(&mut pg.connect().await?)
		.await?;
		Ok(())
	}

	/// The typed tables fill from the same archives, into receipts of their own.
	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn gaps_fill_the_typed_tables() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		let mut typed = crate::typed_tests::Fixture::start(&pg).await?;
		let first = day("2024-05-01");
		for (event, at) in [
			("capture_receipt", "2024-05-01T02:00:00Z"),
			("capture_stop", "2024-05-01T03:00:00Z"),
			("capture_receipt", "2024-05-01T09:00:00Z"),
		] {
			capture(typed.root(), event, at)?;
		}
		let jump = |hour: u32, population| {
			let at = format!("2024-05-01T{hour:02}:00:00Z");
			crate::typed_tests::jump(9, &at, population)
		};
		// The tables already have a newer report than one of the archive.
		typed.push(&jump(7, 70))?;
		typed.drain().await?;
		let fixture = Fixture::new(HashMap::from([
			((first, "Journal.FSDJump"), archive(&[jump(6, 60)])?),
			((first, "Journal.Location"), archive(&[jump(8, 80)])?),
		]))?;
		let mut filled = Vec::new();
		for _ in 0..2 {
			let report = fill_at(
				&typed.guard,
				Some(&typed.url),
				options(),
				instant("2024-05-02T03:00:00Z"),
				async |date, family| Ok(fixture.probe(date, family)),
				async |cache, artifact, _, _| fixture.fetch(cache, artifact),
			)
			.await?;
			let report = &report["archive_gap_fill"];
			for pending in report["pending_archives"].as_array().context("pending")? {
				assert_eq!(
					pending["state"],
					"the typed tables have no place for these messages"
				);
			}
			filled.push(report["completed_artifacts"].as_i64().context("filled")?);
			assert_eq!(typed.population(9).await?, 80);
		}
		let receipts = "SELECT count(*) FROM edda_galaxy.archive_receipt";
		assert_eq!(filled, [typed.count(receipts).await?, 0]);
		assert!(filled[0] >= 2);
		drop(typed);
		pg.stop().await?;
		Ok(())
	}

	/// An archive must not get a receipt while there is no table for its data.
	#[tokio::test(flavor = "multi_thread")]
	#[ignore = "explicit owned PostgreSQL fixture proof"]
	async fn exobiology_gaps_stay_pending_until_the_table_exists() -> Result<()> {
		let pg =
			edda_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
		let database = pg.create_database().await?;
		let mut connection = database.connect().await?;
		let mut url = reqwest::Url::parse("postgresql:///postgres")?;
		url.set_path(database.name());
		url.query_pairs_mut()
			.append_pair(
				"host",
				pg.socket_dir().to_str().context("fixture socket path")?,
			)
			.append_pair("port", &database.options().get_port().to_string())
			.append_pair("user", database.options().get_username());
		edda_galaxy::migrate(&mut connection).await?;
		let root = tempfile::tempdir()?;
		let root = root.path();
		init(root)?;
		configure_scope(root, Scope::All { all: true })?;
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
		let first = day("2024-05-01");
		capture(root, "capture_receipt", "2024-05-01T02:00:00Z")?;
		capture(root, "capture_stop", "2024-05-01T03:00:00Z")?;
		capture(root, "capture_receipt", "2024-05-01T09:00:00Z")?;
		let guard = ResourceGuard {
			no_skip_replays: false,
			root: root.into(),
			database_volume: None,
			reserve: 0,
			reporting: reporting::Config::new(None, None),
			fence: None,
			hosted: false,
		};
		let mut scan = observation("ScanOrganic", "2024-05-01T06:00:00Z", 0);
		scan["$schemaRef"] = json!("https://eddn.edcd.io/schemas/scanorganic/1");
		for (field, value) in [
			("BodyID", json!(1)),
			("ScanType", json!("Log")),
			("Genus", json!("$Genus;")),
			("Species", json!("$Species;")),
		] {
			scan["message"][field] = value;
		}
		let family = organic::ARCHIVE_FAMILY;
		let fixture = Fixture::new(HashMap::from([((first, family), archive(&[scan])?)]))?;
		let run = || {
			fill_at(
				&guard,
				Some(url.as_str()),
				options(),
				instant("2024-05-02T03:00:00Z"),
				async |date, family| Ok(fixture.probe(date, family)),
				async |cache, artifact, _, _| fixture.fetch(cache, artifact),
			)
		};
		let receipts = "SELECT count(*) FROM edda_galaxy.archive_receipt WHERE family=$1";

		sqlx::raw_sql(
			"DROP TABLE edda_galaxy.body_organic;
			 DELETE FROM edda_galaxy.migration WHERE version=67",
		)
		.execute(&mut connection)
		.await?;
		let report = run().await?;
		assert_eq!(
			report["archive_gap_fill"]["pending_archives"],
			json!([{"day":first,"family":family,"state":"gap pending migration 0067"}])
		);
		let count: i64 = sqlx::query_scalar(receipts)
			.bind(family)
			.fetch_one(&mut connection)
			.await?;
		assert_eq!(count, 0);

		edda_galaxy::migrate(&mut connection).await?;
		let report = run().await?;
		assert_eq!(report["archive_gap_fill"]["completed_artifacts"], 1);
		let species: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.body_organic")
			.fetch_one(&mut connection)
			.await?;
		assert_eq!(species, 1);
		Ok(())
	}
}
