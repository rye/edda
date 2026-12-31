#![allow(dead_code, reason = "each test uses part of this module")]
use anyhow::{Context, Result};
use edd_domain::PositionLy;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use std::{fs, path::PathBuf};

pub(crate) struct Extract(pub PathBuf);
impl Extract {
	pub(crate) fn new(bodies: Value, label: &str) -> Result<Self> {
		Self::for_system(
			u64::MAX,
			"Synthetic Public",
			PositionLy {
				x: 0.0,
				y: -1.0,
				z: 0.0,
			},
			bodies,
			label,
		)
	}
	pub(crate) fn for_system(
		address: u64,
		name: &str,
		position: PositionLy,
		bodies: Value,
		label: &str,
	) -> Result<Self> {
		let mut system = json!({
			"system_address":address.to_string(),
			"name":name,
			"position_ly":position,
			"bodies":null,
			"observed_at":null,
			"provider":"edsm"
		});
		system["bodies"] = bodies;
		Self::from_system(system, label)
	}
	pub(crate) fn from_system(system: Value, label: &str) -> Result<Self> {
		Self::from_systems(&[system], label)
	}
	pub(crate) fn from_systems(systems: &[Value], label: &str) -> Result<Self> {
		let path =
			std::env::temp_dir().join(format!("edd-catalog-fixture-{}", uuid::Uuid::new_v4()));
		fs::create_dir(&path)?;
		let mut raw = Vec::new();
		let mut count = 0;
		for system in systems {
			let row = json!({"distance_ly":0,"system":system});
			raw.extend_from_slice(&serde_json::to_vec(&row)?);
			raw.push(b'\n');
			count += system["bodies"].as_array().map_or(0, Vec::len);
		}
		fs::write(path.join("systems.jsonl"), &raw)?;
		let manifest = json!({
			"format_version":2,
			"source":"edsm",
			"source_sha256":format!("{:x}",Sha256::digest(label.as_bytes())),
			"output_sha256":format!("{:x}",Sha256::digest(&raw)),
			"source_scan_complete":true,
			"systems_selected":systems.len(),
			"bodies_selected":count,
			"coverage":{"status":"partial"}
		});
		fs::write(path.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
		Ok(Self(path))
	}
}
impl Drop for Extract {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}
pub(crate) fn body(id: u64, name: &str, parents: Value, materials: Value) -> Value {
	let mut body = json!({
		"game_body_id":id,
		"body_address":null,
		"name":name,
		"body_type":"Planet",
		"sub_type":"Rocky body",
		"landable":true,
		"arrival_distance_ls":1,
		"surface_temperature_k":100,
		"parents":null,
		"material_percent":null,
		"observed_at":"2026-01-01T00:00:00Z"
	});
	body["parents"] = parents;
	body["material_percent"] = materials;
	body
}
pub(crate) async fn counts(db: &mut PgConnection) -> Result<(i64, i64)> {
	let row = sqlx::query(
		"SELECT (SELECT count(*) FROM edda_catalog.source_artifact) AS artifacts,(SELECT \
		count(*) FROM edda_catalog.body_observation) AS observations",
	)
	.fetch_one(db)
	.await?;
	Ok((
		row.try_get("artifacts").context("artifact count missing")?,
		row.try_get("observations")
			.context("observation count missing")?,
	))
}
