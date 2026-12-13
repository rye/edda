//! Canonical detail interfaces. Unsupported units stay source-specific extensions.
use crate::{SystemAddress, SystemKey};
use anyhow::{Result, ensure};
use chrono::{DateTime, Datelike, Timelike};
use edda_domain::{MaterialPercent, TemperatureK};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// One field's supporting source; receipt/import clocks are intentionally absent
/// from winner ordering. Original timestamp syntax is preserved independently.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Support {
	pub source: String,
	pub source_schema: String,
	pub transformation: String,
	pub artifact_sha256: Option<String>,
	pub record_sha256: String,
	pub record_digest_scope: RecordDigestScope,
	pub source_path: String,
	pub original_timestamp: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordDigestScope {
	RawRecordBytes,
	CanonicalSourceJson,
	LegacyObservation,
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
	/// # Errors
	/// Returns an error if a support record has invalid source identity, digests, or provenance.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			!self.support.is_empty(),
			"fact requires supporting provenance"
		);
		ensure!(
			self.support.len() <= 256,
			"fact provenance cap exceeded; defer observation"
		);
		normalized_time(self.observed_at.as_deref())?;
		for source in &self.support {
			ensure!(
				!source.source.is_empty()
					&& !source.source_schema.is_empty()
					&& !source.transformation.is_empty()
					&& (source.source_path.is_empty() || source.source_path.starts_with('/')),
				"missing source identity"
			);
			for digest in source
				.artifact_sha256
				.iter()
				.chain(std::iter::once(&source.record_sha256))
			{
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
pub type Extensions = BTreeMap<String, BTreeMap<String, Extension>>;

/// Unknown objects may be partial patches. Keep their stamped observations
/// instead of inventing replacement/deletion semantics for unknown members.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extension {
	pub observations: Vec<Fact<Value>>,
}
impl From<Fact<Value>> for Extension {
	fn from(value: Fact<Value>) -> Self {
		Self {
			observations: vec![value],
		}
	}
}
impl Extension {
	/// Compatibility presentation of unknown partial patches. Original stamped
	/// observations remain the authority; this view never refreshes their clocks.
	///
	/// # Errors
	/// Returns an error if the observation count, evidence, timestamp, or serialized value is invalid.
	pub fn reported_value(&self) -> Result<Value> {
		fn apply(current: &mut Value, patch: &Value) {
			if patch.is_null() {
				return;
			}
			if let Value::Object(fields) = patch {
				if !current.is_object() {
					*current = Value::Object(serde_json::Map::default());
				}
				for (key, value) in fields {
					if !value.is_null() {
						apply(
							current
								.as_object_mut()
								.unwrap()
								.entry(key.clone())
								.or_insert(Value::Null),
							value,
						);
					}
				}
			} else {
				*current = patch.clone();
			}
		}
		ensure!(
			(1..=256).contains(&self.observations.len()),
			"invalid extension observation count"
		);
		let mut ordered = Vec::with_capacity(self.observations.len());
		for fact in &self.observations {
			fact.validate()?;
			ordered.push((
				(
					normalized_time(fact.observed_at.as_deref())?,
					semantic_hash(&fact.value)?,
				),
				&fact.value,
			));
		}
		ordered.sort_by(|a, b| a.0.cmp(&b.0));
		let mut current = Value::Null;
		for (_, patch) in ordered {
			apply(&mut current, patch);
		}
		Ok(current)
	}
	/// # Errors
	/// Returns an error if the incoming value is invalid or observation ranks cannot be compared.
	pub fn observe(&mut self, incoming: Fact<Value>) -> Result<()> {
		incoming.validate()?;
		let mut next = self.clone();
		let time = normalized_time(incoming.observed_at.as_deref())?;
		let digest = semantic_hash(&incoming.value)?;
		let mut found = false;
		for fact in &mut next.observations {
			if normalized_time(fact.observed_at.as_deref())? == time
				&& semantic_hash(&fact.value)? == digest
			{
				fact.support.extend(incoming.support.clone());
				fact.observed_at.clone_from(&time);
				fact.validate()?;
				found = true;
				break;
			}
		}
		if !found {
			let mut incoming = incoming;
			incoming.observed_at = time;
			next.observations.push(incoming);
		}
		ensure!(
			(1..=256).contains(&next.observations.len()),
			"extension observation cap exceeded; defer source record"
		);
		// Canonical observation ordering is independent of arrival order.
		let mut ordered = Vec::with_capacity(next.observations.len());
		for mut fact in next.observations {
			fact.observed_at = normalized_time(fact.observed_at.as_deref())?;
			ordered.push((
				(fact.observed_at.clone(), semantic_hash(&fact.value)?),
				fact,
			));
		}
		ordered.sort_by(|a, b| a.0.cmp(&b.0));
		self.observations = ordered.into_iter().map(|(_, v)| v).collect();
		Ok(())
	}
}

/// # Errors
/// Returns an error if a supplied timestamp cannot be parsed.
pub fn normalized_time(time: Option<&str>) -> Result<Option<String>> {
	time.map(|time| {
		if let Some((_, fraction)) = time.split_once('.') {
			ensure!(
				fraction.bytes().take_while(u8::is_ascii_digit).count() <= 9,
				"unsupported timestamp precision; preserve source and defer"
			);
		}
		let parsed = DateTime::parse_from_rfc3339(time)?.with_timezone(&chrono::Utc);
		ensure!(
			(1..=9999).contains(&parsed.year()),
			"unsupported timestamp year; preserve source and defer"
		);
		ensure!(
			parsed.nanosecond() < 1_000_000_000,
			"unsupported leap-second timestamp; preserve source and defer"
		);
		Ok(parsed.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true))
	})
	.transpose()
}

/// Matches the existing retained-state recursive object-key sort and SHA-256
/// rule. Array order and unknown numeric representations remain meaningful.
///
/// # Errors
/// Returns an error if the input cannot be serialized as JSON.
pub fn semantic_hash(value: &impl Serialize) -> Result<String> {
	fn ordered(value: Value) -> Value {
		match value {
			Value::Object(object) => Value::Object(
				object
					.into_iter()
					.map(|(k, v)| (k, ordered(v)))
					.collect::<BTreeMap<_, _>>()
					.into_iter()
					.collect(),
			),
			Value::Array(array) => Value::Array(array.into_iter().map(ordered).collect()),
			v => v,
		}
	}
	Ok(format!(
		"{:x}",
		Sha256::digest(serde_json::to_vec(&ordered(serde_json::to_value(value)?))?)
	))
}

/// Compare the incoming observation with the current observation. Callers must
/// first pin identity/world/kind; this is only the shared time/hash ordering.
/// Unknown time ranks below known time. Equal rank retains supporting witnesses.
///
/// # Errors
/// Returns an error if either supplied timestamp cannot be parsed.
pub fn compare_observation_rank(
	current_time: Option<&str>,
	current_digest: &str,
	incoming_time: Option<&str>,
	incoming_digest: &str,
) -> Result<std::cmp::Ordering> {
	for digest in [current_digest, incoming_digest] {
		ensure!(
			digest.len() == 64
				&& digest
					.bytes()
					.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
			"invalid observation digest"
		);
	}
	Ok((normalized_time(incoming_time)?, incoming_digest)
		.cmp(&(normalized_time(current_time)?, current_digest)))
}

impl<T: Serialize + Clone> Fact<T> {
	/// Retain support for the winning (normalized instant, value hash) only.
	/// A newer observation replaces older support even when its value is equal;
	/// union across different instants would depend on intervening conflicts.
	/// Equal-rank witnesses union atomically; overflow defers the observation.
	///
	/// # Errors
	/// Returns an error if a fact or its supporting records cannot be validated or ranked.
	pub fn reconcile(&mut self, incoming: &Self) -> Result<()> {
		self.validate()?;
		incoming.validate()?;
		if serde_json::to_value(&incoming.value)?.is_null() {
			return Ok(());
		}
		let current_hash = semantic_hash(&self.value)?;
		let incoming_hash = semantic_hash(&incoming.value)?;
		let rank = compare_observation_rank(
			self.observed_at.as_deref(),
			&current_hash,
			incoming.observed_at.as_deref(),
			&incoming_hash,
		)?;
		let mut next = if rank.is_gt() {
			incoming.clone()
		} else {
			self.clone()
		};
		if rank.is_eq() {
			next.support.extend(self.support.clone());
			next.support.extend(incoming.support.clone());
		}
		next.observed_at = normalized_time(next.observed_at.as_deref())?;
		next.validate()?;
		*self = next;
		Ok(())
	}
}

/// # Errors
/// Returns an error if extension keys, observations, or encoded size violate the extension
/// contract.
pub fn validate_extensions(extensions: &Extensions) -> Result<()> {
	for (namespace, fields) in extensions {
		ensure!(!namespace.is_empty(), "missing extension source namespace");
		for (key, extension) in fields {
			ensure!(
				(1..=256).contains(&extension.observations.len()),
				"invalid extension observation count"
			);
			for value in &extension.observations {
				value.validate()?;
				check_market_content(key, &value.value, 0)?;
			}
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
			let decoded = serde_json::from_str::<Value>(text).map_err(|e| {
				anyhow::anyhow!("encoded extension inspection failed; defer source record: {e}")
			})?;
			check_market_content("", &decoded, depth + 1)?;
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
	pub primary_star_class_ambiguous: bool,
	pub population: Option<Fact<u64>>,
	pub allegiance: Option<Fact<String>>,
	pub government: Option<Fact<String>>,
	pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyDetail {
	pub identity: BodyIdentity,
	pub identity_support: BTreeSet<Support>,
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
	pub identity_support: BTreeSet<Support>,
	pub parent_body: Option<Fact<BodyIdentity>>,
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
	/// Recompute only after merging retained member facts. Omitted bodies do not
	/// disappear, while an explicit conflicting main-star claim makes this derived
	/// projection unknown; all original body classifications remain retained.
	pub fn refresh_primary_star_class(&mut self) {
		let candidates: Vec<_> = self
			.bodies
			.iter()
			.filter(|body| body.main_star.as_ref().is_some_and(|fact| fact.value))
			.collect();
		self.metadata.primary_star_class_ambiguous = candidates.len() > 1
			|| candidates
				.iter()
				.any(|b| b.body_type.as_ref().is_some_and(|t| t.value != "Star"));
		self.metadata.primary_star_class =
			if candidates.len() == 1 && !self.metadata.primary_star_class_ambiguous {
				candidates[0].spectral_class.clone()
			} else {
				None
			};
	}
	/// # Errors
	/// Returns an error if system, body, station, or extension fields violate the detail contract.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			!self.metadata.primary_star_class_ambiguous
				|| self.metadata.primary_star_class.is_none(),
			"ambiguous primary classification must not claim a single class"
		);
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
		validate_tree(&self.bodies, &self.stations)?;
		crate::encoded_bytes(self, crate::MAX_SYSTEM_BYTES)?;
		Ok(())
	}
}

pub(crate) fn validate_tree(bodies: &[BodyDetail], stations: &[StationDetail]) -> Result<()> {
	let mut identities = BTreeSet::new();
	let mut body_addresses = BTreeSet::new();
	for body in bodies {
		Fact {
			value: (),
			observed_at: None,
			support: body.identity_support.clone(),
		}
		.validate()?;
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
	let mut station_ids = BTreeSet::new();
	for station in stations {
		Fact {
			value: (),
			observed_at: None,
			support: station.identity_support.clone(),
		}
		.validate()?;
		ensure!(
			station_ids.insert(station.market_id),
			"duplicate canonical station"
		);
		if let Some(parent) = &station.parent_body {
			parent.validate()?;
			ensure!(
				identities.contains(&parent.value),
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
