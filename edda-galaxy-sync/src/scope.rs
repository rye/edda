use anyhow::{Result, ensure};
use edda_eddn::outcomes::Classification;
use edda_galaxy::EddnSupport;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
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
		let commodity = v["$schemaRef"]
			.as_str()
			.is_some_and(|s| s.trim_end_matches('#') == "https://eddn.edcd.io/schemas/commodity/3");
		let valid_id = if commodity {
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
/// on the stored systems.
pub fn eddn_own_decision(s: &Scope, v: &Value) -> Option<Decision> {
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
	let (name, address) = match eddn_location(s, v) {
		EddnLocation::Decided(decision) => return Ok(decision),
		EddnLocation::Lookup { name, address } => (name, address),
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
	value: &Value,
	source: &str,
) -> Result<edda_galaxy::IngestReport> {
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
			Ok(json!({"scope":"selected","report":write_eddn(db,v,source).await?}))
		}
		Decision::Outside => {
			Ok(json!({"scope":"outside","classification":"ignored_outside_scope"}))
		}
		Decision::Deferred => Ok(
			json!({"scope":"deferred","classification":"deferred_unlocated_or_ambiguous","retention":"held in the raw queue; replay after baseline with worker --replay-from"}),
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
}
