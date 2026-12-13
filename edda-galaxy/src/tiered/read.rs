use super::{
	BTreeSet, BodyDetail, BodyIdentity, Connection, Context, Extensions, Fact, Map, PgConnection,
	PositionLy, RecordDigestScope, Result, Row, StationDetail, Support, SystemAddress, SystemKey,
	SystemMetadata, SystemRead, Value, coverage, ensure, json, merge, normalized_time, storage,
	ticks, validate_extensions,
};
use serde::{Serialize, de::DeserializeOwned};
use std::future::Future;

fn observed<T>(value: T, field: &str, provenance: &Value) -> Result<Fact<T>> {
	let stamp = &provenance[field];
	let raw_time = stamp[0].as_str().context("overlay clock missing")?;
	let fact = Fact {
		value,
		observed_at: if raw_time == "0001-01-01T00:00:00.000000000Z" {
			None
		} else {
			normalized_time(Some(raw_time))?
		},
		support: [Support {
			source: stamp[2].as_str().context("overlay source missing")?.into(),
			source_schema: "legacy-entity-v36".into(),
			transformation: "edda-legacy-overlay-v1".into(),
			artifact_sha256: None,
			record_sha256: stamp[1].as_str().context("overlay witness missing")?.into(),
			record_digest_scope: RecordDigestScope::LegacyObservation,
			source_path: format!("/{field}"),
			original_timestamp: Some(raw_time.into()),
		}]
		.into(),
	};
	fact.validate()?;
	Ok(fact)
}
fn overlay_fact<T: DeserializeOwned + Serialize>(
	data: &Value,
	provenance: &Value,
	field: &str,
) -> Result<Option<Fact<T>>> {
	data.get(field)
		.filter(|v| !v.is_null())
		.map(|value| observed(serde_json::from_value(value.clone())?, field, provenance))
		.transpose()
}
async fn overlay(
	db: &mut PgConnection,
	k: SystemKey,
	kind: &str,
	id: &str,
) -> Result<Option<(Value, Value)>> {
	let row = sqlx::query(
		"SELECT data,provenance FROM edda_galaxy_v1.legacy_overlay WHERE world=$1 AND kind=$2 AND key=$3",
	)
	.bind(storage::world(k.world))
	.bind(kind)
	.bind(id)
	.fetch_optional(db)
	.await?;
	row.map(|r| {
		let data: Value = r.try_get("data")?;
		let provenance =
			super::super::expand_provenance(&r.try_get::<Value, _>("provenance")?, &data)?;
		Ok((data, provenance))
	})
	.transpose()
}
fn project_overlay_extensions(data: &Value, stamps: &Value, known: &[&str]) -> Result<Extensions> {
	let mut extensions = Extensions::new();
	for (field, value) in data.as_object().context("overlay must be an object")? {
		if !known.contains(&field.as_str()) && !value.is_null() {
			extensions
				.entry("legacy-overlay".into())
				.or_default()
				.insert(
					field.clone(),
					observed(value.clone(), field, stamps)?.into(),
				);
		}
	}
	validate_extensions(&extensions)?;
	Ok(extensions)
}

fn check_overlay_address(value: &Value, expected: SystemAddress, field: &str) -> Result<()> {
	ensure!(
		value.is_null() || value.as_u64() == Some(expected.get()) || value == &json!(expected),
		"overlay {field} identity mismatch"
	);
	Ok(())
}

pub(super) fn check_overlay_world(key: SystemKey, data: &Value) -> Result<()> {
	let world = &data["world"];
	ensure!(
		world.is_null() || world.as_str() == Some(storage::world(key.world)),
		"overlay world identity mismatch"
	);
	Ok(())
}

/// Recover identity witnesses from a legacy row whose identity only appears in
/// its lookup key. The support refers to the key of the stamped legacy entity.
pub(super) fn overlay_key_support(data: &Value, provenance: &Value) -> Result<BTreeSet<Support>> {
	let mut support = BTreeSet::new();
	for (field, value) in data.as_object().context("overlay must be an object")? {
		if !value.is_null() {
			support.extend(observed((), field, provenance)?.support.into_iter().map(
				|mut witness| {
					witness.source_path = "/key".into();
					witness
				},
			));
		}
	}
	Ok(support)
}

/// Project system fields kept with the retained details. Directory facts have
/// their own projection and are never copied into metadata extensions.
pub(super) fn project_system_metadata_overlay(
	key: SystemKey,
	data: &Value,
	provenance: &Value,
) -> Result<SystemMetadata> {
	check_overlay_world(key, data)?;
	check_overlay_address(&data["systemAddress"], key.address, "systemAddress")?;
	check_overlay_address(&data["id64"], key.address, "id64")?;
	Ok(SystemMetadata {
		primary_star_class: None,
		primary_star_class_ambiguous: false,
		population: overlay_fact(data, provenance, "population")?,
		allegiance: overlay_fact(data, provenance, "allegiance")?,
		government: overlay_fact(data, provenance, "government")?,
		extensions: project_overlay_extensions(
			data,
			provenance,
			&["name", "coords", "population", "allegiance", "government"],
		)?,
	})
}

/// Project a retained station's legacy row using the lookup world and market ID.
pub(super) fn project_station_overlay(
	key: SystemKey,
	market_id: SystemAddress,
	data: &Value,
	provenance: &Value,
) -> Result<Option<StationDetail>> {
	check_overlay_world(key, data)?;
	for field in ["marketId", "id"] {
		check_overlay_address(&data[field], market_id, field)?;
	}
	// A carrier keeps its market ID when it moves. Its current overlay belongs
	// to the new system and can be skipped when reading the former system.
	for (field, value) in [
		("systemAddress", &data["systemAddress"]),
		("position.systemAddress", &data["position"]["systemAddress"]),
	] {
		if value.is_null() {
			continue;
		}
		let address = value
			.as_u64()
			.map(SystemAddress::new)
			.or_else(|| value.as_str().and_then(|address| address.parse().ok()))
			.with_context(|| format!("invalid overlay {field}"))?;
		if address != key.address {
			return Ok(None);
		}
	}
	let mut identity_support = BTreeSet::new();
	for field in ["marketId", "id"] {
		if !data[field].is_null() {
			identity_support.extend(observed(market_id, field, provenance)?.support);
		}
	}
	Ok(Some(StationDetail {
		market_id,
		identity_support,
		parent_body: None,
		name: overlay_fact(data, provenance, "name")?,
		station_type: overlay_fact(data, provenance, "type")?,
		carrier_docking_access: overlay_fact(data, provenance, "carrierDockingAccess")?,
		services: None,
		// Keep legacy position and services as extensions. A payload marketId
		// is an identity witness and would fail the market-content extension guard.
		extensions: project_overlay_extensions(
			data,
			provenance,
			&["marketId", "name", "type", "carrierDockingAccess"],
		)?,
	}))
}

pub(super) fn apply_station_overlay(
	key: SystemKey,
	station: &mut StationDetail,
	data: &Value,
	provenance: &Value,
) -> Result<bool> {
	let Some(incoming) = project_station_overlay(key, station.market_id, data, provenance)? else {
		return Ok(false);
	};
	merge::merge_station(station, &incoming)?;
	Ok(true)
}

/// Project one legacy body row selected by its world, system and game body ID.
pub(super) fn project_body_overlay(
	key: SystemKey,
	id: SystemAddress,
	data: &Value,
	provenance: &Value,
) -> Result<BodyDetail> {
	// Older sparse rows can rely on their lookup key. When the payload also
	// identifies the body, require it to agree before applying any fields.
	if let Some(address) = data.get("systemAddress").filter(|v| !v.is_null()) {
		ensure!(
			address == &json!(key.address) || address.as_u64() == Some(key.address.get()),
			"overlay system identity mismatch"
		);
	}
	let mut identity_support = BTreeSet::new();
	if let Some(body_id) = data.get("bodyId").filter(|v| !v.is_null()) {
		ensure!(
			body_id.as_u64() == Some(id.get()) || body_id == &json!(id),
			"overlay body identity mismatch"
		);
		identity_support = observed(id, "bodyId", provenance)?.support;
	}
	let extensions = project_overlay_extensions(
		data,
		provenance,
		&[
			"systemAddress",
			"bodyId",
			"name",
			"subType",
			"isLandable",
			"surfaceTemperature",
			"materials",
		],
	)?;
	Ok(BodyDetail {
		identity: BodyIdentity::GameBodyId(id),
		identity_support,
		body_address: None,
		name: overlay_fact(data, provenance, "name")?,
		sub_type: overlay_fact(data, provenance, "subType")?,
		landable: overlay_fact(data, provenance, "isLandable")?,
		temperature_k: overlay_fact(data, provenance, "surfaceTemperature")?,
		materials_percent: overlay_fact(data, provenance, "materials")?,
		body_type: None,
		main_star: None,
		spectral_class: None,
		parents: None,
		extensions,
	})
}

fn directory_overlay(
	name: &mut Option<Fact<String>>,
	position: &mut Option<Fact<PositionLy>>,
	data: &Value,
	provenance: &Value,
) -> Result<()> {
	merge::optional(name, overlay_fact(data, provenance, "name")?.as_ref())?;
	if let Some(coords) = data.get("coords").filter(|v| !v.is_null()) {
		let p = if let Some(a) = coords.as_array() {
			ensure!(a.len() == 3, "invalid overlay position");
			PositionLy {
				x: a[0].as_f64().context("invalid X")?,
				y: a[1].as_f64().context("invalid Y")?,
				z: a[2].as_f64().context("invalid Z")?,
			}
		} else {
			serde_json::from_value(coords.clone())?
		};
		ticks(p)?;
		merge::optional(position, Some(&observed(p, "coords", provenance)?))?;
	}
	Ok(())
}

/// The caller already owns the request snapshot. Reuse exactly the system-read
/// winner rules without moving baseline membership or changing EDDN admission.
pub(super) async fn effective_directory(
	db: &mut PgConnection,
	k: SystemKey,
) -> Result<(Option<Fact<String>>, Option<Fact<PositionLy>>)> {
	let (mut name, mut position) = match storage::directory(db, k).await? {
		Some((entry, stamps)) => (
			Some(merge::with_value(entry.name, &stamps.name)),
			Some(merge::with_value(entry.position_ly, &stamps.position)),
		),
		None => (None, None),
	};
	if let Some((data, provenance)) = overlay(db, k, "system", &k.address.to_string()).await? {
		directory_overlay(&mut name, &mut position, &data, &provenance)?;
	}
	Ok((name, position))
}

/// Query owns its complete snapshot. The private boundary future exists to
/// exercise deterministic concurrent transitions in unit acceptance fixtures.
pub(super) async fn read_boundary<F: Future<Output = Result<()>>>(
	db: &mut PgConnection,
	k: SystemKey,
	boundary: F,
) -> Result<Option<SystemRead>> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	let entry = storage::directory(&mut tx, k).await?;
	let membership = storage::membership(&mut tx, k).await?;
	boundary.await?;
	let system_overlay = overlay(&mut tx, k, "system", &k.address.to_string()).await?;
	if entry.is_none() && system_overlay.is_none() {
		tx.commit().await?;
		return Ok(None);
	}
	let (mut name, mut position_ly) = match entry {
		Some((entry, stamps)) => (
			Some(merge::with_value(entry.name, &stamps.name)),
			Some(merge::with_value(entry.position_ly, &stamps.position)),
		),
		None => (None, None),
	};
	let mut details = storage::details(&mut tx, k).await?;
	ensure!(
		membership.is_some() == details.is_some(),
		"snapshot detail membership mismatch"
	);
	if let Some((data, provenance)) = system_overlay {
		directory_overlay(&mut name, &mut position_ly, &data, &provenance)?;
		if let Some(details) = &mut details {
			let incoming = project_system_metadata_overlay(k, &data, &provenance)?;
			merge::merge_metadata(&mut details.metadata, &incoming)?;
		}
	}
	if let Some(details) = &mut details {
		for body in &mut details.bodies {
			if let BodyIdentity::GameBodyId(id) = body.identity
				&& let Some((data, provenance)) =
					overlay(&mut tx, k, "body", &format!("{}:{id}", k.address)).await?
			{
				let incoming = project_body_overlay(k, id, &data, &provenance)?;
				merge::merge_body(body, &incoming)?;
			}
		}
		for station in &mut details.stations {
			if let Some((data, provenance)) =
				overlay(&mut tx, k, "station", &station.market_id.to_string()).await?
			{
				apply_station_overlay(k, station, &data, &provenance)?;
			}
		}
		details.refresh_primary_star_class();
		details.validate()?;
	}
	let (index_coverage, detail_coverage) = coverage::load(&mut tx, k.world).await?;
	let result = SystemRead {
		key: k,
		name,
		position_ly,
		details,
		index_coverage,
		detail_coverage,
	};
	tx.commit().await?;
	Ok(Some(result))
}
/// # Errors
/// Returns an error if SQL fails, the read snapshot is invalid, or stored evidence cannot be
/// decoded.
pub async fn read(db: &mut PgConnection, k: SystemKey) -> Result<Option<SystemRead>> {
	for attempt in 0..3 {
		match read_boundary(db, k, async { Ok(()) }).await {
			Err(error)
				if attempt < 2
					&& error
						.downcast_ref::<sqlx::Error>()
						.and_then(|e| e.as_database_error())
						.and_then(sqlx::error::DatabaseError::code)
						.as_deref()
						== Some("40001") => {}
			result => return result,
		}
	}
	unreachable!("bounded read loop always returns on its last attempt")
}

fn extensions(value: &Extensions) -> Result<Map<String, Value>> {
	let mut out = Map::new();
	for (source, fields) in value {
		for (field, extension) in fields {
			// Keep source collisions explicitly namespaced; never choose a source
			// based on map iteration order for unsupported fields.
			let value = extension.reported_value()?;
			if source == "spansh" {
				out.insert(field.clone(), value);
			} else {
				out.insert(format!("{source}:{field}"), value);
			}
		}
	}
	Ok(out)
}
fn field<T: Serialize>(
	out: &mut Map<String, Value>,
	name: &str,
	value: Option<&Fact<T>>,
) -> Result<()> {
	if let Some(value) = value {
		out.insert(name.into(), serde_json::to_value(&value.value)?);
	}
	Ok(())
}
pub(crate) fn body_projection(body: &BodyDetail) -> Result<Value> {
	let mut out = extensions(&body.extensions)?;
	if let BodyIdentity::GameBodyId(id) = body.identity {
		out.insert("bodyId".into(), json!(id));
	}
	if let Some(id) = body.body_address {
		out.insert("id64".into(), json!(id));
	}
	field(&mut out, "name", body.name.as_ref())?;
	field(&mut out, "type", body.body_type.as_ref())?;
	field(&mut out, "subType", body.sub_type.as_ref())?;
	field(&mut out, "mainStar", body.main_star.as_ref())?;
	field(&mut out, "spectralClass", body.spectral_class.as_ref())?;
	field(&mut out, "isLandable", body.landable.as_ref())?;
	field(&mut out, "surfaceTemperature", body.temperature_k.as_ref())?;
	field(&mut out, "materials", body.materials_percent.as_ref())?;
	if let Some(parents) = &body.parents {
		out.insert(
			"parents".into(),
			Value::Array(
				parents
					.value
					.iter()
					.map(|p| json!({p.source_kind.clone():p.game_body_id}))
					.collect(),
			),
		);
	}
	Ok(Value::Object(out))
}
/// Project reconciled system fields into the reader JSON format.
///
/// # Errors
/// Returns an error if a field cannot be encoded as JSON.
pub fn system_projection(read: &SystemRead) -> Result<Value> {
	let mut out = if let Some(d) = &read.details {
		extensions(&d.metadata.extensions)?
	} else {
		Map::new()
	};
	out.insert("id64".into(), json!(read.key.address));
	field(&mut out, "name", read.name.as_ref())?;
	field(&mut out, "coords", read.position_ly.as_ref())?;
	out.insert(
		"index_coverage".into(),
		serde_json::to_value(&read.index_coverage)?,
	);
	out.insert(
		"detail_coverage".into(),
		serde_json::to_value(&read.detail_coverage)?,
	);
	out.insert("details_available".into(), json!(read.details.is_some()));
	if let Some(details) = &read.details {
		field(&mut out, "population", details.metadata.population.as_ref())?;
		field(&mut out, "allegiance", details.metadata.allegiance.as_ref())?;
		field(&mut out, "government", details.metadata.government.as_ref())?;
		out.insert(
			"bodies".into(),
			details
				.bodies
				.iter()
				.map(body_projection)
				.collect::<Result<Vec<_>>>()?
				.into(),
		);
		let mut stations = Vec::new();
		for station in &details.stations {
			let mut value = extensions(&station.extensions)?;
			value.insert("id".into(), json!(station.market_id));
			field(&mut value, "name", station.name.as_ref())?;
			field(&mut value, "type", station.station_type.as_ref())?;
			field(&mut value, "services", station.services.as_ref())?;
			field(
				&mut value,
				"carrierDockingAccess",
				station.carrier_docking_access.as_ref(),
			)?;
			stations.push(Value::Object(value));
		}
		out.insert("stations".into(), stations.into());
	}
	Ok(Value::Object(out))
}
