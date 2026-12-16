use super::*;
use crate::{StorageLimit, init, reporting, spool::Queue, spool::Record, worker};
use sqlx::PgConnection;
use std::time::SystemTime;

const COMMODITY: &str = "commodity/3";

fn message(schema: &str, message: &Value) -> Value {
	json!({"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}"),"header":{"gameversion":"4.0"},"message":message})
}

fn jump(system: &str, address: u64, second: u64) -> Value {
	message(
		"journal/1",
		&json!({"event":"FSDJump","timestamp":format!("2026-10-31T00:00:{second:02}Z"),"StarSystem":system,"SystemAddress":address,"StarPos":[address,0,0]}),
	)
}

/// A market without coordinates, located only by a stored system.
fn market(system: &str, id: u64, second: u64) -> Value {
	message(
		COMMODITY,
		&json!({"timestamp":format!("2026-10-31T00:01:{second:02}Z"),"systemName":system,"stationName":format!("Port {id}"),"marketId":id,
			"commodities":[{"name":"gold","meanPrice":1,"buyPrice":1,"stock":1,"stockBracket":1,"sellPrice":1,"demand":0,"demandBracket":0}]}),
	)
}

fn push(root: &Path, messages: &[Value]) -> Result<u64> {
	let records = messages
		.iter()
		.map(|value| Record::encode(value, SystemTime::now()))
		.collect::<Result<Vec<_>>>()?;
	Queue::open(root, u64::MAX, 0)?.push_batch(&records)
}

fn spool_root() -> Result<tempfile::TempDir> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	init(root)?;
	storage::atomic(&root.join("scope.json"), &Scope::All { all: true })?;
	Ok(dir)
}

fn unlimited(root: &Path) -> ResourceGuard {
	ResourceGuard {
		no_skip_replays: false,
		root: root.into(),
		database_volume: None,
		reserve: 0,
		reporting: reporting::Config::default(),
		fence: None,
		hosted: false,
	}
}

fn options(arguments: &[&str]) -> Result<Options> {
	#[derive(clap::Parser)]
	struct Command {
		#[command(flatten)]
		options: Options,
	}
	Ok(<Command as clap::Parser>::try_parse_from(
		std::iter::once("replay").chain(arguments.iter().copied()),
	)?
	.options)
}

/// The ledger entry for an outcome this worker did not record itself.
fn outcome(message: &Message, classification: Classification, reason: &str) -> Result<Entry> {
	let value: Value = serde_json::from_slice(&message.payload)?;
	Ok(Entry {
		sequence: message.sequence,
		schema: value["$schemaRef"]
			.as_str()
			.map(|schema| eddn_short_schema(schema).to_owned()),
		event: value["message"]["event"].as_str().map(str::to_owned),
		classification,
		reason: (!reason.is_empty()).then(|| reason.to_owned()),
		bytes: message.payload.len() as u64,
		captured_at: message.captured_at,
		checksum: message.checksum,
	})
}

/// The messages the summary selected, by earlier outcome.
fn selected(report: &Value) -> BTreeMap<String, u64> {
	let mut counts = BTreeMap::new();
	for kind in report["kinds"].as_array().unwrap() {
		*counts
			.entry(kind["recorded_as"].as_str().unwrap().to_owned())
			.or_default() += kind["messages"].as_u64().unwrap();
	}
	counts
}

fn results(report: &Value) -> BTreeMap<String, u64> {
	let results = report["results"].as_array().unwrap().iter();
	results
		.map(|row| {
			(
				row["classification"].as_str().unwrap().to_owned(),
				row["messages"].as_u64().unwrap(),
			)
		})
		.collect()
}

fn counts<const N: usize>(pairs: [(&str, u64); N]) -> BTreeMap<String, u64> {
	pairs.map(|(name, count)| (name.to_owned(), count)).into()
}

struct Fixture {
	_pg: edda_test_support::IsolatedPostgres,
	url: String,
	db: PgConnection,
	dir: tempfile::TempDir,
	guard: ResourceGuard,
}

impl Fixture {
	async fn start() -> Result<Self> {
		let pg =
			edda_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
		let database = pg.create_database().await?;
		let mut url = reqwest::Url::parse("postgresql:///postgres")?;
		url.set_path(database.name());
		url.query_pairs_mut()
			.append_pair(
				"host",
				pg.socket_dir().to_str().context("fixture socket path")?,
			)
			.append_pair("port", &database.options().get_port().to_string())
			.append_pair("user", database.options().get_username());
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		let dir = spool_root()?;
		let source = dir.path().join("source.part");
		std::fs::write(&source, [])?;
		budget::configure(
			dir.path(),
			&budget::tests::anchor(1),
			vec![],
			0,
			Some(source),
			StorageLimit::default(),
		)?;
		let guard = unlimited(dir.path());
		Ok(Self {
			_pg: pg,
			url: url.to_string(),
			db,
			dir,
			guard,
		})
	}

	fn root(&self) -> &Path {
		self.dir.path()
	}

	/// Capture `messages` and let a worker project everything pending.
	async fn project(&self, messages: &[Value]) -> Result<()> {
		push(self.root(), messages)?;
		self.drain().await
	}

	async fn drain(&self) -> Result<()> {
		Box::pin(worker(
			self.root(),
			Some(&self.url),
			true,
			None,
			checkpoint::Policy::default(),
			None,
			&self.guard,
			Patience::standard(),
		))
		.await
	}

	async fn replay(&self, arguments: &[&str]) -> Result<Value> {
		let (report, interrupted) = Box::pin(run(
			self.root(),
			Some(&self.url),
			&options(arguments)?,
			&self.guard,
			std::future::pending(),
		))
		.await?;
		assert!(!interrupted);
		Ok(report)
	}

	/// Record a supported message as an older build without its projector did.
	fn hold(&self, sequence: u64, classification: Classification, reason: &str) -> Result<()> {
		let message = Reader::open(self.root())?
			.message(sequence)?
			.context("held message")?;
		Ledger::open(self.root())?.commit(&[outcome(&message, classification, reason)?])
	}

	async fn scalar(&mut self, sql: &str) -> Result<i64> {
		Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
			.fetch_one(&mut self.db)
			.await?)
	}
}

#[test]
fn filters_accept_every_spelling_and_only_held_outcomes() -> Result<()> {
	let filter = Filter::new(&options(&[
		"--schema",
		"https://eddn.edcd.io/schemas/journal/1#",
		"--schema",
		"navroute/1",
		"--event",
		"Scan",
		"--classification",
		"unsupported_event",
	])?);
	assert!(filter.accepts(Some("journal/1"), Some("Scan")));
	assert!(!filter.accepts(Some("navroute/1"), None));
	assert!(!filter.accepts(None, Some("Scan")));
	let mut held = Held {
		sequence: 1,
		schema: Some("journal/1".into()),
		event: Some("Scan".into()),
		classification: "unsupported_event".into(),
		reason: None,
	};
	assert!(filter.accepts_held(&held));
	held.classification = "rejected".into();
	assert!(!filter.accepts_held(&held));
	for refused in [
		&["--classification", "applied"][..],
		&["--limit", "0"],
		&["--classification", "rejected", "--include-projected"],
		&["--errors", "--apply"],
		&["--errors", "--classification", "rejected"],
	] {
		assert!(options(refused).is_err(), "{refused:?}");
	}
	Ok(())
}

#[tokio::test]
async fn dry_runs_are_bounded_and_resumable_without_a_database() -> Result<()> {
	let dir = spool_root()?;
	let root = dir.path();
	let guard = &unlimited(root);
	let messages: Vec<_> = (1..=9)
		.map(|n| {
			if n % 3 == 0 {
				jump("A", 1, n)
			} else {
				market("B", n, n)
			}
		})
		.collect();
	push(root, &messages)?;
	// 1–4 are held, 5 and 6 projected, 7 and 8 untracked, 9 not acknowledged.
	storage::atomic(&root.join("ack.json"), &8u64)?;
	let queue = Reader::open(root)?;
	let mut ledger = Ledger::open(root)?;
	for sequence in 1..=6 {
		let message = queue.message(sequence)?.unwrap();
		let classification = if sequence <= 4 {
			Classification::Deferred
		} else {
			Classification::Applied
		};
		ledger.commit(&[outcome(&message, classification, "")?])?;
	}
	rusqlite::Connection::open(root.join("queue.sqlite"))?
		.execute("DELETE FROM messages WHERE sequence = 1", [])?;
	let totals = ledger.totals()?;
	let dry = async |arguments: &[&str]| -> Result<Value> {
		Ok(run(
			root,
			None,
			&options(arguments)?,
			guard,
			std::future::pending(),
		)
		.await?
		.0)
	};
	let all = dry(&[]).await?;
	assert_eq!(
		selected(&all),
		counts([("deferred_unlocated_or_ambiguous", 3)])
	);
	assert_eq!(all["next_sequence"], Value::Null);
	assert_eq!(
		(&all["oldest_sequence"], &all["through"]),
		(&json!(2), &json!(8))
	);
	let first = dry(&["--schema", COMMODITY, "--limit", "1"]).await?;
	assert_eq!(
		(&first["selected"], &first["next_sequence"]),
		(&json!(1), &json!(4))
	);
	let rest = dry(&["--schema", COMMODITY, "--limit", "1", "--from", "4"]).await?;
	assert_eq!(
		(&rest["selected"], &rest["next_sequence"]),
		(&json!(1), &Value::Null)
	);

	let retained = dry(&["--schema", COMMODITY, "--include-projected"]).await?;
	assert_eq!(
		selected(&retained),
		counts([
			("deferred_unlocated_or_ambiguous", 2),
			("projected", 1),
			("untracked", 2)
		])
	);
	let part = dry(&["--event", "FSDJump", "--include-projected", "--limit", "1"]).await?;
	assert_eq!(
		(&part["selected"], &part["next_sequence"]),
		(&json!(1), &json!(6))
	);
	// Counting changes nothing, and an interruption reports where it stopped.
	assert_eq!(ledger.totals()?, totals);
	let (report, interrupted) = run(
		root,
		None,
		&options(&[])?,
		guard,
		std::future::ready(Ok(())),
	)
	.await?;
	assert!(interrupted);
	assert_eq!(
		(&report["selected"], &report["next_sequence"]),
		(&json!(0), &json!(2))
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn held_messages_are_projected_once_when_they_become_possible() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	fixture
		.project(&[
			market("Alpha", 11, 1),
			jump("Beta", 2, 2),
			message("fixture/1", &json!({})),
			market("Gamma", 13, 4),
			market("Beta", 12, 5),
		])
		.await?;
	assert_eq!(Ledger::open(&root)?.totals()?.held, 3);
	fixture
		.project(&[
			jump("Alpha", 1, 6),
			jump("Gamma", 3, 7),
			jump("Delta", 4, 8),
		])
		.await?;
	// An older build did not project this event, and history left this market
	// with an unknown outcome although it was projected.
	fixture.hold(8, Classification::UnsupportedEvent, "")?;
	fixture.hold(5, Classification::Deferred, "outcome_unknown")?;
	let before = Ledger::open(&root)?.totals()?;
	assert_eq!(before.held, 5);
	let evidence = "SELECT count(*) FROM edda_galaxy.evidence";
	let refs = "SELECT sum(refs)::bigint FROM edda_galaxy.evidence";
	let projected = fixture.scalar(evidence).await?;

	let deferred = [
		"--classification",
		"deferred_unlocated_or_ambiguous",
		"--apply",
	];
	let first = fixture
		.replay(&[&deferred[..], &["--limit", "1"]].concat())
		.await?;
	assert_eq!(results(&first), counts([("applied", 1)]));
	assert_eq!(
		(&first["next_sequence"], &first["still_held"]),
		(&json!(4), &json!(0))
	);
	let rest = fixture
		.replay(&[&deferred[..], &["--from", "4"]].concat())
		.await?;
	// Only the two other deferred ones: one new, one settled by deduplication.
	assert_eq!(results(&rest), counts([("applied", 1), ("duplicate", 1)]));
	assert_eq!(rest["next_sequence"], Value::Null);
	assert_eq!(fixture.scalar(evidence).await?, projected + 2);
	let settled = fixture.scalar(refs).await?;

	// Without a filter the unsupported message is seen and stays held.
	let all = fixture.replay(&["--apply"]).await?;
	assert_eq!(
		results(&all),
		counts([("duplicate", 1), ("unsupported_schema", 1)])
	);
	assert_eq!(
		(&all["still_held"], &all["held_in_spool"]),
		(&json!(1), &json!(1))
	);
	assert_eq!(fixture.scalar(refs).await?, settled);
	let again = fixture.replay(&["--apply"]).await?;
	assert_eq!(results(&again), counts([("unsupported_schema", 1)]));

	// Every message is still counted once, and the ACK never moved.
	let after = Ledger::open(&root)?.totals()?;
	assert_eq!(after.held, 1);
	assert_eq!(after.counts.values().sum::<u64>(), 8);
	assert_eq!(after.counts["applied"], 7);
	assert_eq!(after.counts["unsupported_schema"], 1);
	assert_eq!(storage::ack(&root)?, 8);
	Ok(())
}

/// Routes and docking messages that an older build held as unsupported.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn held_routes_and_docking_fill_gaps_and_never_replace_newer_data() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let route = |hops: Value| {
		message(
			"navroute/1",
			&json!({"event":"NavRoute","timestamp":"2026-10-30T00:00:00Z","Route":hops}),
		)
	};
	let hop = |system: &str, address: u64, x: f64| json!({"StarSystem":system,"SystemAddress":address,"StarPos":[x,0,0],"StarClass":"K"});
	let docking = |market: u64, day: u64, name: &str| {
		message(
			"dockinggranted/1",
			&json!({"event":"DockingGranted","timestamp":format!("2026-10-{day}T12:00:00Z"),"MarketID":market,"StationName":name,"LandingPad":1}),
		)
	};
	fixture
		.project(&[
			route(json!([hop("Beta", 2, 2.0), hop("New", 9, 9.0)])),
			route(json!([hop("Beta", 2, 5.0)])),
			route(json!([hop("Beta", 2, 2.0), hop("Far", 8, 1e7)])),
			docking(12, 30, "Old name"),
			docking(99, 30, "Unknown"),
			docking(13, 31, "New name"),
		])
		.await?;
	for sequence in 1..=6 {
		fixture.hold(sequence, Classification::UnsupportedSchema, "")?;
	}
	sqlx::query("TRUNCATE edda_galaxy.entity,edda_galaxy.evidence")
		.execute(&mut fixture.db)
		.await?;
	fixture
		.project(&[
			jump("Beta", 2, 2),
			market("Beta", 12, 3),
			market("Beta", 13, 3),
		])
		.await?;
	let station = "SELECT md5(concat(ctid,xmin,data))::text FROM edda_galaxy.entity WHERE kind='station' AND key='12'";
	let before: String = sqlx::query_scalar(station)
		.fetch_one(&mut fixture.db)
		.await?;

	let arguments = [
		"--schema",
		"navroute/1",
		"--schema",
		"dockinggranted/1",
		"--apply",
	];
	let first = fixture.replay(&arguments).await?;
	assert_eq!(
		results(&first),
		counts([
			("applied", 2),
			("identity_conflict", 1),
			("rejected", 1),
			("ignored", 1),
			("deferred_unlocated_or_ambiguous", 1),
		])
	);
	let rows = "SELECT jsonb_object_agg(concat(kind,key),jsonb_build_array(ctid::text,xmin::text,data)) FROM edda_galaxy.entity";
	let state: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	assert_eq!(state.as_object().unwrap().len(), 4, "{state}");
	assert_eq!(state["system2"][2]["coords"], json!([2, 0, 0]));
	assert_eq!(state["system2"][2]["mainStarClass"], "K");
	assert_eq!(state["system9"][2]["name"], "New");
	let after: String = sqlx::query_scalar(station)
		.fetch_one(&mut fixture.db)
		.await?;
	assert_eq!(after, before, "older docking writes nothing");
	assert_eq!(state["station13"][2]["name"], "New name");
	let reasons = held(&root)?;
	assert_eq!(reasons.keys().copied().collect::<Vec<_>>(), [3, 5]);
	assert_eq!(reasons[&3].1.as_deref(), Some("implausible coordinates"));

	// A second run finds only the messages that are still held, and projecting
	// every message again changes no row.
	let second = fixture.replay(&arguments).await?;
	assert_eq!(
		results(&second),
		counts([("rejected", 1), ("deferred_unlocated_or_ambiguous", 1)])
	);
	assert_eq!(second["still_held"], 2);
	fixture
		.replay(&[&arguments[..], &["--include-projected"]].concat())
		.await?;
	assert_eq!(
		held(&root)?.into_keys().collect::<Vec<_>>(),
		[3, 5],
		"an unknown station stays deferred"
	);
	let again: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	assert_eq!(again, state);
	Ok(())
}

/// Outfitting and shipyard messages that an older build held as unsupported,
/// beside newer ones that a worker already projected.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn held_station_stock_is_projected_and_never_replaces_newer_lists() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let stock = |schema: &str, system: &str, market: u64, day: u64, list: Value| {
		message(
			schema,
			&json!({"timestamp":format!("2026-10-{day}T12:00:00Z"),"systemName":system,
				"stationName":format!("Port {market}"),"marketId":market,"modules":list,"ships":list}),
		)
	};
	let priced = json!([{"id":1,"Name":"Int_New","BuyPrice":5,"BuyMercCoinsPrice":0}]);
	fixture
		.project(&[
			jump("Beta", 2, 2),
			stock("outfitting/2", "Beta", 12, 28, json!(["Int_Old"])),
			stock("shipyard/2", "Beta", 12, 28, json!(["Adder"])),
			stock("outfitting/3", "Beta", 13, 28, priced.clone()),
			stock("outfitting/2", "Nowhere", 14, 28, json!(["Int_Old"])),
			stock("outfitting/2", "Beta", 15, 28, json!(5)),
		])
		.await?;
	for sequence in 2..=6 {
		fixture.hold(sequence, Classification::UnsupportedSchema, "")?;
	}
	sqlx::query("TRUNCATE edda_galaxy.station_stock")
		.execute(&mut fixture.db)
		.await?;
	fixture
		.project(&[stock("outfitting/3", "Beta", 12, 30, priced)])
		.await?;

	let arguments = [
		"--schema",
		"outfitting/2",
		"--schema",
		"outfitting/3",
		"--schema",
		"shipyard/2",
		"--apply",
	];
	let first = fixture.replay(&arguments).await?;
	assert_eq!(
		results(&first),
		counts([
			("applied", 2),
			("ignored", 1),
			("deferred_unlocated_or_ambiguous", 1),
			("rejected", 1),
		])
	);
	let rows = "SELECT jsonb_agg(jsonb_build_array(market_id,kind,to_char(observed_at AT TIME ZONE 'UTC','DD'),symbols,ctid::text,xmin::text) ORDER BY market_id,kind) FROM edda_galaxy.station_stock";
	let state: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	let lists: Vec<_> = state
		.as_array()
		.unwrap()
		.iter()
		.map(|row| json!(row.as_array().unwrap()[..4]))
		.collect();
	assert_eq!(
		lists,
		[
			json!(["12", "module", "30", ["int_new"]]),
			json!(["12", "ship", "28", ["adder"]]),
			json!(["13", "module", "28", ["int_new"]]),
		]
	);
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [5, 6]);

	// Repeating every message changes no row.
	fixture
		.replay(&[&arguments[..], &["--include-projected"]].concat())
		.await?;
	let again: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	assert_eq!(again, state);
	Ok(())
}

/// Carrier materials that an older build held as unsupported, beside a newer list.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn held_carrier_materials_are_projected_for_known_carriers() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let journal = |market: u64, day: u64, price: i64| {
		message(
			"fcmaterials_journal/1",
			&json!({"event":"FCMaterials","timestamp":format!("2026-10-{day}T12:00:00Z"),
				"MarketID":market,"CarrierID":"AAA-00A","CarrierName":"Display",
				"Items":[{"id":1,"Name":"$A_name;","Price":price,"Stock":1,"Demand":0}]}),
		)
	};
	let capi = |market: u64, day: u64, price: i64| {
		message(
			"fcmaterials_capi/1",
			&json!({"event":"FCMaterials","timestamp":format!("2026-10-{day}T12:00:00Z"),
				"MarketID":market,"CarrierID":"AAA-00A","Items":{"sales":[],
				"purchases":[{"name":"b","price":price,"outstanding":2,"total":3}]}}),
		)
	};
	fixture
		.project(&[
			jump("Beta", 2, 2),
			market("Beta", 12, 3),
			market("Beta", 13, 3),
			journal(12, 28, 5),
			capi(12, 27, 6),
			capi(13, 28, 7),
			journal(99, 28, 8),
			journal(12, 28, -1),
		])
		.await?;
	for sequence in 4..=8 {
		fixture.hold(sequence, Classification::UnsupportedSchema, "")?;
	}
	sqlx::query("TRUNCATE edda_galaxy.station_stock")
		.execute(&mut fixture.db)
		.await?;
	fixture.project(&[capi(13, 30, 9)]).await?;

	let arguments = [
		"--schema",
		"fcmaterials_journal/1",
		"--schema",
		"fcmaterials_capi/1",
		"--apply",
	];
	let first = fixture.replay(&arguments).await?;
	assert_eq!(
		results(&first),
		counts([
			("applied", 1),
			("ignored", 2),
			("deferred_unlocated_or_ambiguous", 1),
			("rejected", 1),
		])
	);
	let rows = "SELECT jsonb_agg(jsonb_build_array(market_id,kind,to_char(observed_at AT TIME ZONE 'UTC','DD'),items,ctid::text,xmin::text) ORDER BY market_id,kind) FROM edda_galaxy.station_stock";
	let state: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	let lists: Vec<_> = state
		.as_array()
		.unwrap()
		.iter()
		.map(|row| json!(row.as_array().unwrap()[..4]))
		.collect();
	assert_eq!(
		lists,
		[
			json!(["12", "material_purchase", "28", {}]),
			json!(["12", "material_sale", "28", {"a":{"price":5,"quantity":1}}]),
			json!(["13", "material_purchase", "30", {"b":{"price":9,"quantity":2}}]),
			json!(["13", "material_sale", "30", {}]),
		]
	);
	let reasons = held(&root)?;
	assert_eq!(reasons.keys().copied().collect::<Vec<_>>(), [7, 8]);
	assert_eq!(reasons[&8].1.as_deref(), Some("implausible material offer"));

	// Repeating every message changes no row.
	fixture
		.replay(&[&arguments[..], &["--include-projected"]].concat())
		.await?;
	let again: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	assert_eq!(again, state);

	// Once something stores the carrier, its held message applies.
	fixture.project(&[market("Beta", 99, 3)]).await?;
	let found = fixture.replay(&arguments).await?;
	assert_eq!(results(&found), counts([("applied", 1), ("rejected", 1)]));
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [8]);
	Ok(())
}

/// Exobiology scans that an older build held as unsupported, in box scope.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn held_exobiology_scans_add_species_inside_the_box() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	storage::atomic(
		&root.join("scope.json"),
		&Scope::Box {
			center_ly: [0.; 3],
			half_extent_ly: 10.,
		},
	)?;
	let scan = |address: u64, x: f64, kind: &str, species: &str, day: u64| {
		message(
			"scanorganic/1",
			&json!({"event":"ScanOrganic","timestamp":format!("2026-10-{day}T00:00:00Z"),
				"StarSystem":format!("System {address}"),"SystemAddress":address,"StarPos":[x,0,0],
				"BodyID":4,"ScanType":kind,"Genus":"$Genus;","Species":species}),
		)
	};
	let scans = [
		scan(1, 1.0, "Sample", "$A;", 12),
		scan(1, 1.0, "Log", "$A;", 11),
		scan(1, 1.0, "Log", "$B;", 11),
		scan(2, 50.0, "Log", "$A;", 11),
		scan(3, 1e7, "Log", "$A;", 11),
	];
	let rows = "SELECT coalesce(jsonb_agg(jsonb_build_array(system_address,body_id,species,
			extract(day FROM first_observed_at AT TIME ZONE 'UTC'),
			extract(day FROM last_observed_at AT TIME ZONE 'UTC'),ctid,xmin::text)
			ORDER BY species),'[]') FROM edda_galaxy.body_organic";
	let facts = |rows: &Value| -> Vec<Value> {
		let rows = rows.as_array().unwrap().iter();
		rows.map(|row| json!(row.as_array().unwrap()[..5]))
			.collect()
	};
	let expected = [
		json!(["1", 4, "$A;", 11, 12]),
		json!(["1", 4, "$B;", 11, 11]),
	];

	// A worker that supports the schema projects them as they arrive.
	fixture.project(&scans).await?;
	let live: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	assert_eq!(facts(&live), expected);

	sqlx::query("TRUNCATE edda_galaxy.body_organic,edda_galaxy.entity,edda_galaxy.evidence")
		.execute(&mut fixture.db)
		.await?;
	for sequence in 1..=5 {
		fixture.hold(sequence, Classification::UnsupportedSchema, "")?;
	}
	let arguments = ["--schema", "scanorganic/1", "--apply"];
	// Without the table a replay does not start, and the messages stay held.
	sqlx::raw_sql(
		"DROP TABLE edda_galaxy.body_organic; DELETE FROM edda_galaxy.migration WHERE version=67",
	)
	.execute(&mut fixture.db)
	.await?;
	let error = format!("{:#}", fixture.replay(&arguments).await.unwrap_err());
	assert!(error.contains("migration 0067"), "{error}");
	assert_eq!(held(&root)?.len(), 5);
	edda_galaxy::migrate(&mut fixture.db).await?;
	let first = fixture.replay(&arguments).await?;
	assert_eq!(
		results(&first),
		counts([("applied", 3), ("ignored_outside_scope", 2)])
	);
	assert!(held(&root)?.is_empty());
	let state: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	assert_eq!(facts(&state), expected);
	assert_eq!(
		fixture
			.scalar("SELECT count(*) FROM edda_galaxy.entity")
			.await?,
		1
	);

	let again = fixture
		.replay(&[&arguments[..], &["--include-projected"]].concat())
		.await?;
	assert_eq!(results(&again).get("applied"), None, "{again}");
	let repeated: Value = sqlx::query_scalar(rows).fetch_one(&mut fixture.db).await?;
	assert_eq!(repeated, state);
	Ok(())
}

/// Without migration 0063 no message may count as handled.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn station_stock_without_its_table_stays_held_and_stops_replays_and_imports() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let schemas = ["outfitting/2", "outfitting/3", "shipyard/2"];
	let lists = schemas.map(|schema| {
		message(
			schema,
			&json!({"timestamp":"2026-10-30T12:00:00Z","systemName":"Beta","stationName":"Port",
				"marketId":12,"modules":[{"Name":"Int_A"}],"ships":["Adder"]}),
		)
	});
	sqlx::raw_sql(
		"DROP TABLE edda_galaxy.station_stock;
		 DELETE FROM edda_galaxy.migration WHERE version=63",
	)
	.execute(&mut fixture.db)
	.await?;
	fixture.project(&[jump("Beta", 2, 2)]).await?;
	fixture.project(&lists).await?;
	// A known carrier does not make up for the missing table.
	fixture.project(&[market("Beta", 13, 3)]).await?;
	let materials = [
		("fcmaterials_journal/1", json!([])),
		("fcmaterials_capi/1", json!({"sales":[],"purchases":[]})),
	];
	let carriers = materials.clone().map(|(schema, items)| {
		message(
			schema,
			&json!({"event":"FCMaterials","timestamp":"2026-10-30T12:00:00Z","MarketID":13,
				"CarrierID":"AAA-00A","Items":items}),
		)
	});
	fixture.project(&carriers).await?;
	let expected = (2..=4)
		.chain(6..=7)
		.map(|sequence| (sequence, ("unsupported_schema".to_owned(), None)))
		.collect::<BTreeMap<_, _>>();
	assert_eq!(held(&root)?, expected);
	assert_eq!(
		fixture
			.scalar("SELECT count(*) FROM edda_galaxy.entity WHERE kind='station' AND key='12'")
			.await?,
		0
	);

	for schema in schemas.into_iter().chain(materials.iter().map(|row| row.0)) {
		for extra in [&[][..], &["--include-projected"]] {
			let arguments = [&["--schema", schema, "--apply"][..], extra].concat();
			let error = format!("{:#}", fixture.replay(&arguments).await.unwrap_err());
			assert!(error.contains("migration 0063"), "{error}");
		}
	}
	// A replay of everything leaves them held too.
	let all = fixture.replay(&["--apply"]).await?;
	assert_eq!(results(&all), counts([("unsupported_schema", 5)]));
	assert_eq!(held(&root)?, expected);

	let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
	serde_json::to_writer(&mut encoder, &lists[0])?;
	std::io::Write::write_all(&mut encoder, b"\n")?;
	let compressed = encoder.finish()?;
	let source = root.join("outfitting.jsonl.bz2");
	std::fs::write(&source, &compressed)?;
	let start = "2026-10-30T00:00:00Z".parse()?;
	let archive = crate::Artifact {
		url: "https://example.invalid/Outfitting-2026-10-30.jsonl.bz2".into(),
		bytes: compressed.len() as u64,
		sha256: Some(storage::hash(&source)?),
		etag: "\"fixture\"".into(),
		encoding: "bzip2".into(),
		kind: "archive".into(),
		coverage_start: start,
		coverage_end: start + chrono::Duration::days(1),
	};
	crate::download::adopt(&root, &archive, &source)?;
	let import = || crate::import(&root, Some(&fixture.url), &archive, 1 << 20, &fixture.guard);
	let error = format!("{:#}", import().await.unwrap_err());
	assert!(error.contains("migration 0063"), "{error}");

	edda_galaxy::migrate(&mut fixture.db).await?;
	let replayed = fixture
		.replay(&[
			"--schema",
			"outfitting/3",
			"--schema",
			"shipyard/2",
			"--schema",
			"fcmaterials_journal/1",
			"--schema",
			"fcmaterials_capi/1",
			"--apply",
		])
		.await?;
	// The two empty lists are the same, so the second one changes nothing.
	assert_eq!(results(&replayed), counts([("applied", 3), ("ignored", 1)]));
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [2]);
	// The stopped import was not recorded as complete, so it runs now.
	sqlx::query("DELETE FROM edda_galaxy.station_stock")
		.execute(&mut fixture.db)
		.await?;
	crate::import(&root, Some(&fixture.url), &archive, 1 << 20, &fixture.guard).await?;
	assert_eq!(
		fixture
			.scalar("SELECT count(*) FROM edda_galaxy.station_stock")
			.await?,
		1
	);
	Ok(())
}

/// Earlier builds kept one of several signal lists with the same time. Repeating
/// the messages, from the spool or from a finalized archive, completes it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn repeated_signal_lists_are_completed_from_the_spool_or_an_archive() -> Result<()> {
	const SIGNALS: &str = "SELECT jsonb_array_length(data->'signals')::bigint \
		FROM edda_galaxy.entity WHERE kind = 'system' AND key = '1'";
	let list = |signal: &str| {
		message(
			"fsssignaldiscovered/1",
			&json!({"event":"FSSSignalDiscovered","timestamp":"2026-10-31T00:00:00Z","StarSystem":"Alpha","SystemAddress":1,"StarPos":[1,0,0],
				"signals":[{"timestamp":"2026-10-31T00:00:00Z","SignalName":signal}]}),
		)
	};
	let lists = ["CARRIER A", "CARRIER B", "CARRIER C"].map(list);
	let mut fixture = Fixture::start().await?;
	fixture.project(&lists).await?;
	assert_eq!(fixture.scalar(SIGNALS).await?, 3);
	let lose = "UPDATE edda_galaxy.entity \
		SET data = jsonb_set(data, '{signals}', jsonb_build_array(data->'signals'->0)) \
		WHERE kind = 'system'";
	let repeat = &[
		"--schema",
		"fsssignaldiscovered/1",
		"--include-projected",
		"--apply",
	];

	sqlx::query(lose).execute(&mut fixture.db).await?;
	let repaired = fixture.replay(repeat).await?;
	assert_eq!(
		results(&repaired),
		counts([("applied", 2), ("duplicate", 1)])
	);
	assert_eq!(fixture.scalar(SIGNALS).await?, 3);
	let again = fixture.replay(repeat).await?;
	assert_eq!(results(&again), counts([("duplicate", 3)]));

	sqlx::query(lose).execute(&mut fixture.db).await?;
	let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
	for list in &lists {
		serde_json::to_writer(&mut encoder, list)?;
		std::io::Write::write_all(&mut encoder, b"\n")?;
	}
	let source = fixture.root().join("signals.jsonl.bz2");
	std::fs::write(&source, encoder.finish()?)?;
	let start: DateTime<Utc> = "2026-10-31T00:00:00Z".parse()?;
	let archive = crate::download::Artifact {
		url: "https://example.invalid/Journal.FSSSignalDiscovered-2026-10-31.jsonl.bz2".into(),
		bytes: std::fs::metadata(&source)?.len(),
		sha256: Some(storage::hash(&source)?),
		etag: "\"signals-fixture\"".into(),
		encoding: "bzip2".into(),
		kind: "archive".into(),
		coverage_start: start,
		coverage_end: start + chrono::Duration::days(1),
	};
	crate::download::adopt(fixture.root(), &archive, &source)?;
	let (interrupted, outcome) = Box::pin(crate::import_with_shutdown(
		fixture.root(),
		Some(&fixture.url),
		&archive,
		16_777_216,
		&fixture.guard,
		crate::ImportMode::Local {
			month_mode: crate::MonthMode::Normal,
		},
		std::future::pending(),
	))
	.await?;
	assert!(!interrupted);
	assert_eq!(outcome.duplicates, 1);
	assert_eq!(fixture.scalar(SIGNALS).await?, 3);
	Ok(())
}

/// The reason each held message has now, by sequence.
fn held(root: &Path) -> Result<BTreeMap<u64, (String, Option<String>)>> {
	Ok(Ledger::open(root)?
		.held(1, i64::MAX as u64, 1_000)?
		.into_iter()
		.map(|held| (held.sequence, (held.classification, held.reason)))
		.collect())
}

/// Commodity messages whose outcome is unknown, in every state the database can
/// find them in.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn unknown_commodity_outcomes_settle_without_changing_newer_prices() -> Result<()> {
	const STATIONS: &str = "SELECT string_agg(to_jsonb(e)::text, ',' ORDER BY key) \
		FROM edda_galaxy.entity e WHERE kind = 'station' AND key IN ('11', '13')";
	const EVIDENCE: &str = "SELECT count(*) FROM edda_galaxy.evidence";
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	// Captured long ago, so that retention may delete them once handled.
	let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
	let records = [
		jump("Alpha", 1, 1),
		market("Alpha", 11, 10),
		market("Beta", 12, 1),
		market("Gamma", 13, 1),
		market("Nowhere", 14, 1),
		jump("Beta", 2, 2),
		jump("Gamma", 3, 3),
		market("Gamma", 13, 30),
	]
	.iter()
	.map(|value| Record::encode(value, old))
	.collect::<Result<Vec<_>>>()?;
	Queue::open(&root, u64::MAX, 0)?.push_batch(&records)?;
	fixture.drain().await?;
	for sequence in [2, 3, 4, 5] {
		fixture.hold(sequence, Classification::Deferred, "outcome_unknown")?;
	}
	let before = Ledger::open(&root)?.totals()?;
	let stored = async |db: &mut PgConnection| -> Result<String> {
		Ok(sqlx::query_scalar(STATIONS).fetch_one(db).await?)
	};
	let stations = stored(&mut fixture.db).await?;
	let evidence = fixture.scalar(EVIDENCE).await?;

	let report = fixture
		.replay(&[
			"--classification",
			"deferred_unlocated_or_ambiguous",
			"--apply",
		])
		.await?;
	assert_eq!(
		results(&report),
		counts([
			("applied", 1),
			("deferred_unlocated_or_ambiguous", 1),
			("duplicate", 1),
			("ignored", 1),
		])
	);
	// Neither the repeated nor the older message changed a stored station.
	assert_eq!(stored(&mut fixture.db).await?, stations);
	let new = "SELECT count(*) FROM edda_galaxy.entity WHERE kind = 'station' AND key = '12'";
	assert_eq!(fixture.scalar(new).await?, 1);
	assert!(fixture.scalar(EVIDENCE).await? <= evidence + 2);
	assert_eq!(
		held(&root)?,
		BTreeMap::from([(5, ("deferred_unlocated_or_ambiguous".into(), None))])
	);

	// Released messages are ordinary handled ones for retention.
	let ledger = Ledger::open(&root)?;
	let after = ledger.totals()?;
	assert_eq!((before.held, after.held), (4, 1));
	let payload = Reader::open(&root)?.message(5)?.unwrap().payload.len() as u64;
	assert_eq!(after.held_bytes, payload);
	let pass = retention::Retention::new(
		&root,
		retention::Policy {
			age_seconds: retention::DEFAULT_AGE_SECONDS,
			quota_bytes: 1_000_000_000,
		},
	)
	.pass(&|| false)?;
	assert_eq!(pass.deleted, 7);
	assert!(Reader::open(&root)?.contains(5)?);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_refused_message_stays_held_with_its_new_error_and_the_run_continues() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let mut far = jump("Far", 9, 1);
	far["message"]["StarPos"] = json!([1e7, 0, 0]);
	fixture
		.project(&[
			jump("a\0b", 1, 1),
			jump("Beta", 2, 2),
			far,
			jump("Delta", 4, 4),
		])
		.await?;
	for sequence in [1, 3] {
		fixture.hold(sequence, Classification::UnsupportedEvent, "")?;
	}
	for sequence in [2, 4] {
		fixture.hold(sequence, Classification::Rejected, "an earlier error")?;
	}
	sqlx::raw_sql("TRUNCATE edda_galaxy.entity, edda_galaxy.evidence CASCADE")
		.execute(&mut fixture.db)
		.await?;
	let report = fixture.replay(&["--apply"]).await?;
	assert_eq!(results(&report), counts([("applied", 2), ("rejected", 2)]));
	assert_eq!(
		(&report["undecided_refusals"], &report["still_held"]),
		(&json!(0), &json!(2))
	);
	let held = held(&root)?;
	assert_eq!(held.keys().copied().collect::<Vec<_>>(), [1, 3]);
	assert_eq!(held[&1].0, "rejected");
	assert!(held[&1].1.as_ref().unwrap().contains("(SQLSTATE 22P05)"));
	assert_eq!(
		held[&3],
		("rejected".into(), Some("implausible coordinates".into()))
	);
	Ok(())
}

/// The worker ignores such a message, and a replay settles one that an older
/// build rejected. A similar message that is not the known placeholder stays.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_location_sent_before_its_station_loaded_is_dropped() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let location = |market: f64| {
		message(
			"journal/1",
			&json!({"event":"Location","timestamp":"2026-10-31T00:00:00Z","Docked":true,"StarSystem":"Beta","SystemAddress":2,
				"StarPos":[2,0,0],"Body":"Port","BodyID":46,"BodyType":"Station","MarketID":market}),
		)
	};
	let unloaded = location(18_446_744_073_709_551_616.0);
	fixture
		.project(&[unloaded.clone(), unloaded, location(1.5)])
		.await?;
	let rejected = |held: &BTreeMap<u64, (String, Option<String>)>| {
		assert!(held.values().all(|(outcome, _)| outcome == "rejected"));
		held.keys().copied().collect::<Vec<_>>()
	};
	assert_eq!(rejected(&held(&root)?), [3]);
	fixture.hold(1, Classification::Rejected, "an earlier error")?;
	assert_eq!(rejected(&held(&root)?), [1, 3]);

	let report = fixture.replay(&["--apply"]).await?;
	assert_eq!(results(&report), counts([("ignored", 1), ("rejected", 1)]));
	let reasons = report["results"].as_array().unwrap().iter();
	assert!(
		reasons
			.clone()
			.any(|row| row["reason"] == "station_not_loaded")
	);
	assert_eq!(rejected(&held(&root)?), [3]);
	let stored = "SELECT (SELECT count(*) FROM edda_galaxy.entity)+(SELECT count(*) FROM edda_galaxy.evidence)";
	assert_eq!(fixture.scalar(stored).await?, 0);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn an_interrupted_replay_records_its_progress_and_continues() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	fixture
		.project(&[1, 2, 3, 4].map(|n| jump(&format!("S{n}"), n, n)))
		.await?;
	for sequence in 1..=4 {
		fixture.hold(sequence, Classification::UnsupportedEvent, "")?;
	}
	sqlx::raw_sql("TRUNCATE edda_galaxy.entity, edda_galaxy.evidence CASCADE")
		.execute(&mut fixture.db)
		.await?;
	// The interruption is polled before each message, and arrives at the third.
	let mut polls = 0;
	let (report, interrupted) = Box::pin(run(
		&root,
		Some(&fixture.url),
		&options(&["--apply"])?,
		&fixture.guard,
		std::future::poll_fn(move |_| {
			polls += 1;
			if polls == 3 {
				std::task::Poll::Ready(Ok(()))
			} else {
				std::task::Poll::Pending
			}
		}),
	))
	.await?;
	assert!(interrupted);
	assert_eq!(results(&report), counts([("applied", 2)]));
	assert_eq!(report["next_sequence"], 3);
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [3, 4]);

	let rest = fixture.replay(&["--apply", "--from", "3"]).await?;
	assert_eq!(results(&rest), counts([("applied", 2)]));
	assert_eq!(held(&root)?, BTreeMap::new());
	let systems = "SELECT count(*) FROM edda_galaxy.entity WHERE kind = 'system'";
	assert_eq!(fixture.scalar(systems).await?, 4);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn a_database_that_refuses_everything_leaves_recorded_outcomes_alone() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let count = u64::from(refusal::MAX_RUN) + 20;
	fixture
		.project(
			&(1..=count)
				.map(|n| market(&format!("S{n}"), n, 1))
				.collect::<Vec<_>>(),
		)
		.await?;
	fixture
		.project(
			&(1..=count)
				.map(|n| jump(&format!("S{n}"), n, 1))
				.collect::<Vec<_>>(),
		)
		.await?;
	let before = held(&root)?;
	assert_eq!(before.len() as u64, count);
	sqlx::raw_sql(
		"CREATE FUNCTION public.refuse() RETURNS trigger LANGUAGE plpgsql AS $$
		BEGIN RAISE EXCEPTION 'faulty rule' USING ERRCODE = '23514'; END $$;
		CREATE TRIGGER refuse BEFORE INSERT ON edda_galaxy.entity
			FOR EACH ROW WHEN (NEW.kind = 'station' AND NEW.key <> '3') EXECUTE FUNCTION public.refuse()",
	)
	.execute(&mut fixture.db)
	.await?;
	// A short run that accepts nothing decides nothing.
	let short = fixture.replay(&["--apply", "--limit", "2"]).await?;
	assert_eq!(short["undecided_refusals"], 2);
	assert_eq!(held(&root)?, before);
	// An accepted message decides the refusals before it, but no later ones.
	let error = fixture.replay(&["--apply"]).await.unwrap_err();
	let error = format!("{error:#}");
	assert!(error.contains("continue with --from 4:"), "{error}");
	assert!(error.contains("(SQLSTATE 23514): faulty rule"), "{error}");
	let again = fixture.replay(&["--apply", "--from", "4"]).await;
	assert!(again.is_err());
	let after = held(&root)?;
	for (sequence, outcome) in &after {
		assert_eq!(outcome == &before[sequence], *sequence > 3, "{sequence}");
	}

	sqlx::raw_sql("DROP TRIGGER refuse ON edda_galaxy.entity")
		.execute(&mut fixture.db)
		.await?;
	fixture.replay(&["--apply"]).await?;
	assert_eq!(held(&root)?, BTreeMap::new());
	Ok(())
}

#[tokio::test]
async fn stored_errors_are_listed_safely_without_a_database() -> Result<()> {
	let dir = spool_root()?;
	let root = dir.path();
	push(
		root,
		&[
			jump("A", 1, 1),
			market("B", 2, 2),
			jump("C", 3, 3),
			jump("D", 4, 4),
		],
	)?;
	storage::atomic(&root.join("ack.json"), &4u64)?;
	let queue = Reader::open(root)?;
	let mut ledger = Ledger::open(root)?;
	let hostile = "bad name \u{202e}txt\u{200b} é";
	for (sequence, classification, reason) in [
		(1, Classification::Rejected, hostile),
		(2, Classification::Rejected, "second"),
		(3, Classification::Deferred, ""),
		(4, Classification::Rejected, "fourth"),
	] {
		let message = queue.message(sequence)?.unwrap();
		ledger.commit(&[outcome(&message, classification, reason)?])?;
	}
	let list = async |arguments: &[&str]| -> Result<Value> {
		let options = options(&[&["--errors"], arguments].concat())?;
		let guard = unlimited(root);
		let run = run(root, None, &options, &guard, std::future::pending());
		Ok(run.await?.0)
	};
	let all = list(&[]).await?;
	let errors = all["errors"].as_array().unwrap();
	assert_eq!(errors.len(), 3);
	assert_eq!(
		(
			&errors[0]["sequence"],
			&errors[0]["schema"],
			&errors[0]["event"]
		),
		(&json!(1), &json!("journal/1"), &json!("FSDJump"))
	);
	assert_eq!(errors[0]["error"], "bad name \\u{202e}txt\\u{200b} é");
	assert!(errors[0]["captured_at"].is_string());
	assert_eq!(
		printable("\u{1b}[2J\u{9b}31m\n\0é"),
		"\\u{1b}[2J\\u{9b}31m\\u{a}\\u{0}é"
	);
	let jumps = list(&["--event", "FSDJump", "--from", "2"]).await?;
	assert_eq!(jumps["errors"].as_array().unwrap().len(), 1);
	assert_eq!(jumps["errors"][0]["error"], "fourth");
	let first = list(&["--limit", "1"]).await?;
	assert_eq!(
		(
			first["errors"].as_array().unwrap().len(),
			&first["next_sequence"]
		),
		(1, &json!(2))
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn projected_messages_reach_side_projections_again() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let body = |schema: &str, event: &str, extra: Value| {
		let mut value = message(
			schema,
			&json!({"event":event,"timestamp":"2026-10-31T00:00:01Z","SystemAddress":7,"StarSystem":"Sol","StarPos":[0,0,0],"BodyID":1,"BodyName":"Sol 1"}),
		);
		let fields = extra.as_object().unwrap().clone();
		value["message"].as_object_mut().unwrap().extend(fields);
		value
	};
	fixture
		.project(&[
			body(
				"fssbodysignals/1",
				"FSSBodySignals",
				json!({"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":2}]}),
			),
			body(
				"journal/1",
				"Scan",
				json!({"PlanetClass":"Earthlike body","MassEM":1.0,"TerraformState":"","WasDiscovered":false,"WasMapped":false}),
			),
			jump("Sol", 7, 2),
		])
		.await?;
	let rows = [
		"SELECT count(*) FROM edda_galaxy.body_signal",
		"SELECT count(*) FROM edda_galaxy.body_value",
	];
	for table in rows {
		assert_eq!(fixture.scalar(table).await?, 1, "{table}");
	}
	// The first round repeats recorded messages, the second ones that an
	// earlier worker acknowledged without a ledger.
	for (round, recorded) in ["projected", "untracked"].into_iter().enumerate() {
		sqlx::raw_sql("DELETE FROM edda_galaxy.body_signal; DELETE FROM edda_galaxy.body_value")
			.execute(&mut fixture.db)
			.await?;
		if round == 1 {
			for suffix in ["", "-wal", "-shm"] {
				let _absent =
					std::fs::remove_file(root.join(format!("{}{suffix}", outcomes::FILE)));
			}
		}
		assert_eq!(fixture.replay(&["--event", "Scan"]).await?["selected"], 0);
		for (n, (schema, event)) in [
			("fssbodysignals/1", "FSSBodySignals"),
			("journal/1", "Scan"),
		]
		.into_iter()
		.enumerate()
		{
			let report = fixture
				.replay(&[
					"--schema",
					schema,
					"--event",
					event,
					"--include-projected",
					"--apply",
				])
				.await?;
			assert_eq!(selected(&report), counts([(recorded, 1)]));
			assert_eq!(results(&report), counts([("duplicate", 1)]));
			assert_eq!(report["oldest_sequence"], 1);
			assert!(report["oldest_at"].is_string());
			assert_eq!(fixture.scalar(rows[n]).await?, 1, "{}", rows[n]);
		}
	}
	let ledger = Ledger::open(&root)?;
	assert_eq!((ledger.unrecorded(1, 3)?, ledger.totals()?.held), (1, 0));
	assert!(!root.join("replay.json").exists());
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn replay_runs_beside_a_worker_and_retention() -> Result<()> {
	const MARKETS: u64 = 150;
	let mut fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let systems: Vec<_> = (1..=5).map(|n| jump(&format!("S{n}"), n, n)).collect();
	let markets = |second: u64| -> Vec<_> {
		(1..=MARKETS)
			.map(|id| market(&format!("S{}", id % 5 + 1), id, second))
			.collect()
	};
	fixture.project(&markets(1)).await?;
	fixture.project(&systems).await?;
	assert_eq!(Ledger::open(&root)?.totals()?.held, MARKETS);
	// The worker writes the same stations while the replay does.
	push(&root, &markets(2))?;
	let retention = retention::Retention::new(
		&root,
		retention::Policy {
			age_seconds: retention::DEFAULT_AGE_SECONDS,
			quota_bytes: 1_000_000_000,
		},
	)
	.spawn()?;
	let shared = &fixture;
	let replayed = std::thread::scope(|scope| -> Result<Value> {
		let runtime = || {
			tokio::runtime::Builder::new_current_thread()
				.enable_all()
				.build()
		};
		let drained = scope.spawn(move || runtime()?.block_on(shared.drain()));
		let replayed = scope.spawn(move || runtime()?.block_on(shared.replay(&["--apply"])));
		drained.join().unwrap()?;
		replayed.join().unwrap()
	})?;
	drop(retention);
	assert_eq!(
		(&replayed["projected"], &replayed["still_held"]),
		(&json!(MARKETS), &json!(0))
	);
	let total = 2 * MARKETS + 5;
	assert_eq!(storage::ack(&root)?, total);
	let ledger = Ledger::open(&root)?;
	let totals = ledger.totals()?;
	assert_eq!((totals.held, totals.held_bytes), (0, 0));
	assert_eq!(totals.counts.values().sum::<u64>(), total);
	assert_eq!(ledger.unrecorded(1, total)?, 0);
	let newest = fixture
		.scalar(
			"SELECT count(*) FROM edda_galaxy.entity WHERE kind = 'station' AND data::text LIKE '%Port%'",
		)
		.await?;
	assert_eq!(newest, i64::try_from(MARKETS)?);
	Ok(())
}

/// A worker publishes its status with and without the column of migration 0061.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn outcome_totals_are_published_once_the_column_exists() -> Result<()> {
	let mut fixture = Fixture::start().await?;
	sqlx::raw_sql("ALTER TABLE edda_galaxy.eddn_worker_status DROP COLUMN outcomes")
		.execute(&mut fixture.db)
		.await?;
	fixture
		.project(&[
			jump("Alpha", 1, 2),
			market("Beta", 1, 1),
			message("fixture/1", &json!({})),
			jump("Alpha", 1, 1),
		])
		.await?;
	let ack = "SELECT ack FROM edda_galaxy.eddn_worker_status";
	assert_eq!(fixture.scalar(ack).await?, 4);
	let recent = "SELECT count(*) FROM edda_galaxy.eddn_recent_outcome";
	assert_eq!(fixture.scalar(recent).await?, 4);
	sqlx::raw_sql(include_str!(
		"../../../migrations/0061_galaxy_eddn_outcomes.sql"
	))
	.execute(&mut fixture.db)
	.await?;
	fixture.project(&[message("fixture/1", &json!({}))]).await?;
	let outcomes: Value = sqlx::query_scalar("SELECT outcomes FROM edda_galaxy.eddn_worker_status")
		.fetch_one(&mut fixture.db)
		.await?;
	assert_eq!(outcomes["version"], 1);
	assert_eq!(
		(
			&outcomes["held"],
			&outcomes["untracked"],
			&outcomes["tracked_from"]
		),
		(&json!(3), &json!(0), &json!(1))
	);
	assert_eq!(outcomes["counts"].as_object().unwrap().len(), 10);
	assert_eq!(outcomes["counts"]["unsupported_schema"], 2);
	assert_eq!(outcomes["counts"]["test_message"], 0);
	let kinds = outcomes["kinds"].as_array().unwrap();
	assert_eq!(kinds[0]["schema"], "fixture/1");
	assert_eq!(
		(&kinds[0]["held"], &kinds[0]["last_sequence"]),
		(&json!(2), &json!(5))
	);
	let ignored = kinds
		.iter()
		.find(|kind| kind["classification"] == "ignored");
	assert_eq!(ignored.unwrap()["reason"], "older_observation");
	let spool = &outcomes["spool"];
	assert_eq!(
		(&spool["oldest_sequence"], &spool["quota_bytes"]),
		(&json!(1), &Value::Null)
	);
	assert!(spool["oldest_at"].is_string());
	assert!(spool["file_bytes"].as_u64() > spool["bytes"].as_u64());
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn one_replay_runs_at_a_time() -> Result<()> {
	for arguments in [&["--apply"][..], &["--apply", "--include-projected"]] {
		let fixture = Fixture::start().await?;
		let root = fixture.root().to_owned();
		fixture
			.project(&[1, 2].map(|n| jump(&format!("S{n}"), n, n)))
			.await?;
		for n in 1..=2 {
			fixture.hold(n, Classification::UnsupportedEvent, "")?;
		}
		let mut locked = Vec::new();
		// Polled before each message, while the replay runs.
		let shutdown = std::future::poll_fn(|_| {
			locked.push(storage::lock(&root, "replay.lock").is_err());
			std::task::Poll::Pending
		});
		Box::pin(run(
			&root,
			Some(&fixture.url),
			&options(arguments)?,
			&fixture.guard,
			shutdown,
		))
		.await?;
		assert_eq!(locked, [true, true], "{arguments:?}");
	}
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn refusals_that_are_already_recorded_do_not_stop_a_replay() -> Result<()> {
	let fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let bad = u64::from(refusal::MAX_RUN) + 20;
	// An accepted message now and then lets the worker record the refusals.
	let mut messages: Vec<_> = (1..=bad).map(|n| jump(&format!("a\0{n}"), n, 1)).collect();
	for n in 0..3 {
		messages.insert(n * 40, jump(&format!("Good{n}"), 1_000 + n as u64, 2));
	}
	messages.push(jump("Later", 5_000, 3));
	fixture.project(&messages).await?;
	let later = messages.len() as u64;
	fixture.hold(later, Classification::UnsupportedEvent, "")?;
	let before = held(&root)?.len();
	fixture.replay(&["--apply"]).await?;
	let after = held(&root)?;
	assert!(!after.contains_key(&later));
	assert_eq!(after.len(), before - 1);
	Ok(())
}

/// Prints the replay rate of realistic messages: `cargo test --release -p
/// edda-galaxy-sync -- --ignored --nocapture replay_rate`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "measurement against an owned PostgreSQL fixture"]
async fn replay_rate() -> Result<()> {
	const MARKETS: u64 = 1_000;
	let fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	let commodities: Vec<_> = (0..280)
		.map(|n| json!({"name":format!("commodity{n}"),"meanPrice":1_000 + n,"buyPrice":900 + n,"stock":10 * n,"stockBracket":2,"sellPrice":800 + n,"demand":0,"demandBracket":0}))
		.collect();
	let mut messages: Vec<_> = (1..=MARKETS)
		.map(|n| {
			let mut value = market(&format!("S{}", n % 100), n % 400, n % 60);
			value["message"]["commodities"] = json!(commodities);
			value["message"]["commodities"][0]["stock"] = json!(n);
			value
		})
		.collect();
	let systems: Vec<_> = (0..100)
		.map(|n| jump(&format!("S{n}"), n + 1, n % 60))
		.collect();
	fixture.project(&systems).await?;
	messages.extend((0..MARKETS).map(|n| {
		message(
			"journal/1",
			&json!({"event":"Scan","timestamp":format!("2026-10-31T00:00:{:02}Z", n % 60),"SystemAddress":n % 100 + 1,"StarSystem":format!("S{}", n % 100),"StarPos":[n % 100 + 1,0,0],"BodyID":n,"BodyName":format!("S{} {n}", n % 100),
				"PlanetClass":"Earthlike body","MassEM":1.0,"TerraformState":"","WasDiscovered":false,"WasMapped":false,"padding":"x".repeat(1_200)}),
		)
	}));
	push(&root, &messages)?;
	let started = Instant::now();
	storage::atomic(&root.join("ack.json"), &(100 + 2 * MARKETS))?;
	// The first replay projects every message, the second finds them recorded,
	// and the third settles markets whose outcome is unknown.
	let scans = ["--event", "Scan", "--include-projected", "--apply"];
	let markets = ["--schema", COMMODITY, "--include-projected", "--apply"];
	for (name, arguments) in [
		("new markets", &markets),
		("new scans", &scans),
		("projected scans", &scans),
	] {
		println!("{name}: {}", fixture.replay(arguments).await?);
	}
	for sequence in 101..=100 + MARKETS {
		fixture.hold(sequence, Classification::Deferred, "outcome_unknown")?;
	}
	let settled = fixture
		.replay(&[
			"--classification",
			"deferred_unlocated_or_ambiguous",
			"--apply",
		])
		.await?;
	println!("unknown markets: {settled}");
	assert_eq!(results(&settled), counts([("duplicate", MARKETS)]));
	println!("total {:?}", started.elapsed());
	Ok(())
}

/// The worker settles a deferred message once its station is stored, and a
/// message that stays held does not stop later ones.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn the_worker_retries_deferred_messages_and_keeps_unknown_ones() -> Result<()> {
	let fixture = Fixture::start().await?;
	let root = fixture.root().to_owned();
	fixture
		.project(&[market("Late", 11, 1), market("Never", 12, 1)])
		.await?;
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [1, 2]);
	let mut retry = Retry::new();
	assert!(!retry.due(), "the first run waits for an interval");
	let connections = edda_eddn::Connections::new(&root);
	let url = Some(fixture.url.as_str());

	fixture.project(&[jump("Late", 1, 2)]).await?;
	let again = retry.run(&connections, url, &fixture.guard, std::future::pending());
	assert!(!again.await);
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [2]);
	assert_eq!(retry.from, 1, "the next run starts again at the oldest");
	assert!(!retry.due());

	// Another replay holds the reservation: nothing changes, and the worker continues.
	fixture.project(&[jump("Never", 2, 3)]).await?;
	let other = Reservation::acquire(&root)?;
	let again = retry.run(&connections, url, &fixture.guard, std::future::pending());
	assert!(!again.await);
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [2]);
	drop(other);
	let stopped = retry.run(&connections, url, &fixture.guard, async { Ok(()) });
	assert!(stopped.await, "an interrupt ends the run");
	assert_eq!(held(&root)?.into_keys().collect::<Vec<_>>(), [2]);
	let again = retry.run(&connections, url, &fixture.guard, std::future::pending());
	assert!(!again.await);
	assert!(held(&root)?.is_empty());
	Ok(())
}
