//! Spansh adapter. It consumes the existing strict parser's bounded Value and
//! retains explicitly scoped semantic or caller-supplied complete raw-record digests.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;
use serde::de::DeserializeOwned;

pub const SPANSH_TRANSFORMATION: &str = "edda-spansh-canonical-v2";

struct Source {
	artifact: Option<String>,
	record: String,
	scope: RecordDigestScope,
}
fn pointer(parent: &str, field: &str) -> String {
	format!("{parent}/{}", field.replace('~', "~0").replace('/', "~1"))
}
fn time(value: &Value) -> Result<Option<String>> {
	if value.is_null() {
		return Ok(None);
	}
	let value = value.as_str().context("source time must be a string")?;
	let candidate = if value.len() >= 19 && value.as_bytes()[10] == b' ' {
		format!("{}Z", value.replace(' ', "T"))
	} else {
		value.into()
	};
	normalized_time(Some(&candidate))
}
fn field_time(
	object: &Value,
	field: &str,
	clock: &str,
) -> Result<(Option<String>, Option<String>)> {
	let raw = if let Some(v) = object.get("timestamps").and_then(|v| v.get(field)) {
		v
	} else if ["signals", "market", "shipyard", "outfitting"].contains(&field) {
		&object[field]["updateTime"]
	} else {
		&object[clock]
	};
	Ok((time(raw)?, raw.as_str().map(str::to_owned)))
}
fn identity(value: &Value) -> Result<SystemAddress> {
	if let Some(value) = value.as_u64() {
		return Ok(SystemAddress::new(value));
	}
	value.as_str().context("missing unsigned identity")?.parse()
}

/// Identity-only admission for duplicate accounting, including records whose
/// name, location or detail fields are invalid. Uses the adapter's exact ID rule.
///
/// # Errors
/// Returns an error if the record lacks a valid unsigned system address.
pub fn spansh_system_key(raw: &Value, world: World) -> Result<SystemKey> {
	Ok(SystemKey {
		world,
		address: identity(&raw["id64"])?,
	})
}
impl Source {
	fn fact<T>(
		&self,
		value: T,
		object: &Value,
		field: &str,
		path: &str,
		clock: &str,
	) -> Result<Fact<T>> {
		let (observed_at, original_timestamp) = field_time(object, field, clock)?;
		let fact = Fact {
			value,
			observed_at,
			support: [Support {
				source: "spansh".into(),
				source_schema: "spansh-system-tree-v1".into(),
				transformation: SPANSH_TRANSFORMATION.into(),
				artifact_sha256: self.artifact.clone(),
				record_sha256: self.record.clone(),
				record_digest_scope: self.scope,
				source_path: pointer(path, field),
				original_timestamp,
			}]
			.into(),
		};
		fact.validate()?;
		Ok(fact)
	}
	fn optional<T: DeserializeOwned>(
		&self,
		object: &Value,
		field: &str,
		path: &str,
		clock: &str,
	) -> Result<Option<Fact<T>>> {
		if object[field].is_null() {
			return Ok(None);
		}
		Ok(Some(self.fact(
			serde_json::from_value(object[field].clone())?,
			object,
			field,
			path,
			clock,
		)?))
	}
	fn extensions(
		&self,
		object: &Value,
		known: &[&str],
		path: &str,
		clock: &str,
	) -> Result<Extensions> {
		let mut fields = BTreeMap::new();
		for (key, value) in object
			.as_object()
			.context("source domain must be an object")?
		{
			if !known.contains(&key.as_str()) {
				// Recognized commerce clocks travel with extracted observations,
				// rather than appearing as market-like keys inside detail extensions.
				// Unknown/orphan clock content still goes through fail-closed inspection.
				let value = if key == "timestamps" && value.is_object() {
					let mut remaining = value.as_object().unwrap().clone();
					for field in ["market", "shipyard", "outfitting"] {
						let snapshot_present = if field == "market" {
							object[field]
								.get("commodities")
								.is_some_and(|v| !v.is_null())
						} else {
							!object[field].is_null()
						};
						if known.contains(&field)
							&& snapshot_present
							&& let Some(clock) = remaining.remove(field)
						{
							time(&clock)?;
						}
					}
					if remaining.is_empty() {
						continue;
					}
					Value::Object(remaining)
				} else {
					value.clone()
				};
				fields.insert(
					key.clone(),
					self.fact(value, object, key, path, clock)?.into(),
				);
			}
		}
		let extensions = if fields.is_empty() {
			BTreeMap::new()
		} else {
			[("spansh".into(), fields)].into()
		};
		validate_extensions(&extensions)?;
		Ok(extensions)
	}
	fn station_market(
		&self,
		raw: &Value,
		path: &str,
		key: SystemKey,
		market_id: SystemAddress,
		commerce: &mut Vec<CommerceObservation>,
	) -> Result<()> {
		if let Some(list) = raw["market"].get("commodities").filter(|v| !v.is_null()) {
			let mut commodities = BTreeMap::new();
			for item in list
				.as_array()
				.context("market commodities must be an array")?
			{
				let name =
					super::super::symbol(item["name"].as_str().context("commodity name missing")?);
				ensure!(!name.is_empty(), "empty commodity symbol");
				let value = |field: &str| -> Result<Option<u64>> {
					if item[field].is_null() {
						Ok(None)
					} else {
						Ok(Some(item[field].as_u64().context(
							"commodity quantity/price must be unsigned integer",
						)?))
					}
				};
				let unsupported: Map<String, Value> = item
					.as_object()
					.context("commodity must be object")?
					.iter()
					.filter(|(k, _)| {
						!["name", "supply", "demand", "buyPrice", "sellPrice"].contains(&k.as_str())
					})
					.map(|(k, v)| (k.clone(), v.clone()))
					.collect();
				ensure!(
					commodities
						.insert(
							name,
							CommodityValues {
								stock: value("supply")?,
								demand: value("demand")?,
								buy_price: value("buyPrice")?,
								sell_price: value("sellPrice")?,
								extensions: if unsupported.is_empty() {
									BTreeMap::new()
								} else {
									[("spansh".into(), Value::Object(unsupported))].into()
								}
							}
						)
						.is_none(),
					"duplicate normalized commodity"
				);
			}
			let extra: Map<String, Value> = raw["market"]
				.as_object()
				.context("market must be object")?
				.iter()
				.filter(|(k, _)| !["commodities", "updateTime"].contains(&k.as_str()))
				.map(|(k, v)| (k.clone(), v.clone()))
				.collect();
			let snapshot = self.fact(
				CommoditySnapshot {
					commodities,
					extensions: if extra.is_empty() {
						BTreeMap::new()
					} else {
						[("spansh".into(), Value::Object(extra))].into()
					},
				},
				raw,
				"market",
				path,
				"updateTime",
			)?;
			commerce.push(CommerceObservation::Commodity(MarketObservation {
				key: MarketKey {
					world: key.world,
					market_id,
				},
				location: key,
				snapshot,
			}));
		} else if raw["market"].is_object() {
			ensure!(
				raw["market"]
					.as_object()
					.unwrap()
					.keys()
					.all(|k| ["commodities", "updateTime"].contains(&k.as_str())),
				"unrecognized market without commodity list; defer source record"
			);
		} else {
			ensure!(raw["market"].is_null(), "invalid market snapshot");
		}
		Ok(())
	}
	fn station(
		&self,
		raw: &Value,
		path: &str,
		key: SystemKey,
		parent: Option<(BodyIdentity, &Value, &str)>,
		commerce: &mut Vec<CommerceObservation>,
	) -> Result<StationDetail> {
		let market_id = identity(&raw["id"])?;
		let mut station = StationDetail {
			market_id,
			identity_support: self.fact((), raw, "id", path, "updateTime")?.support,
			parent_body: parent
				.map(|(id, body, body_path)| {
					self.fact(id, body, "stations", body_path, "updateTime")
				})
				.transpose()?,
			name: self.optional(raw, "name", path, "updateTime")?,
			station_type: self.optional(raw, "type", path, "updateTime")?,
			carrier_docking_access: self.optional(
				raw,
				"carrierDockingAccess",
				path,
				"updateTime",
			)?,
			services: self.optional(raw, "services", path, "updateTime")?,
			extensions: self.extensions(
				raw,
				&[
					"id",
					"name",
					"type",
					"carrierDockingAccess",
					"services",
					"updateTime",
					"market",
					"shipyard",
					"outfitting",
				],
				path,
				"updateTime",
			)?,
		};
		merge::capture_parent(&mut station, &BTreeMap::new())?;
		commerce.push(CommerceObservation::Context(MarketContext {
			key: MarketKey {
				world: key.world,
				market_id,
			},
			name: station.name.clone(),
			station_type: station.station_type.clone(),
			carrier_docking_access: station.carrier_docking_access.clone(),
			location: None,
		}));
		self.station_market(raw, path, key, market_id, commerce)?;
		for (field, kind) in [
			("shipyard", AuxiliaryMarketKind::Shipyard),
			("outfitting", AuxiliaryMarketKind::Outfitting),
		] {
			if !raw[field].is_null() {
				commerce.push(CommerceObservation::Auxiliary(AuxiliaryMarketObservation {
					key: MarketKey {
						world: key.world,
						market_id,
					},
					kind,
					location: key,
					snapshot: self.fact(raw[field].clone(), raw, field, path, "updateTime")?,
				}));
			}
		}
		Ok(station)
	}
}

fn members<'a>(raw: &'a Value, field: &str) -> Result<&'a [Value]> {
	if raw[field].is_null() {
		Ok(&[])
	} else {
		Ok(raw[field]
			.as_array()
			.context("member list must be an array")?)
	}
}

/// No SQL, downloads, scope widening or raw record replacement. Commerce is
/// returned to its separate lifecycle, never copied into the detail aggregate.
///
/// # Errors
/// Returns an error if the record cannot be hashed or fails canonical admission.
pub fn spansh_record(
	raw: &Value,
	world: World,
	artifact_sha256: Option<&str>,
) -> Result<CanonicalInput> {
	let source = Source {
		artifact: artifact_sha256.map(str::to_owned),
		record: semantic_hash(raw)?,
		scope: RecordDigestScope::CanonicalSourceJson,
	};
	record_projection(raw, world, &source)
}

/// Complete strict-parser object witness; do not pass a header digest or a
/// reserialization. All domain and extracted commerce facts use this same scope.
///
/// # Errors
/// Returns an error if the supplied record digest or canonical record is invalid.
pub fn spansh_record_with_raw_digest(
	raw: &Value,
	world: World,
	artifact_sha256: Option<&str>,
	raw_record_sha256: &str,
) -> Result<CanonicalInput> {
	let source = Source {
		artifact: artifact_sha256.map(str::to_owned),
		record: raw_record_sha256.into(),
		scope: RecordDigestScope::RawRecordBytes,
	};
	record_projection(raw, world, &source)
}

fn body_parents(source: &Source, body: &Value, path: &str) -> Result<Option<Fact<Vec<ParentRef>>>> {
	Ok(if body["parents"].is_null() {
		None
	} else {
		let mut parents = Vec::new();
		for entry in body["parents"]
			.as_array()
			.context("parents must be an array")?
		{
			let object = entry.as_object().context("parent must be object")?;
			ensure!(object.len() == 1, "ambiguous parent relationship");
			for (kind, id) in object {
				parents.push(ParentRef {
					source_kind: kind.clone(),
					game_body_id: identity(id)?,
				});
			}
		}
		Some(source.fact(parents, body, "parents", path, "updateTime")?)
	})
}
fn body_detail(source: &Source, body: &Value, path: &str) -> Result<BodyDetail> {
	let body_address = body
		.get("id64")
		.filter(|v| !v.is_null())
		.map(identity)
		.transpose()?;
	let (id_field, body_identity) = if body["bodyId"].is_null() {
		(
			"id64",
			BodyIdentity::BodyAddress(body_address.context("body has no identity")?),
		)
	} else {
		(
			"bodyId",
			BodyIdentity::GameBodyId(identity(&body["bodyId"])?),
		)
	};
	let parents = body_parents(source, body, path)?;
	let mut extensions = source.extensions(
		body,
		&[
			"bodyId",
			"id64",
			"name",
			"type",
			"subType",
			"mainStar",
			"spectralClass",
			"isLandable",
			"surfaceTemperature",
			"materials",
			"parents",
			"updateTime",
			"stations",
		],
		path,
		"updateTime",
	)?;
	let materials_percent = if body["materials"].is_null() {
		None
	} else {
		let mut values = BTreeMap::new();
		let mut names = BTreeMap::new();
		for (name, value) in body["materials"]
			.as_object()
			.context("materials must be object")?
		{
			let normalized = edda_domain::MaterialKey::new(name)?.as_str().to_owned();
			ensure!(
				values
					.insert(normalized.clone(), serde_json::from_value(value.clone())?)
					.is_none(),
				"duplicate normalized material"
			);
			names.insert(normalized, name);
		}
		extensions
			.entry("edda.spansh-v1".into())
			.or_default()
			.insert(
				"materialSourceNames".into(),
				source
					.fact(
						serde_json::to_value(names)?,
						body,
						"materials",
						path,
						"updateTime",
					)?
					.into(),
			);
		Some(source.fact(values, body, "materials", path, "updateTime")?)
	};
	Ok(BodyDetail {
		identity: body_identity,
		identity_support: source.fact((), body, id_field, path, "updateTime")?.support,
		body_address,
		name: source.optional(body, "name", path, "updateTime")?,
		body_type: source.optional(body, "type", path, "updateTime")?,
		sub_type: source.optional(body, "subType", path, "updateTime")?,
		main_star: source.optional(body, "mainStar", path, "updateTime")?,
		spectral_class: source.optional(body, "spectralClass", path, "updateTime")?,
		landable: source.optional(body, "isLandable", path, "updateTime")?,
		temperature_k: source.optional(body, "surfaceTemperature", path, "updateTime")?,
		materials_percent,
		parents,
		extensions,
	})
}
fn record_projection(raw: &Value, world: World, source: &Source) -> Result<CanonicalInput> {
	let (directory, directory_evidence) = directory_projection(raw, world, source)?;
	let key = directory.key;
	let mut details = SystemDetails {
		key,
		metadata: SystemMetadata {
			primary_star_class: None,
			primary_star_class_ambiguous: false,
			population: source.optional(raw, "population", "", "date")?,
			allegiance: source.optional(raw, "allegiance", "", "date")?,
			government: source.optional(raw, "government", "", "date")?,
			extensions: source.extensions(
				raw,
				&[
					"id64",
					"name",
					"coords",
					"date",
					"population",
					"allegiance",
					"government",
					"bodies",
					"stations",
				],
				"",
				"date",
			)?,
		},
		bodies: vec![],
		stations: vec![],
	};
	let mut commerce = Vec::new();
	for (index, body) in members(raw, "bodies")?.iter().enumerate() {
		let path = format!("/bodies/{index}");
		let detail = body_detail(source, body, &path)?;
		let body_identity = detail.identity.clone();
		details.bodies.push(detail);
		for (index, station) in members(body, "stations")?.iter().enumerate() {
			details.stations.push(source.station(
				station,
				&format!("{path}/stations/{index}"),
				key,
				Some((body_identity.clone(), body, &path)),
				&mut commerce,
			)?);
		}
	}
	for (index, station) in members(raw, "stations")?.iter().enumerate() {
		details.stations.push(source.station(
			station,
			&format!("/stations/{index}"),
			key,
			None,
			&mut commerce,
		)?);
	}
	details.refresh_primary_star_class();
	details.bodies.sort_by(|a, b| a.identity.cmp(&b.identity));
	details.stations.sort_by_key(|s| s.market_id);
	let input = CanonicalInput {
		directory,
		directory_evidence,
		details,
		commerce,
	};
	input.validate()?;
	Ok(input)
}

/// Directory-only projection; unrelated detail/commerce content is not converted.
///
/// # Errors
/// Returns an error if the record cannot be hashed or fails directory admission.
pub fn spansh_directory(
	raw: &Value,
	world: World,
	artifact_sha256: Option<&str>,
) -> Result<(DirectoryEntry, DirectoryEvidence)> {
	let source = Source {
		artifact: artifact_sha256.map(str::to_owned),
		record: semantic_hash(raw)?,
		scope: RecordDigestScope::CanonicalSourceJson,
	};
	directory_projection(raw, world, &source)
}

/// Caller must supply the strict parser's complete original object SHA-256,
/// never a digest of a header, reserialization or incomplete record.
///
/// # Errors
/// Returns an error if the supplied record digest or directory evidence is invalid.
pub fn spansh_directory_with_raw_digest(
	raw: &Value,
	world: World,
	artifact_sha256: Option<&str>,
	raw_record_sha256: &str,
) -> Result<(DirectoryEntry, DirectoryEvidence)> {
	let source = Source {
		artifact: artifact_sha256.map(str::to_owned),
		record: raw_record_sha256.into(),
		scope: RecordDigestScope::RawRecordBytes,
	};
	directory_projection(raw, world, &source)
}

fn directory_projection(
	raw: &Value,
	world: World,
	source: &Source,
) -> Result<(DirectoryEntry, DirectoryEvidence)> {
	let key = spansh_system_key(raw, world)?;
	let directory = DirectoryEntry {
		key,
		name: raw["name"].as_str().context("system name required")?.into(),
		position_ly: serde_json::from_value(raw["coords"].clone())?,
	};
	directory.validate()?;
	ensure!(
		raw["coords"].as_object().is_some_and(|v| v.len() == 3),
		"unknown coordinate members require explicit mapping"
	);
	let coordinates = (raw["coords"] != serde_json::to_value(directory.position_ly)?)
		.then(|| source.fact(raw["coords"].clone(), raw, "coords", "", "date"))
		.transpose()?;
	let directory_evidence = DirectoryEvidence {
		name: source.fact((), raw, "name", "", "date")?,
		position: source.fact((), raw, "coords", "", "date")?,
		source_coordinates: coordinates,
	};
	Ok((directory, directory_evidence))
}

#[cfg(test)]
#[path = "directory_tests.rs"]
mod directory_tests;
