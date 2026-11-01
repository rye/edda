//! Canonical detail interfaces. Unsupported units stay source-specific extensions.
use crate::{SystemAddress, SystemKey};
use anyhow::{Result, ensure};
use chrono::DateTime;
use edda_domain::{MaterialPercent, TemperatureK};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One field's supporting source; receipt/import clocks are intentionally absent
/// from winner ordering. Original timestamp syntax is preserved independently.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Support {
	pub source: String,
	pub source_schema: String,
	pub transformation: String,
	pub artifact_sha256: String,
	pub record_sha256: String,
	pub source_path: String,
	pub original_timestamp: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact<T> {
	pub value: T,
	/// RFC3339 instant; None is unknown, never receipt time or an invented epoch.
	pub observed_at: Option<String>,
	pub support: BTreeSet<Support>,
}
impl<T> Fact<T> {
	pub fn validate(&self) -> Result<()> {
		ensure!(
			!self.support.is_empty(),
			"fact requires supporting provenance"
		);
		ensure!(
			self.support.len() <= 256,
			"fact provenance cap exceeded; defer observation"
		);
		if let Some(t) = &self.observed_at {
			DateTime::parse_from_rfc3339(t)?;
		}
		for source in &self.support {
			ensure!(
				!source.source.is_empty()
					&& !source.source_schema.is_empty()
					&& !source.transformation.is_empty()
					&& source.source_path.starts_with('/'),
				"missing source identity"
			);
			for digest in [&source.artifact_sha256, &source.record_sha256] {
				ensure!(
					digest.len() == 64
						&& digest
							.bytes()
							.all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v)),
					"invalid source digest"
				);
			}
		}
		Ok(())
	}
}

/// Each owning domain record has its own focused extension column. Keys are
/// source namespaces, then original source field names; values retain stamps.
pub type Extensions = BTreeMap<String, BTreeMap<String, Fact<Value>>>;

pub fn validate_extensions(extensions: &Extensions) -> Result<()> {
	for (namespace, fields) in extensions {
		ensure!(!namespace.is_empty(), "missing extension source namespace");
		for (key, value) in fields {
			value.validate()?;
			check_market_content(key, &value.value, 0)?;
		}
	}
	Ok(())
}

/// Conservative structural guard, not a claim to recognize every future schema.
/// Recognized snapshots must already have been extracted by the source adapter.
/// Suspicious unrecognized content defers the whole source record; it is never
/// silently discarded or retained in a detail extension.
fn check_market_content(key: &str, value: &Value, depth: usize) -> Result<()> {
	ensure!(depth <= 128, "extension nesting exceeds limit");
	let normalized: String = key
		.chars()
		.filter(char::is_ascii_alphanumeric)
		.flat_map(char::to_lowercase)
		.collect();
	ensure!(
		!normalized.contains("market")
			&& ![
				"commodities",
				"commodity",
				"stock",
				"supply",
				"demand",
				"inventory",
				"shipyard",
				"outfitting",
				"ships",
				"modules",
				"items"
			]
			.contains(&normalized.as_str()),
		"market-like extension requires separate lifecycle or record deferral"
	);
	match value {
		Value::String(text) if text.trim_start().starts_with(['{', '[']) => {
			if let Ok(decoded) = serde_json::from_str::<Value>(text) {
				check_market_content("", &decoded, depth + 1)?;
			}
		}
		Value::Object(object) => {
			for (key, value) in object {
				check_market_content(key, value, depth + 1)?;
			}
		}
		Value::Array(array) => {
			for value in array {
				check_market_content("", value, depth + 1)?;
			}
		}
		_ => {}
	}
	Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(
	tag = "kind",
	content = "id",
	rename_all = "snake_case",
	deny_unknown_fields
)]
pub enum BodyIdentity {
	GameBodyId(SystemAddress),
	BodyAddress(SystemAddress),
}

/// A source parent chain may refer to an unobserved ancestor. Resolution into
/// internal body foreign keys is separate and must never invent that ancestor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParentRef {
	pub source_kind: String,
	pub game_body_id: SystemAddress,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemMetadata {
	/// Explicit source classification only; do not derive from a body name/ID.
	pub primary_star_class: Option<Fact<String>>,
	pub population: Option<Fact<u64>>,
	pub allegiance: Option<Fact<String>>,
	pub government: Option<Fact<String>>,
	pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyDetail {
	pub identity: BodyIdentity,
	pub body_address: Option<SystemAddress>,
	pub name: Option<Fact<String>>,
	pub body_type: Option<Fact<String>>,
	pub sub_type: Option<Fact<String>>,
	pub main_star: Option<Fact<bool>>,
	pub spectral_class: Option<Fact<String>>,
	pub landable: Option<Fact<bool>>,
	pub temperature_k: Option<Fact<TemperatureK>>,
	pub materials_percent: Option<Fact<BTreeMap<String, MaterialPercent>>>,
	pub parents: Option<Fact<Vec<ParentRef>>>,
	pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationDetail {
	/// Stable market identity only, never inventory or snapshot copies.
	pub market_id: SystemAddress,
	pub parent_body: Option<BodyIdentity>,
	pub name: Option<Fact<String>>,
	pub station_type: Option<Fact<String>>,
	pub carrier_docking_access: Option<Fact<String>>,
	pub services: Option<Fact<Vec<String>>>,
	pub extensions: Extensions,
}

/// A complete retained canonical aggregate, not a claim of a complete survey.
/// Unpacked tables must preserve every record/fact in this aggregate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemDetails {
	pub key: SystemKey,
	pub metadata: SystemMetadata,
	pub bodies: Vec<BodyDetail>,
	pub stations: Vec<StationDetail>,
}
impl SystemDetails {
	pub fn validate(&self) -> Result<()> {
		validate_extensions(&self.metadata.extensions)?;
		if let Some(v) = &self.metadata.primary_star_class {
			v.validate()?;
		}
		if let Some(v) = &self.metadata.population {
			v.validate()?;
		}
		if let Some(v) = &self.metadata.allegiance {
			v.validate()?;
		}
		if let Some(v) = &self.metadata.government {
			v.validate()?;
		}
		let mut identities = BTreeSet::new();
		let mut body_addresses = BTreeSet::new();
		for body in &self.bodies {
			ensure!(
				identities.insert(&body.identity),
				"duplicate canonical body"
			);
			if let BodyIdentity::BodyAddress(address) = body.identity {
				ensure!(
					body.body_address == Some(address),
					"fallback body address mismatch"
				);
			}
			if let Some(address) = body.body_address {
				ensure!(body_addresses.insert(address), "duplicate body address");
			}
			validate_extensions(&body.extensions)?;
			if let Some(v) = &body.name {
				v.validate()?;
			}
			if let Some(v) = &body.body_type {
				v.validate()?;
			}
			if let Some(v) = &body.sub_type {
				v.validate()?;
			}
			if let Some(v) = &body.main_star {
				v.validate()?;
			}
			if let Some(v) = &body.spectral_class {
				v.validate()?;
			}
			if let Some(v) = &body.landable {
				v.validate()?;
			}
			if let Some(v) = &body.temperature_k {
				v.validate()?;
			}
			if let Some(v) = &body.materials_percent {
				v.validate()?;
			}
			if let Some(v) = &body.parents {
				v.validate()?;
			}
		}
		let mut stations = BTreeSet::new();
		for station in &self.stations {
			ensure!(
				stations.insert(station.market_id),
				"duplicate canonical station"
			);
			if let Some(parent) = &station.parent_body {
				ensure!(
					identities.contains(parent),
					"station parent body not retained"
				);
			}
			validate_extensions(&station.extensions)?;
			if let Some(v) = &station.name {
				v.validate()?;
			}
			if let Some(v) = &station.station_type {
				v.validate()?;
			}
			if let Some(v) = &station.carrier_docking_access {
				v.validate()?;
			}
			if let Some(v) = &station.services {
				v.validate()?;
			}
		}
		Ok(())
	}
}
