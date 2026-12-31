//! A made-up galaxy in a PostgreSQL server of its own, with a dense place, a sparse
//! one and an empty one.
use crate::run::Plan;
use anyhow::{Context, Result};
use chrono::Utc;
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	spansh,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

const DENSE: [f64; 3] = [0.0; 3];
const SPARSE: [f64; 3] = [3000.0, 0.0, 0.0];

pub(crate) struct Fixture {
	pub(crate) database: IsolatedDatabase,
	/// It stops when this is dropped.
	_server: IsolatedPostgres,
}

impl Fixture {
	pub(crate) async fn new() -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		install(&mut db).await?;
		let mut writer = Writer::new(database.connect().await?).await?;
		let systems = galaxy()?;
		for some in systems.chunks(500) {
			let reports = some
				.iter()
				.map(|system| spansh::read(system.to_string().as_bytes()))
				.collect::<Result<Vec<_>, _>>()?;
			writer.reports(reports).await?;
		}
		drop(writer);
		analyze(&mut db).await?;
		// Without the extension there are no cold samples.
		let has_extension: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_available_extensions WHERE name = \
			'pg_buffercache')",
		)
		.fetch_one(&mut db)
		.await?;
		if has_extension {
			sqlx::raw_sql("CREATE EXTENSION pg_buffercache SCHEMA public")
				.execute(&mut db)
				.await?;
		}
		db.close().await?;
		Ok(Self {
			database,
			_server: server,
		})
	}
}

/// Gives the planner its statistics, and reads every row once so that no sample has
/// to mark rows as committed.
async fn analyze(db: &mut PgConnection) -> Result<()> {
	for statement in ["SET statement_timeout = 0", "VACUUM (ANALYZE)"] {
		sqlx::raw_sql(statement).execute(&mut *db).await?;
	}
	Ok(())
}

/// Points spread evenly in a ball, by the golden ratio and its like in three
/// dimensions.
fn ball(count: u32, radius: f64) -> impl Iterator<Item = (u32, [f64; 3])> {
	let along = |number: u32, step: f64| (f64::from(number) * step).fract() * 2.0 - 1.0;
	(0..)
		.map(move |number| {
			[0.819_172_513, 0.671_043_606, 0.549_700_478].map(|step| along(number, step) * radius)
		})
		.filter(move |at| at.iter().map(|at| at * at).sum::<f64>() <= radius * radius)
		.take(count as usize)
		.enumerate()
		.map(|(number, at)| (u32::try_from(number).unwrap_or_default(), at))
}

/// 2,000 systems within 60 light-years of Sol and 60 within 100 light-years of a point
/// far away. Every system has a rocky body. In the dense place every fourth system has a
/// station with a market, every tenth a gas giant with hotspots, and one system 25
/// light-years from Sol has the only earthlike world.
fn galaxy() -> Result<Vec<Value>> {
	let mut systems = Vec::new();
	for (number, at) in ball(2000, 60.0) {
		systems.push(system(number, at, true, false)?);
	}
	systems.push(system(2000, [25.0, 0.0, 0.0], false, true)?);
	for (number, [x, y, z]) in ball(60, 100.0) {
		systems.push(system(3000 + number, [x + SPARSE[0], y, z], false, false)?);
	}
	Ok(systems)
}

fn system(number: u32, at: [f64; 3], is_dense: bool, is_rare: bool) -> Result<Value> {
	let now = Utc::now().to_rfc3339();
	let name = format!("Test {number}");
	let cube = Cube::at(7, at).context("outside the galaxy")?;
	let address = SystemAddress::from_parts(cube, number.into())
		.context("too many systems")?
		.get();
	let body = |id: u32, class: &str| {
		json!({
			"id64": address + (u64::from(id) << 55), "bodyId": id, "name": format!("{name} {id}"),
			"type": "Planet", "subType": class, "updateTime": now, "distanceToArrival": 100 * id,
			"earthMasses": 0.5, "gravity": 0.1 + f64::from(number % 97) / 100.0,
		})
	};
	let mut rocky = body(1, "Rocky body");
	rocky["isLandable"] = json!(true);
	rocky["materials"] = json!({"Iron": 20.0, "Polonium": 0.5});
	let mut bodies = vec![rocky];
	if is_rare {
		bodies.push(body(2, "Earth-like world"));
	}
	if is_dense && number.is_multiple_of(10) {
		let mut giant = body(2, "Class I gas giant");
		giant["reserveLevel"] = json!("Pristine");
		giant["rings"] = json!([{"name": format!("{name} 2 A Ring"), "type": "Metallic", "mass": 1.0,
			"innerRadius": 2000.0, "outerRadius": 3000.0,
			"signals": {"signals": {"Platinum": 1 + number % 3}, "updateTime": now}}]);
		bodies.push(giant);
	}
	let is_inhabited = is_dense && number.is_multiple_of(4);
	let stations = if is_inhabited {
		let price = 100 + number % 50;
		vec![json!({
			"id": 1_000_000 + number, "name": format!("Port {number}"), "type": "Coriolis Starport",
			"updateTime": now, "primaryEconomy": "Refinery", "economies": {"Refinery": 100.0},
			"government": "Democracy", "controllingFaction": "Red", "distanceToArrival": 50.0,
			"services": ["Dock", "Market"], "landingPads": {"small": 1, "medium": 2, "large": 3},
			"market": {"updateTime": now, "prohibitedCommodities": [], "commodities": [
				{"symbol": "Gold", "name": "Gold", "buyPrice": price, "sellPrice": price - 10,
					"supply": if number.is_multiple_of(8) {500} else {0}, "demand": 500},
				{"symbol": "Platinum", "name": "Platinum", "buyPrice": 0, "sellPrice": 900 + price,
					"supply": 0, "demand": 500},
			]},
		})]
	} else {
		Vec::new()
	};
	Ok(json!({
		"id64": address, "name": name, "date": now, "bodyCount": bodies.len(),
		"coords": {"x": at[0], "y": at[1], "z": at[2]},
		"population": if is_inhabited {1000 + number} else {0},
		"bodies": bodies, "stations": stations,
	}))
}

/// Every kind of search, and pairs that look alike and cost very different amounts.
pub(crate) fn plan(samples: usize) -> Result<Plan> {
	let case = |kind: &str, center: [f64; 3], radius_ly: u32, limit: u32, filter: Value| {
		json!({"kind": kind, "within_ly": 5, "request":
			{"center": center, "radius_ly": radius_ly, "limit": limit, "filter": filter}})
	};
	let earthlike = json!({"classes": ["earthlike_world"]});
	Ok(serde_json::from_value(json!({
		"deployment": "fixture", "samples": samples, "clients": 8, "connections": 2,
		"cases": [
			// The same question in a dense, a sparse and an empty place.
			case("systems", DENSE, 100, 20, json!({})),
			case("systems", SPARSE, 100, 20, json!({})),
			case("systems", [0.0, 0.0, 9000.0], 100, 20, json!({})),
			// The one match ends the first, and there is no second one for the other.
			case("bodies", DENSE, 500, 1, earthlike.clone()),
			case("bodies", DENSE, 450, 2, earthlike.clone()),
			// Far from the only match, which is out of reach.
			case("bodies", SPARSE, 500, 1, earthlike),
			// The nearest rows end a search early, the best ones never do.
			case("bodies", DENSE, 500, 10, json!({"landable": true})),
			case("bodies", DENSE, 500, 10, json!({"order": "value"})),
			case("bodies", DENSE, 100, 10, json!({"landable": true, "order": "gravity"})),
			case("systems", DENSE, 100, 10, json!({"bodies": [{"like": {"ring_classes": ["metallic"]}}]})),
			case("stations", DENSE, 100, 10, json!({"services": ["market"]})),
			case("markets", DENSE, 100, 10, json!({"commodity": "gold"})),
			case("trades", DENSE, 30, 10, json!({})),
			case("hotspots", DENSE, 50, 10, json!({"mineral": "platinum"})),
			// Searches again around each ring.
			case("hotspots", DENSE, 50, 10, json!({"mineral": "platinum", "sell_radius_ly": 20})),
			case("materials", DENSE, 50, 10, json!({"materials": [{"name": "polonium"}]})),
			case("carrier-materials", DENSE, 100, 10, json!({"material": "aerogel"})),
			case("changes", DENSE, 100, 10, json!({})),
			case("colonies", DENSE, 100, 10, json!({})),
			case(
				"opportunities",
				DENSE,
				100,
				10,
				json!({"support": {"powers": ["aisling_duval"], "superpowers": ["empire"]}}),
			),
		],
	}))?)
}
