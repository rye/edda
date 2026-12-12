use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Scope {
	pub center_ly: [f64; 3],
	pub half_extent_ly: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decision {
	Selected,
	Outside,
	Deferred,
}
impl Scope {
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.center_ly.iter().all(|x| x.is_finite())
				&& self.half_extent_ly.is_finite()
				&& self.half_extent_ly > 0.
				&& self.half_extent_ly <= 500.,
			"scope requires finite coordinates and half extent 0..500 Ly"
		);
		Ok(())
	}
	pub fn load(root: &Path) -> Result<Self> {
		let s: Self = crate::storage::load(&root.join("scope.json"))?;
		s.validate()?;
		Ok(s)
	}
	pub fn id(&self) -> String {
		use sha2::{Digest, Sha256};
		format!("{:x}", Sha256::digest(serde_json::to_vec(self).unwrap()))
	}
	pub fn decide(&self, v: &Value) -> Decision {
		let Some(p) = coords(v) else {
			return Decision::Deferred;
		};
		if (0..3).all(|i| (p[i] - self.center_ly[i]).abs() <= self.half_extent_ly) {
			Decision::Selected
		} else {
			Decision::Outside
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
pub async fn eddn_decision(db: &mut sqlx::PgConnection, s: &Scope, v: &Value) -> Result<Decision> {
	let m = &v["message"];
	if m.get("StarPos").is_some_and(|p| !p.is_null()) {
		return Ok(s.decide(&m["StarPos"]));
	}
	let Ok(name) = edda_galaxy::eddn_system_name(v) else {
		return Ok(Decision::Deferred);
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
	let address = m.get("SystemAddress").and_then(|v| {
		v.as_str()
			.map(str::to_owned)
			.or_else(|| v.as_u64().map(|n| n.to_string()))
	});
	let rows:Vec<Value>=sqlx::query_scalar("SELECT data->'coords' FROM edda_galaxy.entity WHERE world=$1 AND kind='system' AND data->>'name'=$2 AND ($3::text IS NULL OR key=$3) AND data ? 'coords' LIMIT 2").bind(world).bind(name).bind(address).fetch_all(db).await?;
	Ok(if rows.len() == 1 {
		s.decide(&rows[0])
	} else {
		Decision::Deferred
	})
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
	let schema = v["$schemaRef"].as_str().unwrap_or("").trim_end_matches('#');
	if ![
		"commodity/3",
		"journal/1",
		"fssbodysignals/1",
		"fssallbodiesfound/1",
		"fssdiscoveryscan/1",
		"fsssignaldiscovered/1",
		"scanbarycentre/1",
		"codexentry/1",
		"approachsettlement/1",
		"navbeaconscan/1",
	]
	.iter()
	.any(|suffix| schema == format!("https://eddn.edcd.io/schemas/{suffix}"))
	{
		return Ok(
			json!({"scope":"not_projected","classification":"unsupported_schema","schema":schema}),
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
			json!({"scope":"deferred","classification":"deferred_unlocated_or_ambiguous","retention":"raw queue only until explicit cleanup; replay after baseline with worker --replay-from"}),
		),
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn box_boundaries_and_missing() {
		let s = Scope {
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
}
