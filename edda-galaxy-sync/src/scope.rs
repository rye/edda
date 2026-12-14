use anyhow::{Result, ensure};
use edda_eddn::outcomes::Classification;
use edda_galaxy::{
	EddnSupport,
	eddn_identity::{Identity, check_route, station_position},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{borrow::Cow, path::Path};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged, try_from = "ScopeFields")]
pub enum Scope {
	// Keep the field order and types for existing files and checkpoint hashes.
	Box {
		center_ly: [f64; 3],
		half_extent_ly: f64,
	},
	All {
		all: bool,
	},
}

// Decode coordinates directly as f64, as the original box did. Serde's
// untagged buffering cannot decode JSON decimals with arbitrary_precision.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeFields {
	#[serde(default, deserialize_with = "present")]
	center_ly: Option<[f64; 3]>,
	#[serde(default, deserialize_with = "present")]
	half_extent_ly: Option<f64>,
	#[serde(default, deserialize_with = "present")]
	all: Option<bool>,
}
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
	d: D,
) -> Result<Option<T>, D::Error> {
	T::deserialize(d).map(Some)
}
impl TryFrom<ScopeFields> for Scope {
	type Error = &'static str;

	fn try_from(fields: ScopeFields) -> Result<Self, Self::Error> {
		match (fields.center_ly, fields.half_extent_ly, fields.all) {
			(Some(center_ly), Some(half_extent_ly), None) => Ok(Self::Box {
				center_ly,
				half_extent_ly,
			}),
			(None, None, Some(true)) => Ok(Self::All { all: true }),
			_ => Err("scope requires either center_ly and half_extent_ly, or all: true"),
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decision {
	Selected,
	Outside,
	Deferred,
}
impl Scope {
	pub fn validate(&self) -> Result<()> {
		match self {
			Self::Box {
				center_ly,
				half_extent_ly,
			} => ensure!(
				center_ly.iter().all(|x| x.is_finite())
					&& *half_extent_ly > 0.
					&& *half_extent_ly <= 500.,
				"scope requires finite coordinates and half extent 0..500 Ly"
			),
			Self::All { all } => ensure!(*all, "galaxy-wide scope requires all: true"),
		}
		Ok(())
	}
	pub fn load(root: &Path) -> Result<Self> {
		let s: Self = crate::storage::load(&root.join("scope.json"))?;
		s.validate()?;
		Ok(s)
	}
	pub fn load_optional(root: &Path) -> Result<Option<Self>> {
		if root.join("scope.json").try_exists()? {
			return Self::load(root).map(Some);
		}
		Ok(None)
	}
	pub fn form(&self) -> &'static str {
		match self {
			Self::Box { .. } => "box",
			Self::All { .. } => "galaxy-wide",
		}
	}
	pub fn id(&self) -> String {
		use sha2::{Digest, Sha256};
		format!("{:x}", Sha256::digest(serde_json::to_vec(self).unwrap()))
	}
	pub fn spansh_decision(&self, system: &Value) -> Decision {
		if matches!(self, Self::All { .. })
			&& (system["id64"].as_u64().is_none()
				|| system["name"].as_str().is_none_or(str::is_empty))
		{
			return Decision::Deferred;
		}
		self.decide(&system["coords"])
	}
	fn hop_decision(&self, hop: &Value) -> Decision {
		if hop["SystemAddress"].as_u64().is_none()
			|| hop["StarSystem"].as_str().is_none_or(str::is_empty)
		{
			return Decision::Deferred;
		}
		self.decide(&hop["StarPos"])
	}
	fn route_decision(&self, message: &Value) -> Decision {
		let Some(hops) = message["Route"].as_array() else {
			return Decision::Deferred;
		};
		let decisions: Vec<_> = hops.iter().map(|hop| self.hop_decision(hop)).collect();
		if decisions.is_empty() || decisions.contains(&Decision::Selected) {
			Decision::Selected
		} else if decisions.contains(&Decision::Outside) {
			Decision::Outside
		} else {
			Decision::Deferred
		}
	}
	/// Keep only the route hops inside this scope. Other messages pass whole.
	fn admitted<'a>(&self, envelope: &'a Value) -> Result<Cow<'a, Value>> {
		if Identity::of(envelope) != Some(Identity::Route) {
			return Ok(Cow::Borrowed(envelope));
		}
		check_route(&envelope["message"])?;
		let mut envelope = envelope.clone();
		if let Some(hops) = envelope["message"]["Route"].as_array_mut() {
			hops.retain(|hop| self.hop_decision(hop) == Decision::Selected);
		}
		Ok(Cow::Owned(envelope))
	}
	fn decide(&self, v: &Value) -> Decision {
		let Some(p) = coords(v) else {
			return Decision::Deferred;
		};
		match self {
			Self::Box {
				center_ly,
				half_extent_ly,
			} if (0..3).any(|i| (p[i] - center_ly[i]).abs() > *half_extent_ly) => Decision::Outside,
			Self::All { .. } if v.as_array().is_some_and(|a| a.len() != 3) => Decision::Deferred,
			_ => Decision::Selected,
		}
	}
	fn decide_stored(&self, rows: &[Value]) -> Decision {
		match rows {
			[coords] => self.decide(coords),
			_ => Decision::Deferred,
		}
	}
}
fn coords(v: &Value) -> Option<[f64; 3]> {
	let p = if v.is_array() {
		[v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?]
	} else {
		[v["x"].as_f64()?, v["y"].as_f64()?, v["z"].as_f64()?]
	};
	p.iter().all(|x| x.is_finite()).then_some(p)
}
enum EddnLocation<'a> {
	Decided(Decision),
	Lookup {
		name: &'a str,
		address: Option<String>,
	},
}
fn eddn_location<'a>(s: &Scope, v: &'a Value) -> EddnLocation<'a> {
	let m = &v["message"];
	let name = edda_galaxy::eddn_system_name(v);
	if matches!(s, Scope::All { .. }) {
		let by_market = matches!(Identity::of(v), Some(Identity::Stock(_)))
			|| v["$schemaRef"].as_str().is_some_and(|s| {
				s.trim_end_matches('#') == "https://eddn.edcd.io/schemas/commodity/3"
			});
		let valid_id = if by_market {
			m["marketId"].as_u64().is_some()
				&& (m["SystemAddress"].is_null()
					|| m["SystemAddress"].as_u64().is_some()
					|| m["SystemAddress"]
						.as_str()
						.is_some_and(|a| a.parse::<u64>().is_ok()))
		} else {
			m["SystemAddress"].as_u64().is_some()
		};
		if name.is_err() || !valid_id {
			return EddnLocation::Decided(Decision::Deferred);
		}
	}
	if m.get("StarPos").is_some_and(|p| !p.is_null()) {
		return EddnLocation::Decided(s.decide(&m["StarPos"]));
	}
	let Ok(name) = name else {
		return EddnLocation::Decided(Decision::Deferred);
	};
	let address = m.get("SystemAddress").and_then(|v| {
		v.as_str()
			.map(str::to_owned)
			.or_else(|| v.as_u64().map(|n| n.to_string()))
	});
	EddnLocation::Lookup { name, address }
}
/// The location decision a message supports on its own, or `None` if it depends
/// on the stored systems. Workers acknowledged routes, docking messages, station
/// stock, carrier materials and exobiology scans before they could project them,
/// so those never prove an outcome.
pub fn eddn_own_decision(s: &Scope, v: &Value) -> Option<Decision> {
	if Identity::of(v).is_some() || v["message"]["event"] == "ScanOrganic" {
		return None;
	}
	match eddn_location(s, v) {
		EddnLocation::Decided(decision) => Some(decision),
		EddnLocation::Lookup { .. } => None,
	}
}
/// The classification of a message that no projector consumes.
pub fn not_projected(v: &Value) -> Option<Classification> {
	match edda_galaxy::eddn_support(v) {
		EddnSupport::Supported => None,
		EddnSupport::Test => Some(Classification::TestMessage),
		EddnSupport::UnsupportedSchema => Some(Classification::UnsupportedSchema),
		EddnSupport::UnsupportedEvent => Some(Classification::UnsupportedEvent),
	}
}
pub async fn eddn_decision(db: &mut sqlx::PgConnection, s: &Scope, v: &Value) -> Result<Decision> {
	let position;
	let (name, address) = match Identity::of(v) {
		Some(Identity::Route) => return Ok(s.route_decision(&v["message"])),
		Some(Identity::Docking | Identity::Materials) => {
			let Some(stored) = station_position(db, v).await? else {
				return Ok(Decision::Deferred);
			};
			if matches!(s, Scope::All { .. }) {
				return Ok(Decision::Selected);
			}
			position = stored;
			let Some(name) = position["system"].as_str() else {
				return Ok(Decision::Deferred);
			};
			(name, position["systemAddress"].as_str().map(str::to_owned))
		}
		Some(Identity::Stock(_)) | None => match eddn_location(s, v) {
			EddnLocation::Decided(decision) => return Ok(decision),
			EddnLocation::Lookup { name, address } => (name, address),
		},
	};
	let ver = v["header"]["gameversion"].as_str().unwrap_or("");
	let world = if ver.starts_with("CAPI-Live-")
		|| ver
			.split('.')
			.next()
			.and_then(|x| x.parse::<u32>().ok())
			.is_some_and(|n| n >= 4)
	{
		"live"
	} else if ver.starts_with("CAPI-Legacy-") || ver.starts_with("3.") {
		"legacy"
	} else {
		"unknown"
	};
	// In galaxy-wide mode even a second, unlocated match makes the name ambiguous.
	let rows: Vec<Value> = sqlx::query_scalar(
		"SELECT COALESCE(data->'coords', 'null'::jsonb)
		FROM edda_galaxy.entity WHERE world=$1 AND kind='system' AND data->>'name'=$2
		AND ($3::text IS NULL OR key=$3) AND ($4 OR data ? 'coords') LIMIT 2",
	)
	.bind(world)
	.bind(name)
	.bind(address)
	.bind(matches!(s, Scope::All { .. }))
	.fetch_all(db)
	.await?;
	Ok(s.decide_stored(&rows))
}
/// Each call opens a fresh transaction. Canonical evidence dedupes replay.
pub async fn write_eddn(
	db: &mut sqlx::PgConnection,
	scope: &Scope,
	value: &Value,
	source: &str,
) -> Result<edda_galaxy::IngestReport> {
	let value = &scope.admitted(value)?;
	let mut retries = 0;
	loop {
		match edda_galaxy::ingest_eddn(db, value, source).await {
			Ok(report) => return Ok(report),
			Err(error) => {
				let Some(delay) = crate::db_retry::backoff(&error, retries) else {
					return Err(error);
				};
				tokio::time::sleep(delay).await;
				retries += 1;
			}
		}
	}
}

pub async fn ingest(
	db: &mut sqlx::PgConnection,
	s: &Scope,
	v: &Value,
	source: &str,
) -> Result<Value> {
	if let Some(classification) = not_projected(v) {
		let schema = v["$schemaRef"].as_str().unwrap_or("").trim_end_matches('#');
		return Ok(
			json!({"scope":"not_projected","classification":classification.as_str(),"schema":schema}),
		);
	}
	match eddn_decision(db, s, v).await? {
		Decision::Selected => {
			Ok(json!({"scope":"selected","report":write_eddn(db,s,v,source).await?}))
		}
		Decision::Outside => {
			Ok(json!({"scope":"outside","classification":"ignored_outside_scope"}))
		}
		Decision::Deferred => Ok(
			json!({"scope":"deferred","classification":"deferred_unlocated_or_ambiguous","retention":"held in the raw queue; replay once the system is stored"}),
		),
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn scope_files_and_hashes() -> Result<()> {
		let root = tempfile::tempdir()?;
		let path = root.path().join("scope.json");
		let box_json = r#"{"center_ly":[0.0,1.0,2.0],"half_extent_ly":500.0}"#;
		let all_json = r#"{"all":true}"#;
		std::fs::write(&path, box_json)?;
		let boxed = Scope::load(root.path())?;
		assert_eq!(serde_json::to_string(&boxed)?, box_json);
		assert_eq!(
			boxed.id(),
			"3fd0e93f7fa78679562a31b813a8066a6f4be792c07cb157997b93d614913805"
		);
		std::fs::write(&path, all_json)?;
		let all = Scope::load(root.path())?;
		assert_eq!(all, Scope::All { all: true });
		assert_eq!(serde_json::to_string(&all)?, all_json);
		assert_ne!(boxed.id(), all.id());

		for invalid in [
			r"{}",
			r#"{"all":false}"#,
			r#"{"all":"true"}"#,
			r#"{"all":true,"center_ly":[0,0,0],"half_extent_ly":500}"#,
			r#"{"all":false,"center_ly":[0,0,0],"half_extent_ly":500}"#,
			r#"{"all":null,"center_ly":[0,0,0],"half_extent_ly":500}"#,
			r#"{"all":true,"center_ly":null}"#,
			r#"{"center_ly":[0,0,0]}"#,
			r#"{"center_ly":[0,0],"half_extent_ly":500}"#,
			r#"{"center_ly":[0,0,0],"half_extent_ly":501}"#,
			r#"{"center_ly":[0,0,0],"half_extent_ly":0}"#,
		] {
			std::fs::write(&path, invalid)?;
			assert!(Scope::load(root.path()).is_err(), "accepted {invalid}");
		}
		assert!(
			Scope::Box {
				center_ly: [0., f64::INFINITY, 0.],
				half_extent_ly: 1.,
			}
			.validate()
			.is_err()
		);
		Ok(())
	}
	#[test]
	fn box_boundaries_and_missing() {
		let s = Scope::Box {
			center_ly: [0., 1., 2.],
			half_extent_ly: 500.,
		};
		assert_eq!(s.decide(&json!([500., 501., 502.])), Decision::Selected);
		assert_eq!(
			s.decide(&json!({"x":500.1,"y":1.,"z":2.})),
			Decision::Outside
		);
		assert_eq!(s.decide(&json!({"x":1})), Decision::Deferred);
		assert_eq!(s.decide(&Value::Null), Decision::Deferred);
	}
	#[test]
	fn galaxy_wide_spansh_requires_identity_and_coordinates() {
		let s = Scope::All { all: true };
		let mut system = json!({"id64":u64::MAX,"name":"Distant","coords":{"x":60000,"y":0,"z":0}});
		assert_eq!(s.spansh_decision(&system), Decision::Selected);
		for (key, invalid) in [
			("id64", Value::Null),
			("id64", json!(-1)),
			("name", json!("")),
			("coords", Value::Null),
			("coords", json!([60000, 0, 0, 1])),
		] {
			let original = std::mem::replace(&mut system[key], invalid);
			assert_eq!(s.spansh_decision(&system), Decision::Deferred);
			system[key] = original;
		}
	}
	#[test]
	fn galaxy_wide_eddn_requires_reported_or_unambiguous_stored_location() {
		let s = Scope::All { all: true };
		let distant = json!([60000, 0, 0]);
		let mut journal = json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
			"message":{"StarSystem":"Distant","SystemAddress":u64::MAX,"StarPos":distant},
		});
		assert!(matches!(
			eddn_location(&s, &journal),
			EddnLocation::Decided(Decision::Selected)
		));
		journal["message"]["SystemAddress"] = Value::Null;
		assert!(matches!(
			eddn_location(&s, &journal),
			EddnLocation::Decided(Decision::Deferred)
		));

		let mut commodity = json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/commodity/3",
			"message":{"systemName":"Distant","marketId":1},
		});
		assert!(matches!(
			eddn_location(&s, &commodity),
			EddnLocation::Lookup {
				name: "Distant",
				address: None
			}
		));
		assert_eq!(
			s.decide_stored(std::slice::from_ref(&distant)),
			Decision::Selected
		);
		assert_eq!(s.decide_stored(&[]), Decision::Deferred);
		assert_eq!(s.decide_stored(&[Value::Null]), Decision::Deferred);
		assert_eq!(s.decide_stored(&[distant, Value::Null]), Decision::Deferred);
		commodity["message"]["SystemAddress"] = json!([]);
		assert!(matches!(
			eddn_location(&s, &commodity),
			EddnLocation::Decided(Decision::Deferred)
		));
	}
	fn envelope(schema: &str, message: &Value) -> Value {
		json!({
			"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}"),
			"header":{"gameversion":"4.0.0.0"},
			"message":message
		})
	}
	fn route(hops: &Value) -> Value {
		envelope(
			"navroute/1",
			&json!({"event":"NavRoute","timestamp":"2026-10-01T00:00:00Z","Route":hops}),
		)
	}
	fn hop(address: u64, x: f64) -> Value {
		json!({"StarSystem":format!("Hop {address}"),"SystemAddress":address,"StarPos":[x,0.0,0.0],"StarClass":"K"})
	}
	fn docking(market: u64) -> Value {
		envelope(
			"dockinggranted/1",
			&json!({"event":"DockingGranted","timestamp":"2026-10-02T00:00:00Z","MarketID":market,
				"StationName":"Renamed","StationType":"Outpost","LandingPad":3}),
		)
	}
	fn stock(schema: &str, system: &str) -> Value {
		envelope(
			schema,
			&json!({"timestamp":"2026-10-02T00:00:00Z","systemName":system,"stationName":"Port",
				"marketId":21,"modules":["Hpt_A"],"ships":["Adder"]}),
		)
	}
	fn materials(market: u64) -> Value {
		envelope(
			"fcmaterials_journal/1",
			&json!({"event":"FCMaterials","timestamp":"2026-10-02T00:00:00Z","MarketID":market,
				"CarrierID":"AAA-00A","CarrierName":"Display","Items":[]}),
		)
	}
	fn small_box() -> Scope {
		Scope::Box {
			center_ly: [0.; 3],
			half_extent_ly: 10.,
		}
	}
	#[test]
	fn routes_are_admitted_hop_by_hop() -> Result<()> {
		let all = Scope::All { all: true };
		let unlocated = json!({"StarSystem":"Hop 3","SystemAddress":3});
		for (hops, wide, boxed) in [
			(json!([]), Decision::Selected, Decision::Selected),
			(
				json!([hop(1, 0.), hop(2, 50.)]),
				Decision::Selected,
				Decision::Selected,
			),
			(json!([hop(2, 50.)]), Decision::Selected, Decision::Outside),
			(json!([unlocated]), Decision::Deferred, Decision::Deferred),
			(Value::Null, Decision::Deferred, Decision::Deferred),
		] {
			let message = json!({"Route":hops});
			assert_eq!(all.route_decision(&message), wide, "{hops}");
			assert_eq!(small_box().route_decision(&message), boxed, "{hops}");
		}
		let mixed = route(&json!([hop(1, 0.), hop(2, 50.), unlocated]));
		let kept =
			|s: &Scope| -> Result<Value> { Ok(s.admitted(&mixed)?["message"]["Route"].clone()) };
		assert_eq!(kept(&all)?, json!([hop(1, 0.), hop(2, 50.)]));
		assert_eq!(kept(&small_box())?, json!([hop(1, 0.)]));
		assert!(matches!(
			small_box().admitted(&docking(1))?,
			Cow::Borrowed(_)
		));
		// The scope must not hide an impossible hop by removing it.
		let mut nested = route(&json!([hop(1, 0.), hop(2, 50.)]));
		nested["message"]["Route"][1]["Extra"] = serde_json::from_str("1e300")?;
		for refused in [route(&json!([hop(1, 0.), hop(2, 1e7)])), nested] {
			for scope in [&all, &small_box()] {
				let error = scope.admitted(&refused).expect_err("impossible hop");
				assert!(error.is::<edda_galaxy::Implausible>(), "{error}");
			}
		}
		let organic = envelope(
			"scanorganic/1",
			&json!({"event":"ScanOrganic","StarSystem":"Hop 1","SystemAddress":1,"StarPos":[0,0,0]}),
		);
		let others = [docking(1), materials(1), stock("shipyard/2", "Hop 1")];
		for message in others.iter().chain([&mixed, &organic]) {
			assert_eq!(eddn_own_decision(&all, message), None);
		}
		Ok(())
	}
	#[tokio::test]
	#[ignore = "explicit isolated PostgreSQL route and docking admission proof"]
	async fn route_and_docking_admission() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		for scope in [small_box(), Scope::All { all: true }] {
			let wide = scope == Scope::All { all: true };
			let mut db = pg.create_database().await?.connect().await?;
			edda_galaxy::migrate(&mut db).await?;
			let empty = ingest(&mut db, &scope, &route(&json!([])), "eddn").await?;
			assert_eq!(empty["scope"], "selected");
			let impossible = route(&json!([hop(1, 0.), hop(2, 1e7)]));
			let error = ingest(&mut db, &scope, &impossible, "eddn").await;
			assert!(error.is_err_and(|error| error.is::<edda_galaxy::Implausible>()));
			let written: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.entity")
				.fetch_one(&mut db)
				.await?;
			assert_eq!(written, 0, "the plausible hop is refused too");
			let mixed = route(&json!([hop(1, 0.), hop(2, 50.)]));
			let report = ingest(&mut db, &scope, &mixed, "eddn").await?;
			assert_eq!(report["report"]["classification"], "applied");
			let keys: Vec<String> =
				sqlx::query_scalar("SELECT key FROM edda_galaxy.entity ORDER BY key")
					.fetch_all(&mut db)
					.await?;
			assert_eq!(keys, if wide { vec!["1", "2"] } else { vec!["1"] });

			let unknown = ingest(&mut db, &scope, &docking(9), "eddn").await?;
			assert_eq!(unknown["classification"], "deferred_unlocated_or_ambiguous");
			for market in [json!(9), json!(null)] {
				let mut unknown = materials(9);
				unknown["message"]["MarketID"] = market;
				let report = ingest(&mut db, &scope, &unknown, "eddn").await?;
				assert_eq!(report["scope"], "deferred");
			}
			// One station by address, one by name only, one outside the box, and
			// one whose system is not stored.
			for (key, position) in [
				("11", json!({"system":"Hop 1","systemAddress":"1"})),
				("12", json!({"system":"Hop 1"})),
				("13", json!({"system":"Away","systemAddress":"5"})),
				("14", json!({"system":"Missing"})),
			] {
				sqlx::query(
					"INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance)
					 VALUES('live','station',$1,$2,'{\"v\":[[\"2026-01-01T00:00:00.000000000Z\",\"h\",\"s\"]],\"x\":{}}')",
				)
				.bind(key)
				.bind(json!({"name":"Port","position":position}))
				.execute(&mut db)
				.await?;
			}
			sqlx::query(
				"INSERT INTO edda_galaxy.entity(world,kind,key,data)
				 VALUES('live','system','5','{\"name\":\"Away\",\"coords\":[50,0,0]}')",
			)
			.execute(&mut db)
			.await?;
			for (market, boxed) in [
				(11, "selected"),
				(12, "selected"),
				(13, "outside"),
				(14, "deferred"),
			] {
				let report = ingest(&mut db, &scope, &docking(market), "eddn").await?;
				let expected = if wide { "selected" } else { boxed };
				assert_eq!(report["scope"], expected, "{market} {report}");
				let name: String =
					sqlx::query_scalar("SELECT data->>'name' FROM edda_galaxy.entity WHERE key=$1")
						.bind(market.to_string())
						.fetch_one(&mut db)
						.await?;
				assert_eq!(name == "Renamed", expected == "selected", "{market}");
				// Carrier materials follow the stored position in the same way.
				let report = ingest(&mut db, &scope, &materials(market), "eddn").await?;
				assert_eq!(report["scope"], expected, "{market} {report}");
				let lists: i64 = sqlx::query_scalar(
					"SELECT count(*) FROM edda_galaxy.station_stock WHERE market_id=$1",
				)
				.bind(market.to_string())
				.fetch_one(&mut db)
				.await?;
				assert_eq!(lists, if expected == "selected" { 2 } else { 0 });
			}
		}
		pg.stop().await?;
		Ok(())
	}
	#[tokio::test]
	#[ignore = "explicit isolated PostgreSQL station stock admission proof"]
	async fn station_stock_is_located_by_its_system_like_commodities() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		for scope in [small_box(), Scope::All { all: true }] {
			let wide = scope == Scope::All { all: true };
			let mut db = pg.create_database().await?.connect().await?;
			edda_galaxy::migrate(&mut db).await?;
			sqlx::query(
				"INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES
				 ('live','system','1','{\"name\":\"Near\",\"coords\":[1,0,0]}'),
				 ('live','system','2','{\"name\":\"Away\",\"coords\":[50,0,0]}'),
				 ('live','system','3','{\"name\":\"Twin\",\"coords\":[2,0,0]}'),
				 ('live','system','4','{\"name\":\"Twin\",\"coords\":[3,0,0]}')",
			)
			.execute(&mut db)
			.await?;
			for schema in ["outfitting/2", "outfitting/3", "shipyard/2"] {
				for (system, boxed) in [
					("Near", "selected"),
					("Away", "outside"),
					("Twin", "deferred"),
					("Unknown", "deferred"),
				] {
					let mut tx = sqlx::Connection::begin(&mut db).await?;
					let message = stock(schema, system);
					let report = ingest(&mut tx, &scope, &message, "eddn").await?;
					let expected = if wide && system == "Away" {
						"selected"
					} else {
						boxed
					};
					assert_eq!(report["scope"], expected, "{schema} {system} {report}");
					let written: (i64, i64) = sqlx::query_as(
						"SELECT (SELECT count(*) FROM edda_galaxy.station_stock),
							(SELECT count(*) FROM edda_galaxy.entity WHERE kind='station')",
					)
					.fetch_one(&mut *tx)
					.await?;
					let rows = i64::from(expected == "selected");
					assert_eq!(written, (rows, rows), "{schema} {system}");
					tx.rollback().await?;
				}
				let mut unmarked = stock(schema, "Near");
				unmarked["message"]["marketId"] = Value::Null;
				if wide {
					let report = ingest(&mut db, &scope, &unmarked, "eddn").await?;
					assert_eq!(report["scope"], "deferred");
				}
			}
		}
		pg.stop().await?;
		Ok(())
	}
}
