//! What is behind the scores of the best systems.
//!
//! Only the rows of the answer need it, so it is read once the ranking is done.
use super::Politics;
use crate::{
	near::run,
	rings::ring_name,
	system::{DISTANCE_SQUARED, RANGE, neighboring_cells},
	terms::name_of,
};
use anyhow::Result;
use edd_galaxy_model::{
	report::FIRST_BELT,
	vocabulary::{BODY_CLASS, BODY_SIGNAL, ECONOMY, POWER, POWER_STATE, RESERVE, RING_CLASS},
};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};
use std::{
	collections::{BTreeMap, BTreeSet, HashMap},
	time::{Duration, Instant},
};

/// SQL for a star, planet or moon `b` with a complete scan.
pub(super) const SCANNED: &str =
	"b.kind IN (2, 3) AND b.class IS NOT NULL AND b.scanned_at IS NOT NULL";

/// Adds the facts to the rows. If the time is up first, the rows say that they lack
/// them.
pub(super) async fn add(
	db: &mut PgConnection,
	rows: &mut [Value],
	politics: Politics,
	time: Duration,
) -> Result<()> {
	if rows.is_empty() {
		return Ok(());
	}
	let start = Instant::now();
	let left = || time.saturating_sub(start.elapsed());
	let address = |value: &Value| value["address"].as_str()?.parse::<i64>().ok();
	let addresses: Vec<_> = rows.iter().filter_map(address).collect();
	let places = rows.iter().flat_map(|row| {
		["nearest_inhabited", "supply_hub", "power_support"].map(|place| address(&row[place]))
	});
	let places = places.flatten().collect::<BTreeSet<_>>();
	let systems = read(db, systems(addresses.clone()), left()).await?;
	let places = read(db, inhabited(places.into_iter().collect()), left()).await?;
	// This one follows the most keys, and the others are of use without it.
	let claims = read(db, claims(addresses, politics), left()).await?;
	for row in rows {
		let own = address(row);
		let of = |found: &Option<HashMap<i64, Value>>, address: Option<i64>| {
			found.as_ref()?.get(&address?).cloned()
		};
		let Some(system) = of(&systems, own) else {
			row["details_missing"] = json!(true);
			continue;
		};
		describe(row, &system);
		for place in ["nearest_inhabited", "supply_hub", "power_support"] {
			if let Some(known) = of(&places, address(&row[place])) {
				merge(&mut row[place], known);
			}
		}
		row["claim_station"] = of(&claims, own).unwrap_or(Value::Null);
		if places.is_none() || claims.is_none() {
			row["details_missing"] = json!(true);
		}
	}
	Ok(())
}

fn merge(into: &mut Value, more: Value) {
	if let (Value::Object(into), Value::Object(more)) = (into, more) {
		into.extend(more);
	}
}

/// Rows by address, or nothing if the time was up.
async fn read(
	db: &mut PgConnection,
	query: QueryBuilder<Postgres>,
	time: Duration,
) -> Result<Option<HashMap<i64, Value>>> {
	let Some(rows) = run(db, query, time).await? else {
		return Ok(None);
	};
	let rows = rows
		.iter()
		.map(|row| Ok((row.try_get("address")?, row.try_get("row")?)));
	rows.collect::<Result<_>>().map(Some)
}

/// SQL for what can mean that a system `s` is claimed already: a station of an unknown
/// type, a construction site, or the beacon that a claim starts with. No other station
/// is in a system that the search offers, except for carriers and megaships.
const SIGNS: &str = "SELECT CASE WHEN t.kind IS NULL THEN 'unknown_station' ELSE 'construction_site' END AS kind,
		coalesce(t.given_name, t.name) AS name, t.updated_at AS seen_at
	FROM galaxy.station AS t WHERE t.system_address = s.address
		AND (t.kind NOT IN (7, 8, 9) OR t.kind IS NULL AND coalesce(t.name, '') !~ '^[A-Z0-9]{3}-[A-Z0-9]{3}$')
	UNION ALL SELECT 'colonization_beacon', NULL, max(g.seen_at)
	FROM galaxy.system_signal AS g WHERE g.system_address = s.address AND g.kind = 21 HAVING count(*) > 0";

fn systems(addresses: Vec<i64>) -> QueryBuilder<Postgres> {
	let mut query = QueryBuilder::new(format!(
		"SELECT s.address, jsonb_build_object(
			'name', n.name,
			'position_ly', jsonb_build_array(s.x, s.y, s.z),
			'star_class', {star_class},
			'body_count', s.body_count,
			'updated_at', s.updated_at,
			'population', s.population,
			'warnings', (SELECT jsonb_agg(to_jsonb(w) ORDER BY w.seen_at DESC) FROM ({SIGNS}) AS w),
			'bodies', (SELECT jsonb_agg(jsonb_build_object(
					'body_id', b.body_id, 'kind', b.kind, 'code', b.class, 'class', {class},
					'name', coalesce(b.name, btrim(concat(n.name, ' ', b.designation))),
					'landable', b.landable, 'arrival_ls', b.arrival_ls, 'reserve', {reserve},
					'scanned', {SCANNED},
					'signals', (SELECT jsonb_agg(jsonb_build_object('ring', g.ring, 'code', g.signal,
							'name', {signal}, 'count', g.count) ORDER BY g.ring, g.count DESC NULLS LAST, g.signal)
						FROM galaxy.body_signal AS g
						WHERE g.system_address = b.system_address AND g.body_id = b.body_id),
					'rings', (SELECT jsonb_agg(jsonb_build_object('ordinal', r.ordinal, 'name', r.name,
							'class', {ring_class}) ORDER BY r.ordinal)
						FROM galaxy.ring AS r
						WHERE r.system_address = b.system_address AND r.body_id = b.body_id)
				) ORDER BY b.arrival_ls NULLS LAST, b.body_id)
				FROM galaxy.body AS b WHERE b.system_address = s.address AND b.kind IN (2, 3))
		) AS row
		FROM galaxy.system AS s,
			LATERAL (SELECT galaxy.system_name(s.address, s.region, s.name) AS name OFFSET 0) AS n
		WHERE s.address = ANY(",
		star_class = name_of(&BODY_CLASS, "s.star_class"),
		class = name_of(&BODY_CLASS, "b.class"),
		reserve = name_of(&RESERVE, "b.reserve"),
		signal = name_of(&BODY_SIGNAL, "g.signal"),
		ring_class = name_of(&RING_CLASS, "r.class"),
	));
	query.push_bind(addresses).push(")");
	query
}

/// SQL for an inhabited system `n`.
fn neighbor() -> String {
	format!(
		"jsonb_build_object('address', n.address::text,
			'name', galaxy.system_name(n.address, n.region, n.name),
			'population', n.population, 'economy', {}, 'second_economy', {},
			'controlling_faction', (SELECT name FROM galaxy.faction WHERE id = n.controlling_faction),
			'power', {}, 'power_state', {}, 'power_at', n.power_at, 'factions_at', n.factions_at)",
		name_of(&ECONOMY, "n.economy"),
		name_of(&ECONOMY, "n.second_economy"),
		name_of(&POWER, "n.power"),
		name_of(&POWER_STATE, "n.power_state"),
	)
}

fn inhabited(addresses: Vec<i64>) -> QueryBuilder<Postgres> {
	let mut query = QueryBuilder::new(format!(
		"SELECT n.address, {} AS row FROM galaxy.system AS n WHERE n.address = ANY(",
		neighbor()
	));
	query.push_bind(addresses).push(")");
	query
}

/// The nearest station with a colonization contact from which each system can be
/// claimed, as the search asks.
fn claims(addresses: Vec<i64>, politics: Politics) -> QueryBuilder<Postgres> {
	let mut query = QueryBuilder::new(format!(
		"SELECT s.address, c.row FROM galaxy.system AS s JOIN LATERAL (
			SELECT to_jsonb(port) || jsonb_build_object('system', {},
				'distance_ly', round(n.distance::numeric, 2)) AS row
			FROM (SELECT n.*, sqrt({DISTANCE_SQUARED}) AS distance FROM galaxy.system AS n
				WHERE {} AND {DISTANCE_SQUARED} <= {RANGE} * {RANGE}",
		neighbor(),
		neighboring_cells(false),
	));
	if let Some(faction) = politics.faction {
		query
			.push(" AND n.controlling_faction = ")
			.push_bind(faction);
	}
	if let Some(power) = politics.power {
		query.push(" AND n.power = ").push_bind(power);
	}
	// In this order the stations of the nearest are read first, and often no others.
	query.push(" ORDER BY distance, n.address OFFSET 0) AS n ");
	politics.claim.join(&mut query);
	query.push("ORDER BY n.distance, n.address LIMIT 1) AS c ON true WHERE s.address = ANY(");
	query.push_bind(addresses).push(")");
	query
}

/// Adds what is known about the bodies to the row of a system.
fn describe(row: &mut Value, system: &Value) {
	let empty = Vec::new();
	let bodies = system["bodies"].as_array().unwrap_or(&empty);
	let of_kind = |kind: i64| bodies.iter().filter(|body| body["kind"] == kind).count();
	let scanned = bodies.iter().filter(|body| body["scanned"] == true).count();
	let total = system["body_count"].as_u64().filter(|total| *total > 0);
	let state = match total {
		_ if scanned == 0 => "none",
		None => "unknown_total",
		Some(total) if u64::try_from(scanned).is_ok_and(|scanned| scanned >= total) => "complete",
		Some(_) => "partial",
	};
	let landable = |body: &&Value| body["landable"] == true;
	let mut kinds = BTreeMap::<&str, (usize, usize)>::new();
	let mut economies = BTreeMap::<&str, usize>::new();
	for body in bodies {
		if let Some(class) = body["class"].as_str() {
			let count = kinds.entry(class).or_default();
			count.0 += 1;
			count.1 += usize::from(landable(&body));
		}
		for economy in favored(body) {
			*economies.entry(economy).or_default() += 1;
		}
	}
	let mut kinds: Vec<_> = kinds.into_iter().collect();
	kinds.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
	let mut economies: Vec<_> = economies.into_iter().collect();
	economies.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
	// Bodies are in the order of their distance from the star.
	let refinery = bodies
		.iter()
		.filter(landable)
		.find(|body| body["code"] == 103)
		.map(|body| {
			json!({"body_id": body["body_id"], "name": body["name"], "arrival_ls": body["arrival_ls"]})
		});
	for field in [
		"name",
		"position_ly",
		"star_class",
		"body_count",
		"updated_at",
	] {
		row[field] = system[field].clone();
	}
	let mut warnings: Vec<_> = list(system, "warnings").cloned().collect();
	if system["population"].is_null() {
		warnings.push(json!({"kind": "unknown_population", "name": null, "seen_at": null}));
	}
	row["warnings"] = json!(warnings);
	row["scan"] =
		json!({"state": state, "reported_total": total, "known": bodies.len(), "scanned": scanned});
	row["bodies"] = json!({
		"stars": of_kind(2), "planets": of_kind(3), "landable": bodies.iter().filter(landable).count(),
		"kinds": kinds.iter().map(|(class, (count, landable))|
			json!({"class": class, "count": count, "landable": landable})).collect::<Vec<_>>(),
	});
	row["refinery_world"] = json!(refinery);
	row["rings"] = bodies.iter().flat_map(rings).collect();
	row["port_economies"] = economies
		.iter()
		.map(|(economy, count)| json!({"economy": economy, "bodies": count}))
		.collect();
}

fn list<'a>(body: &'a Value, field: &str) -> impl Iterator<Item = &'a Value> + use<'a> {
	body[field].as_array().into_iter().flatten()
}

/// The rings of a body, without belts.
fn rings(body: &Value) -> Vec<Value> {
	list(body, "rings")
		.filter_map(|ring| {
			let ordinal = ring["ordinal"].as_i64()?;
			let hotspots: Vec<_> = list(body, "signals")
				.filter(|signal| signal["ring"] == ordinal)
				.map(|signal| json!({"name": signal["name"], "count": signal["count"]}))
				.collect();
			(ordinal < i64::from(FIRST_BELT)).then(|| {
				json!({"body_id": body["body_id"], "ordinal": ordinal,
					"name": ring_name(ring, body, ordinal), "class": ring["class"],
					"reserve": body["reserve"], "hotspots": hotspots})
			})
		})
		.collect()
}

/// The economies that a body gives a port on it or around it, by the
/// [notes of Trailblazers Update 3][notes]. How strong each is depends on what is
/// built, and only players have measured that.
///
/// [notes]: https://forums.frontier.co.uk/threads/elite-dangerous-trailblazers-update-3-wednesday-april-30.636973/
fn favored(body: &Value) -> BTreeSet<&'static str> {
	let of_class: &[&str] = match body["code"].as_i64() {
		Some(40..=54 | 60..=62 | 108) => &["high_tech", "tourism"],
		Some(1..=99) => &["military"],
		Some(101 | 102) => &["extraction"],
		Some(103) => &["refinery"],
		Some(104) => &["industrial", "refinery"],
		Some(105) => &["industrial"],
		Some(106) => &["agriculture", "high_tech", "military", "tourism"],
		Some(107) => &["agriculture", "tourism"],
		Some(109..=119) => &["high_tech", "industrial"],
		_ => &[],
	};
	let mut economies: BTreeSet<_> = of_class.iter().copied().collect();
	if list(body, "rings").next().is_some() {
		economies.insert("extraction");
	}
	for signal in list(body, "signals").filter(|signal| signal["ring"] == 0) {
		match signal["code"].as_i64() {
			Some(1 | 101..=199) => economies.extend(["agriculture", "terraforming"]),
			Some(2) => economies.extend(["extraction", "industrial"]),
			_ => {}
		}
	}
	economies
}

#[cfg(test)]
mod tests {
	use super::*;

	fn body(id: i64, code: i64, landable: bool, more: &Value) -> Value {
		let class = i16::try_from(code).expect("a code");
		let mut body = json!({"body_id": id, "kind": if code < 100 {2} else {3}, "code": code,
			"class": BODY_CLASS.name_of(class), "name": format!("Test {id}"), "landable": landable,
			"arrival_ls": 100 * id, "reserve": null, "scanned": true, "signals": null, "rings": null});
		merge(&mut body, more.clone());
		body
	}

	#[test]
	fn a_body_favors_the_economies_of_its_class_rings_and_signals() {
		for (code, more, expected) in [
			(103, json!({}), &["refinery"] as &[_]),
			(61, json!({}), &["high_tech", "tourism"]),
			(7, json!({}), &["military"]),
			(
				7,
				json!({"rings": [{"ordinal": 101}]}),
				&["extraction", "military"],
			),
			(
				102,
				json!({"signals": [{"ring": 0, "code": 1}]}),
				&["agriculture", "extraction", "terraforming"],
			),
			(
				103,
				json!({"signals": [{"ring": 0, "code": 2}]}),
				&["extraction", "industrial", "refinery"],
			),
			(
				114,
				json!({"signals": [{"ring": 1, "code": 28}]}),
				&["high_tech", "industrial"],
			),
			(0, json!({"code": null}), &[]),
		] {
			let found: Vec<_> = favored(&body(1, code, false, &more)).into_iter().collect();
			assert_eq!(found, expected, "{code} {more}");
		}
	}

	#[test]
	fn only_an_unknown_population_is_a_warning() {
		let warnings = |population: Value| {
			let mut row = json!({});
			describe(&mut row, &json!({"population": population}));
			row["warnings"].clone()
		};
		assert_eq!(warnings(json!(0)), json!([]));
		assert_eq!(
			warnings(json!(null)),
			json!([{"kind": "unknown_population", "name": null, "seen_at": null}])
		);
	}

	#[test]
	fn a_row_says_what_is_there_and_how_much_was_scanned() {
		let system = json!({"name": "Test", "body_count": 5, "bodies": [
			body(0, 6, false, &json!({})),
			body(1, 114, false, &json!({"reserve": "pristine",
				"rings": [{"ordinal": 1, "name": null, "class": "metallic"}, {"ordinal": 101, "class": "rocky"}],
				"signals": [{"ring": 1, "code": 28, "name": "platinum", "count": 2}]})),
			body(2, 103, true, &json!({})),
			body(3, 103, true, &json!({"scanned": false})),
		]});
		let mut row = json!({});
		describe(&mut row, &system);
		assert_eq!(
			row["scan"],
			json!({"state": "partial", "reported_total": 5, "known": 4, "scanned": 3})
		);
		assert_eq!(row["bodies"]["landable"], 2);
		assert_eq!(
			row["bodies"]["kinds"][0],
			json!({"class": "rocky", "count": 2, "landable": 2})
		);
		assert_eq!(row["refinery_world"]["body_id"], 2);
		assert_eq!(
			row["rings"],
			json!([{"body_id": 1, "ordinal": 1, "name": "Test 1 A Ring", "class": "metallic",
				"reserve": "pristine", "hotspots": [{"name": "platinum", "count": 2}]}])
		);
		assert_eq!(
			row["port_economies"][0],
			json!({"economy": "refinery", "bodies": 2})
		);

		let state = |total: Value, bodies: Value| {
			let mut row = json!({});
			describe(&mut row, &json!({"body_count": total, "bodies": bodies}));
			row["scan"]["state"].clone()
		};
		let star = json!([body(0, 6, false, &json!({}))]);
		assert_eq!(state(json!(1), star.clone()), "complete");
		assert_eq!(state(json!(null), star.clone()), "unknown_total");
		assert_eq!(state(json!(0), star), "unknown_total");
		assert_eq!(state(json!(3), json!(null)), "none");
	}
}
