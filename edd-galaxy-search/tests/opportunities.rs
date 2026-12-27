#![cfg(unix)]
//! Where a player can help or hinder somebody, among made-up systems.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	eddn::{self, Message},
	spansh,
};
use edd_galaxy_search::{
	Causes, DEFAULT_TIME, Near, Opportunities, OpportunityKind, OpportunitySearch, Refused,
	find_opportunities_at,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::time::Duration;

/// A Wednesday, the last day of a cycle of Powerplay.
fn now() -> DateTime<Utc> {
	"2026-03-04T12:00:00Z".parse().unwrap()
}

struct Galaxy {
	database: IsolatedDatabase,
	_server: IsolatedPostgres,
	db: PgConnection,
}

impl Galaxy {
	async fn new() -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		install(&mut db).await?;
		let mut writer = Writer::new(database.connect().await?).await?;
		// Influence of Red a week and more ago.
		writer
			.messages(vec![factions(
				"Tight",
				20.0,
				200,
				"Green",
				&[("Green", 0.3), ("Red", 0.2)],
			)])
			.await?;
		writer.messages(systems()).await?;
		let unknown = json!({"id64": address(80.0), "name": "Unknown", "population": 5,
			"date": "2026-03-04T00:00:00Z", "coords": {"x": 80.0, "y": 0.0, "z": 0.0}});
		writer
			.reports(vec![spansh::read(unknown.to_string().as_bytes())?])
			.await?;
		Ok(Self {
			db,
			database,
			_server: server,
		})
	}

	async fn find(&mut self, search: &OpportunitySearch) -> Result<Opportunities> {
		find_opportunities_at(&mut self.db, search, &near(), now(), DEFAULT_TIME).await
	}
}

fn near() -> Near {
	Near {
		center: [0.0; 3],
		radius_ly: 100.0,
		limit: 20,
	}
}

#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "places are near Sol"
)]
fn address(x: f64) -> u64 {
	let cube = Cube::at(7, [x, 0.0, 0.0]).unwrap();
	let number = (x + 1_000.0) as u64;
	SystemAddress::from_parts(cube, number).unwrap().get()
}

/// A jump into an inhabited system, so many hours ago.
fn jump(name: &str, x: f64, hours: i64, fields: &Value) -> Message {
	let at = (now() - TimeDelta::hours(hours)).to_rfc3339();
	let mut message = json!({
		"event": "FSDJump", "timestamp": at, "StarSystem": name, "SystemAddress": address(x),
		"StarPos": [x, 0.0, 0.0], "Population": 1000, "SystemAllegiance": "Independent",
		"SystemGovernment": "$government_Democracy;", "SystemEconomy": "$economy_HighTech;",
		"SystemSecurity": "$SYSTEM_SECURITY_medium;",
		"SystemFaction": {"Name": "Folk"}, "Factions": [presence("Folk", 1.0)],
		// None of the tests asks about this one.
		"ControllingPower": "Edmund Mahon", "Powers": ["Edmund Mahon"], "PowerplayState": "Exploited",
		"PowerplayStateControlProgress": 0.5,
	});
	message
		.as_object_mut()
		.unwrap()
		.extend(fields.as_object().unwrap().clone());
	let envelope = json!({
		"$schemaRef": "https://eddn.edcd.io/schemas/journal/1",
		"header": {"gameversion": "4.5.0.0", "uploaderID": "example"}, "message": message,
	});
	eddn::read(envelope.to_string().as_bytes()).unwrap()
}

fn presence(name: &str, influence: f64) -> Value {
	let allegiance = match name {
		"Red" => "Empire",
		"Blue" => "Federation",
		_ => "Independent",
	};
	json!({"Name": name, "Influence": influence, "Allegiance": allegiance,
		"Government": "Democracy", "FactionState": "None"})
}

fn factions(name: &str, x: f64, hours: i64, owner: &str, present: &[(&str, f64)]) -> Message {
	let present: Vec<_> = present
		.iter()
		.map(|(name, influence)| presence(name, *influence))
		.collect();
	let fields = json!({"SystemFaction": {"Name": owner}, "Factions": present});
	jump(name, x, hours, &fields)
}

fn level(name: &str, x: f64, hours: i64, power: &str, state: &str, progress: f64) -> Message {
	jump(
		name,
		x,
		hours,
		&json!({"ControllingPower": power, "Powers": [power], "PowerplayState": state,
			"PowerplayStateControlProgress": progress, "PowerplayStateReinforcement": 100,
			"PowerplayStateUndermining": 9000}),
	)
}

fn unoccupied(name: &str, x: f64, contenders: &[(&str, f64)]) -> Message {
	let powers: Vec<_> = contenders.iter().map(|(power, _)| *power).collect();
	let progress: Vec<_> = contenders
		.iter()
		.map(|(power, progress)| json!({"Power": power, "ConflictProgress": progress}))
		.collect();
	jump(
		name,
		x,
		1,
		&json!({"ControllingPower": null, "Powers": powers, "PowerplayState": "Unoccupied",
			"PowerplayStateControlProgress": null, "PowerplayConflictProgress": progress}),
	)
}

fn fighting(name: &str, x: f64, kind: &str, status: &str) -> Message {
	let field = if status == "active" {
		"ActiveStates"
	} else {
		"PendingStates"
	};
	let presence_of = |name| {
		let mut presence = presence(name, 0.3);
		presence[field] = json!([{"State": kind}]);
		presence
	};
	jump(
		name,
		x,
		2,
		&json!({"SystemFaction": {"Name": "Red"}, "Factions": [presence_of("Red"), presence_of("Blue"), presence("Folk", 0.4)],
			"Conflicts": [{"WarType": kind, "Status": status,
				"Faction1": {"Name": "Blue", "Stake": "", "WonDays": 2},
				"Faction2": {"Name": "Red", "Stake": "Red Dock", "WonDays": 1}}]}),
	)
}

fn leaving() -> Message {
	let mut red = presence("Red", 0.02);
	red["ActiveStates"] = json!([{"State": "Retreat"}]);
	jump(
		"Leaving",
		30.0,
		3,
		&json!({"SystemFaction": {"Name": "Green"}, "Factions": [presence("Green", 0.9), red]}),
	)
}

fn systems() -> Vec<Message> {
	const HERS: &str = "Aisling Duval";
	const HIS: &str = "Archon Delaine";
	vec![
		level("Capital", 0.0, 1, HERS, "Stronghold", 0.5),
		// 6,500 control points below its level, as the journal writes it.
		level(
			"Falling",
			40.0,
			1,
			HERS,
			"Fortified",
			(4_294_967_296.0 - 6_500.0) / 650_000.0,
		),
		level("Rising", 50.0, 1, HERS, "Exploited", 0.95),
		level("Weak", 60.0, 1, HIS, "Exploited", 0.05),
		level("Firm", 65.0, 1, HIS, "Exploited", 0.9),
		// Eight days ago, in the cycle before.
		level("Old", 70.0, 192, HERS, "Exploited", -0.1),
		unoccupied("Open", 25.0, &[(HERS, 0.35), (HIS, 0.5)]),
		unoccupied("Free", -29.0, &[]),
		unoccupied("Beyond", -60.0, &[]),
		fighting("War", 10.0, "War", "active"),
		fighting("Vote", 300.0, "Election", "pending"),
		factions("Tight", 20.0, 3, "Green", &[("Green", 0.32), ("Red", 0.3)]),
		leaving(),
		// So little influence alone says nothing.
		factions("Small", 33.0, 3, "Green", &[("Green", 0.9), ("Red", 0.02)]),
		// Blue has it to itself.
		factions("Alone", 45.0, 3, "Blue", &[("Blue", 1.0)]),
		// No power can win what takes no part in Powerplay.
		jump(
			"Apart",
			15.0,
			1,
			&json!({"ControllingPower": null, "Powers": null, "PowerplayState": null,
				"PowerplayStateControlProgress": null}),
		),
		factions(
			"Growing",
			35.0,
			30,
			"Blue",
			&[("Blue", 0.7), ("Green", 0.3)],
		),
	]
}

fn names(list: &[&str]) -> Vec<String> {
	list.iter().map(|name| (*name).to_owned()).collect()
}

fn powers(list: &[&str]) -> Causes {
	Causes {
		powers: names(list),
		..Causes::default()
	}
}

fn minor(list: &[&str]) -> Causes {
	Causes {
		factions: names(list),
		..Causes::default()
	}
}

fn found(answer: &Opportunities) -> Vec<(&str, &str)> {
	let rows = answer.rows.iter();
	rows.map(|row| (row["name"].as_str().unwrap(), row["kind"].as_str().unwrap()))
		.collect()
}

fn row<'a>(answer: &'a Opportunities, name: &str) -> &'a Value {
	answer.rows.iter().find(|row| row["name"] == name).unwrap()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_power_is_helped_and_another_hindered() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let search = OpportunitySearch {
		support: powers(&["Aisling Duval"]),
		oppose: powers(&["archon_delaine"]),
		..OpportunitySearch::default()
	};
	let answer = galaxy.find(&search).await?;
	assert!(answer.search_complete);
	assert_eq!(
		found(&answer),
		[
			("Falling", "hold_system"),
			("Weak", "undermine_system"),
			("Open", "acquire_system"),
			("Rising", "raise_system"),
			("Free", "acquire_system"),
			// It is urgent, but nobody knows whether that is still so.
			("Old", "hold_system"),
		]
	);
	let falling = row(&answer, "Falling");
	assert_eq!(
		falling["helps"],
		json!([{"type": "power", "name": "aisling_duval"}])
	);
	assert_eq!(falling["why"]["next_state"], "exploited");
	assert_eq!(falling["why"]["is_below"], true);
	let missing = falling["why"]["control_points"].as_f64().unwrap();
	assert!((missing - 6_500.0).abs() < 700.0, "{missing}");
	assert_eq!(falling["why"]["undermining"], 9000);
	assert_eq!(
		(&falling["certainty"], &falling["outdated"]),
		(&json!("likely"), &json!(false))
	);
	assert_eq!(falling["power_state"], "fortified");

	let weak = row(&answer, "Weak");
	assert_eq!(
		weak["hinders"],
		json!([{"type": "power", "name": "archon_delaine"}])
	);
	assert_eq!(weak["why"]["next_state"], "unoccupied");
	assert_eq!(weak["why"]["control_points"], 17_500.0);

	let open = row(&answer, "Open");
	assert_eq!(open["hinders"], weak["hinders"], "it leads there");
	assert_eq!(open["why"]["is_contested"], true);
	assert_eq!(
		open["why"]["contenders"],
		json!([
			{"power": "archon_delaine", "progress_percent": 50.0, "control_points": 60_000.0},
			{"power": "aisling_duval", "progress_percent": 35.0, "control_points": 42_000.0},
		])
	);
	assert_eq!(open["why"]["control_points"], 78_000.0);
	// Falling is nearer, 15 light-years away.
	assert_eq!(open["why"]["supported_from"]["name"], "Falling");
	assert_eq!(open["why"]["supported_from"]["distance_ly"], 15.0);
	assert_eq!(
		row(&answer, "Free")["why"]["supported_from"]["name"],
		"Capital"
	);

	let old = row(&answer, "Old");
	assert_eq!(
		(&old["certainty"], &old["outdated"]),
		(&json!("possible"), &json!(true))
	);
	assert_eq!(answer.looked_at.without_report, 1, "Unknown");
	assert_eq!(answer.looked_at.outdated, 1);
	assert_eq!(answer.looked_at.systems, 17);
	assert_eq!(
		(answer.powers_radius_ly, answer.factions_radius_ly),
		(Some(100.0), None)
	);
	assert_eq!(
		serde_json::to_value(answer.powerplay_cycle)?,
		json!({"started_at": "2026-02-26T07:00:00Z", "ends_at": "2026-03-05T07:00:00Z"})
	);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn support_from_outside_the_radius_counts() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let search = OpportunitySearch {
		support: powers(&["aisling_duval"]),
		..OpportunitySearch::default()
	};
	let near = Near {
		center: [-40.0, 0.0, 0.0],
		radius_ly: 20.0,
		limit: 20,
	};
	let answer = find_opportunities_at(&mut galaxy.db, &search, &near, now(), DEFAULT_TIME).await?;
	// Beyond is 60 light-years from the Stronghold.
	assert_eq!(found(&answer), [("Free", "acquire_system")]);
	assert_eq!(answer.looked_at.systems, 2);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_faction_is_helped_and_another_hindered() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let search = OpportunitySearch {
		support: minor(&["red"]),
		oppose: minor(&["Blue"]),
		..OpportunitySearch::default()
	};
	let answer = galaxy.find(&search).await?;
	assert_eq!(
		found(&answer),
		[
			("War", "conflict"),
			("Leaving", "retreat"),
			("Tight", "control"),
			("Growing", "expansion"),
		]
	);
	let war = row(&answer, "War");
	assert_eq!(war["helps"], json!([{"type": "faction", "name": "Red"}]));
	assert_eq!(war["hinders"], json!([{"type": "faction", "name": "Blue"}]));
	assert_eq!(
		war["why"],
		json!({"conflict": "war", "status": "active", "is_about_control": true,
			"work_for": {"faction": "Red", "days_won": 1, "stake": "Red Dock"},
			"against": {"faction": "Blue", "days_won": 2, "stake": null}})
	);
	assert_eq!(war["certainty"], "reported");
	assert_eq!(war["actions"][0], "conflict_zones");

	let tight = &row(&answer, "Tight")["why"];
	assert_eq!(
		(&tight["work_for"], &tight["against"]),
		(&json!("Red"), &json!("Green"))
	);
	assert_eq!(tight["challenger"]["change_in_a_week"], 10.0);
	assert_eq!(tight["controller"]["influence_percent"], 32.0);
	let leaving = &row(&answer, "Leaving")["why"];
	assert_eq!(
		(&leaving["state"], &leaving["change_in_a_week"]),
		(&json!("active"), &json!(null))
	);
	// More than a day ago.
	assert_eq!(row(&answer, "Growing")["outdated"], true);
	assert_eq!(answer.looked_at.systems, 6, "Small and Alone too");
	assert_eq!(
		(answer.powers_radius_ly, answer.factions_radius_ly),
		(None, Some(100.0))
	);

	// Their systems are known by name, so the radius doesn't matter much.
	let far = Near {
		radius_ly: 100_000.0,
		..near()
	};
	let answer = find_opportunities_at(&mut galaxy.db, &search, &far, now(), DEFAULT_TIME).await?;
	assert!(answer.search_complete);
	assert_eq!(answer.searched_radius_ly, 100_000.0);
	assert_eq!(row(&answer, "Vote")["why"]["status"], "pending");
	assert_eq!(row(&answer, "Vote")["actions"][0], "election_missions");
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_faction_that_expands_already_needs_no_help_for_it() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let search = OpportunitySearch {
		support: minor(&["Blue"]),
		kinds: vec![OpportunityKind::Expansion],
		..OpportunitySearch::default()
	};
	let answer = galaxy.find(&search).await?;
	assert_eq!(found(&answer), [("Growing", "expansion")]);

	// The state is one of the whole faction. A newer report from anywhere shows it.
	let elsewhere = |name, x, hours, states: Value| {
		let mut blue = presence("Blue", 0.4);
		blue["PendingStates"] = states;
		let fields =
			json!({"SystemFaction": {"Name": "Green"}, "Factions": [presence("Green", 0.6), blue]});
		jump(name, x, hours, &fields)
	};
	let mut writer = Writer::new(galaxy.database.connect().await?).await?;
	let begun = json!([{"State": "Expansion", "Trend": 0}]);
	writer
		.messages(vec![elsewhere("Begun", 90.0, 1, begun)])
		.await?;
	assert_eq!(found(&galaxy.find(&search).await?), []);
	// And a still newer one shows that it is over.
	writer
		.messages(vec![elsewhere("Over", 95.0, 0, json!([]))])
		.await?;
	assert_eq!(
		found(&galaxy.find(&search).await?),
		[("Growing", "expansion")]
	);
	Ok(())
}

/// Red gets into so many far systems that they can't be looked up one by one.
async fn spread_red(galaxy: &mut Galaxy) -> Result<()> {
	for sql in [
		"INSERT INTO galaxy.system (address, updated_at, population, x, y, z, name)
			SELECT n, now(), 1000, 5000, 5000, 5000, 'Far ' || n FROM generate_series(1, 2100) AS n",
		"INSERT INTO galaxy.system_faction (system_address, faction_id, influence)
			SELECT n, (SELECT id FROM galaxy.faction WHERE name = 'Red'), 0.2
			FROM generate_series(1, 2100) AS n",
	] {
		sqlx::raw_sql(sql).execute(&mut galaxy.db).await?;
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_faction_in_many_systems_is_found_around_the_start() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let search = OpportunitySearch {
		support: Causes {
			factions: names(&["Red"]),
			..powers(&["aisling_duval"])
		},
		..OpportunitySearch::default()
	};
	let before = galaxy.find(&search).await?;
	assert!(found(&before).contains(&("War", "conflict")));
	assert!(found(&before).contains(&("Falling", "hold_system")));
	spread_red(&mut galaxy).await?;
	let after = galaxy.find(&search).await?;
	assert_eq!(after.rows, before.rows);
	assert_eq!(after.looked_at, before.looked_at);
	assert_eq!(
		(after.powers_radius_ly, after.factions_radius_ly),
		(Some(100.0), Some(100.0))
	);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn powers_are_answered_when_there_is_no_time_for_factions() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let search = OpportunitySearch {
		support: Causes {
			factions: names(&["Red"]),
			..powers(&["aisling_duval"])
		},
		..OpportunitySearch::default()
	};
	// Nobody can read the factions while somebody else changes their table.
	let mut other = galaxy.database.connect().await?;
	sqlx::raw_sql("BEGIN; LOCK TABLE galaxy.system_faction IN ACCESS EXCLUSIVE MODE")
		.execute(&mut other)
		.await?;
	sqlx::raw_sql("SET lock_timeout = 0")
		.execute(&mut galaxy.db)
		.await?;
	let time = Duration::from_secs(3);
	let answer = find_opportunities_at(&mut galaxy.db, &search, &near(), now(), time).await?;
	assert_eq!(found(&answer)[0], ("Falling", "hold_system"));
	assert!(!answer.search_complete);
	assert_eq!(
		(answer.powers_radius_ly, answer.factions_radius_ly),
		(Some(100.0), Some(0.0))
	);
	assert!(answer.searched_radius_ly.abs() < f64::EPSILON);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_superpower_counts_where_control_or_a_conflict_is_at_stake() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let empire = || Causes {
		superpowers: names(&["Empire"]),
		..Causes::default()
	};
	let mut search = OpportunitySearch {
		support: empire(),
		..OpportunitySearch::default()
	};
	let answer = galaxy.find(&search).await?;
	assert_eq!(found(&answer), [("War", "conflict"), ("Tight", "control")]);
	assert_eq!(
		row(&answer, "War")["helps"],
		json!([{"type": "superpower", "name": "empire"}])
	);
	assert_eq!(row(&answer, "War")["why"]["work_for"]["faction"], "Red");

	// A faction that is named too is found both ways, and counts once.
	search.support.factions = names(&["Red"]);
	let answer = galaxy.find(&search).await?;
	assert_eq!(
		found(&answer),
		[
			("War", "conflict"),
			("Leaving", "retreat"),
			("Tight", "control")
		]
	);

	// It comes before one that only its superpower speaks for.
	search.support.superpowers = names(&["Empire", "Federation"]);
	let answer = galaxy.find(&search).await?;
	let war = row(&answer, "War");
	assert_eq!(war["why"]["work_for"]["faction"], "Red");
	assert_eq!(war["helps"], json!([{"type": "faction", "name": "Red"}]));
	assert_eq!(war["hinders"], json!([]));

	// One that is opposed stays so, whatever its superpower.
	search.support = empire();
	search.oppose = minor(&["Red"]);
	let answer = galaxy.find(&search).await?;
	assert_eq!(row(&answer, "War")["why"]["work_for"]["faction"], "Blue");
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn the_request_decides_what_counts() -> Result<()> {
	let mut galaxy = Galaxy::new().await?;
	let any = OpportunitySearch {
		support: Causes {
			factions: names(&["Red"]),
			..powers(&["aisling_duval"])
		},
		..OpportunitySearch::default()
	};
	let only = |kinds: &[OpportunityKind]| OpportunitySearch {
		kinds: kinds.to_vec(),
		..any.clone()
	};
	let answer = galaxy
		.find(&only(&[OpportunityKind::AcquireSystem]))
		.await?;
	assert_eq!(
		found(&answer),
		[("Open", "acquire_system"), ("Free", "acquire_system")]
	);
	let answer = galaxy.find(&only(&[OpportunityKind::Retreat])).await?;
	assert_eq!(found(&answer), [("Leaving", "retreat")]);
	assert_eq!(answer.looked_at.systems, 4, "no powers were read");

	let fresh = OpportunitySearch {
		include_outdated: false,
		..any.clone()
	};
	let answer = galaxy.find(&fresh).await?;
	assert!(answer.rows.iter().all(|row| row["outdated"] == false));
	assert_eq!(
		answer.looked_at.outdated, 1,
		"Old counts, though it is not shown"
	);

	let mixed = OpportunitySearch {
		support: minor(&["GREEN", "Red"]),
		oppose: minor(&["blue", "Nobody", "Nobody else"]),
		..OpportunitySearch::default()
	};
	let error = galaxy.find(&mixed).await.unwrap_err();
	assert_eq!(error.to_string(), "unknown minor faction \"Nobody\"");

	for (search, hint) in [
		(OpportunitySearch::default(), "at least one"),
		(
			OpportunitySearch {
				oppose: any.support.clone(),
				..any.clone()
			},
			"both",
		),
		(
			OpportunitySearch {
				support: minor(&["Nobody"]),
				..OpportunitySearch::default()
			},
			"Nobody",
		),
		(
			OpportunitySearch {
				support: powers(&["Red"]),
				..OpportunitySearch::default()
			},
			"aisling_duval",
		),
		(
			OpportunitySearch {
				support: Causes {
					superpowers: names(&["independent"]),
					..Causes::default()
				},
				..OpportunitySearch::default()
			},
			"empire",
		),
		(
			OpportunitySearch {
				support: minor(&["Red"; 41]),
				..OpportunitySearch::default()
			},
			"at most",
		),
	] {
		let error = galaxy.find(&search).await.unwrap_err();
		assert!(error.is::<Refused>(), "{error:#}");
		assert!(error.to_string().contains(hint), "{error}");
	}
	// Without time nothing is known at any distance, and the answer says so.
	let answer =
		find_opportunities_at(&mut galaxy.db, &any, &near(), now(), Duration::ZERO).await?;
	assert!(!answer.search_complete);
	assert_eq!(answer.rows, [] as [Value; 0]);
	assert!(answer.searched_radius_ly < near().radius_ly);
	Ok(())
}
