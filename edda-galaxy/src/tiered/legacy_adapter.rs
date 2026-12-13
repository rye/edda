//! Retained-baseline adapter contract. No SQL, overlay reads or source mutation.
use super::*;
use crate::chunks::retained::{self, Reference, Retained};
use serde::{Serialize, de::DeserializeOwned};

pub(crate) const TRANSFORMATION: &str = "edda-legacy-canonical-v1/field-v1";
const NAMESPACE: &str = "legacy-baseline";

pub(crate) enum Adaptation {
	Ready(Box<Ready>),
	/// The legacy wrapper is a reconciled composite. This slice cannot assert an
	/// original snapshot boundary; preserve old authority and do not mark converted.
	DeferredCommerce(Reference),
}
#[derive(Clone)]
pub(crate) struct Ready {
	input: CanonicalInput,
	reference: Reference,
}
impl Ready {
	pub(crate) fn input(&self) -> &CanonicalInput {
		&self.input
	}
	pub(crate) fn reference(&self) -> &Reference {
		&self.reference
	}
}
struct Source<'a>(&'a Retained);
fn path(prefix: &str, field: &str) -> String {
	format!("{prefix}/{}", field.replace('~', "~0").replace('/', "~1"))
}
fn identity(value: &Value) -> Result<SystemAddress> {
	Ok(SystemAddress::new(value.as_u64().context(
		"legacy identity must be an unsigned JSON integer",
	)?))
}
fn decode<T: DeserializeOwned>(value: &Value) -> Result<T> {
	// Preserve arbitrary-precision source tokens across typed JSON boundaries.
	Ok(serde_json::from_slice(&serde_json::to_vec(value)?)?)
}
fn members<'a>(object: &'a Value, field: &str) -> Result<&'a [Value]> {
	if object[field].is_null() {
		Ok(&[])
	} else {
		object[field]
			.as_array()
			.map(Vec::as_slice)
			.context("legacy member list must be array")
	}
}
fn contains_commerce(value: &Value, depth: usize) -> Result<bool> {
	ensure!(depth <= 128, "legacy source nesting exceeds bound");
	match value {
		Value::Object(fields) => {
			for (key, value) in fields {
				if (["market", "shipyard", "outfitting"].contains(&key.as_str())
					&& !value.is_null())
					|| contains_commerce(value, depth + 1)?
				{
					return Ok(true);
				}
			}
		}
		Value::Array(values) => {
			for value in values {
				if contains_commerce(value, depth + 1)? {
					return Ok(true);
				}
			}
		}
		_ => {}
	}
	Ok(false)
}
impl Source<'_> {
	fn fact<T>(&self, prefix: &str, pointer: &str, field: &str, value: T) -> Result<Fact<T>> {
		let mut fact =
			retained::field(self.0, &path(prefix, field), &path(pointer, field), value)?.fact;
		fact.support = fact
			.support
			.into_iter()
			.map(|mut support| {
				support.transformation = TRANSFORMATION.into();
				support
			})
			.collect();
		fact.validate()?;
		Ok(fact)
	}
	fn optional<T: DeserializeOwned>(
		&self,
		raw: &Value,
		prefix: &str,
		pointer: &str,
		field: &str,
	) -> Result<Option<Fact<T>>> {
		if raw[field].is_null() {
			Ok(None)
		} else {
			Ok(Some(self.fact(
				prefix,
				pointer,
				field,
				decode(&raw[field])?,
			)?))
		}
	}
	fn structure<T: Serialize>(&self, logical: &str, pointer: &str, value: T) -> Result<Fact<T>> {
		let fact = Fact {
			observed_at: None,
			support: [Support {
				source: "legacy-baseline-retention".into(),
				source_schema: "edda-legacy-retained-structure-v36".into(),
				transformation: "edda-legacy-canonical-v1/structure-v1".into(),
				artifact_sha256: None,
				record_sha256: semantic_hash(&(
					self.0.reference.key,
					logical,
					&value,
					"retained-structure-v36",
				))?,
				record_digest_scope: RecordDigestScope::LegacyObservation,
				source_path: format!("/system{pointer}"),
				original_timestamp: None,
			}]
			.into(),
			value,
		};
		fact.validate()?;
		Ok(fact)
	}
	fn extensions(
		&self,
		raw: &Value,
		prefix: &str,
		pointer: &str,
		known: &[&str],
	) -> Result<Extensions> {
		let mut fields = BTreeMap::new();
		for (field, value) in raw.as_object().context("legacy domain must be object")? {
			if known.contains(&field.as_str()) {
				continue;
			}
			let extension = if field == "signals" && value.is_object() {
				let leaves = value.as_object().unwrap();
				if leaves.is_empty() {
					self.structure(&path(prefix, field), &path(pointer, field), value.clone())?
						.into()
				} else {
					let mut observations = Vec::new();
					for (leaf, value) in leaves {
						let patch =
							Value::Object([(leaf.clone(), value.clone())].into_iter().collect());
						observations.push(self.fact(
							&path(prefix, field),
							&path(pointer, field),
							leaf,
							patch,
						)?);
					}
					Extension { observations }
				}
			} else {
				self.fact(prefix, pointer, field, value.clone())?.into()
			};
			fields.insert(field.clone(), extension);
		}
		let result = if fields.is_empty() {
			BTreeMap::new()
		} else {
			[(NAMESPACE.into(), fields)].into()
		};
		validate_extensions(&result)?;
		Ok(result)
	}
	fn station(
		&self,
		raw: &Value,
		prefix: &str,
		pointer: &str,
		parent: Option<BodyIdentity>,
	) -> Result<StationDetail> {
		let market_id = identity(&raw["id"])?;
		let parent_body = parent
			.map(|parent| self.structure(&format!("{prefix}/parentBody"), pointer, parent))
			.transpose()?;
		Ok(StationDetail {
			market_id,
			identity_support: self.fact(prefix, pointer, "id", ())?.support,
			parent_body,
			name: self.optional(raw, prefix, pointer, "name")?,
			station_type: self.optional(raw, prefix, pointer, "type")?,
			carrier_docking_access: self.optional(raw, prefix, pointer, "carrierDockingAccess")?,
			services: self.optional(raw, prefix, pointer, "services")?,
			extensions: self.extensions(
				raw,
				prefix,
				pointer,
				&["name", "type", "carrierDockingAccess", "services"],
			)?,
		})
	}
	fn body(&self, raw: &Value, prefix: &str, pointer: &str) -> Result<BodyDetail> {
		let body_address = raw
			.get("id64")
			.filter(|v| !v.is_null())
			.map(identity)
			.transpose()?;
		let (identity_field, body_identity) = if raw["bodyId"].is_null() {
			(
				"id64",
				BodyIdentity::BodyAddress(body_address.context("legacy body identity missing")?),
			)
		} else {
			(
				"bodyId",
				BodyIdentity::GameBodyId(identity(&raw["bodyId"])?),
			)
		};
		let parents = if raw["parents"].is_null() {
			None
		} else {
			let mut parents = Vec::new();
			for item in raw["parents"]
				.as_array()
				.context("legacy parents must be array")?
			{
				let object = item.as_object().context("legacy parent must be object")?;
				ensure!(object.len() == 1, "ambiguous legacy parent reference");
				for (kind, id) in object {
					parents.push(ParentRef {
						source_kind: kind.clone(),
						game_body_id: identity(id)?,
					});
				}
			}
			Some(self.fact(prefix, pointer, "parents", parents)?)
		};
		let mut extensions = self.extensions(
			raw,
			prefix,
			pointer,
			&[
				"name",
				"type",
				"subType",
				"mainStar",
				"spectralClass",
				"isLandable",
				"surfaceTemperature",
				"materials",
				"parents",
				"stations",
			],
		)?;
		let materials_percent = if raw["materials"].is_null() {
			None
		} else {
			let mut values = BTreeMap::new();
			let mut names = BTreeMap::new();
			for (name, value) in raw["materials"]
				.as_object()
				.context("legacy materials must be object")?
			{
				let key = edda_domain::MaterialKey::new(name)?.as_str().to_owned();
				ensure!(
					values.insert(key.clone(), decode(value)?).is_none(),
					"duplicate normalized legacy material"
				);
				names.insert(key, name.clone());
			}
			extensions
				.entry("edda.legacy-v1".into())
				.or_default()
				.insert(
					"materialSourceNames".into(),
					self.fact(prefix, pointer, "materials", serde_json::to_value(names)?)?
						.into(),
				);
			Some(self.fact(prefix, pointer, "materials", values)?)
		};
		let mut identity_support = self.fact(prefix, pointer, identity_field, ())?.support;
		if identity_field == "bodyId" && body_address.is_some() {
			identity_support.extend(self.fact(prefix, pointer, "id64", ())?.support);
		}
		Ok(BodyDetail {
			identity: body_identity,
			identity_support,
			body_address,
			name: self.optional(raw, prefix, pointer, "name")?,
			body_type: self.optional(raw, prefix, pointer, "type")?,
			sub_type: self.optional(raw, prefix, pointer, "subType")?,
			main_star: self.optional(raw, prefix, pointer, "mainStar")?,
			spectral_class: self.optional(raw, prefix, pointer, "spectralClass")?,
			landable: self.optional(raw, prefix, pointer, "isLandable")?,
			temperature_k: self.optional(raw, prefix, pointer, "surfaceTemperature")?,
			materials_percent,
			parents,
			extensions,
		})
	}
}
fn empty(key: SystemKey) -> SystemDetails {
	SystemDetails {
		key,
		metadata: SystemMetadata {
			primary_star_class: None,
			primary_star_class_ambiguous: false,
			population: None,
			allegiance: None,
			government: None,
			extensions: BTreeMap::new(),
		},
		bodies: Vec::new(),
		stations: Vec::new(),
	}
}
#[expect(
	clippy::too_many_lines,
	reason = "the complete retained record is admitted as a unit with evidence and unsupported-field checks"
)]
pub(crate) fn adapt(record: &Retained) -> Result<Adaptation> {
	ensure!(
		record.reference.key.world == World::Live
			&& identity(&record.system["id64"])? == record.reference.key.address,
		"legacy canonical identity mismatch"
	);
	if contains_commerce(&record.system, 0)? {
		return Ok(Adaptation::DeferredCommerce(record.reference.clone()));
	}
	let source = Source(record);
	let raw = &record.system;
	let key = record.reference.key;
	let directory = DirectoryEntry {
		key,
		name: raw["name"]
			.as_str()
			.context("legacy system name missing")?
			.into(),
		position_ly: decode(&raw["coords"])?,
	};
	directory.validate()?;
	ensure!(
		raw["coords"]
			.as_object()
			.is_some_and(|coords| coords.len() == 3),
		"unknown legacy coordinate fields"
	);
	let directory_evidence = DirectoryEvidence {
		name: source.fact("", "", "name", ())?,
		position: source.fact("", "", "coords", ())?,
		source_coordinates: if raw["coords"] == serde_json::to_value(directory.position_ly)? {
			None
		} else {
			Some(source.fact("", "", "coords", raw["coords"].clone())?)
		},
	};
	let mut details = empty(key);
	for (index, body) in members(raw, "bodies")?.iter().enumerate() {
		let pointer = format!("/bodies/{index}");
		let body_key = if body["bodyId"].is_null() {
			format!("id64:{}", identity(&body["id64"])?)
		} else {
			format!("body:{}", identity(&body["bodyId"])?)
		};
		let prefix = path("/bodies", &body_key);
		let body_detail = source.body(body, &prefix, &pointer)?;
		let parent = body_detail.identity.clone();
		let mut part = empty(key);
		part.bodies.push(body_detail);
		for (index, station) in members(body, "stations")?.iter().enumerate() {
			part.stations.push(source.station(
				station,
				&path(
					&path(&prefix, "stations"),
					&identity(&station["id"])?.to_string(),
				),
				&format!("{pointer}/stations/{index}"),
				Some(parent.clone()),
			)?);
		}
		details = reconcile_details(&details, &part)?;
	}
	for (index, station) in members(raw, "stations")?.iter().enumerate() {
		let mut part = empty(key);
		part.stations.push(source.station(
			station,
			&path("/stations", &identity(&station["id"])?.to_string()),
			&format!("/stations/{index}"),
			None,
		)?);
		details = reconcile_details(&details, &part)?;
	}
	details.metadata.population = source.optional(raw, "", "", "population")?;
	details.metadata.allegiance = source.optional(raw, "", "", "allegiance")?;
	details.metadata.government = source.optional(raw, "", "", "government")?;
	details.metadata.extensions = source.extensions(
		raw,
		"",
		"",
		&[
			"name",
			"coords",
			"population",
			"allegiance",
			"government",
			"bodies",
			"stations",
		],
	)?;
	details.refresh_primary_star_class();
	let input = CanonicalInput {
		directory,
		directory_evidence,
		details,
		commerce: Vec::new(),
	};
	input.validate()?;
	encoded_bytes(&input, MAX_SYSTEM_BYTES)?;
	Ok(Adaptation::Ready(Box::new(Ready {
		input,
		reference: record.reference.clone(),
	})))
}

#[cfg(test)]
#[path = "legacy_adapter_tests.rs"]
mod tests;
