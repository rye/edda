use super::{
	BTreeMap, BTreeSet, BodyDetail, BodyIdentity, DirectoryEntry, DirectoryEvidence, Extension,
	Extensions, Fact, Result, StationDetail, SystemAddress, SystemDetails, SystemMetadata, ensure,
	normalized_time,
};
use serde::Serialize;

pub(super) fn optional<T: Serialize + Clone>(
	current: &mut Option<Fact<T>>,
	incoming: Option<&Fact<T>>,
) -> Result<()> {
	if let Some(incoming) = incoming {
		if let Some(current) = current {
			current.reconcile(incoming)?;
		} else {
			incoming.validate()?;
			*current = Some(incoming.clone());
		}
	}
	Ok(())
}
fn extensions(current: &mut Extensions, incoming: &Extensions) -> Result<()> {
	// A validated history can still contain duplicate observations. Rebuild
	// histories on either side, including fields supplied by only one side.
	for history in current.values_mut().flat_map(|fields| fields.values_mut()) {
		let mut canonical = Extension {
			observations: Vec::new(),
		};
		for observation in &history.observations {
			canonical.observe(observation.clone())?;
		}
		*history = canonical;
	}
	for (namespace, fields) in incoming {
		for (field, history) in fields {
			let target = current.entry(namespace.clone()).or_default();
			let canonical = target.entry(field.clone()).or_insert_with(|| Extension {
				observations: Vec::new(),
			});
			for observation in &history.observations {
				canonical.observe(observation.clone())?;
			}
		}
	}
	Ok(())
}
pub(super) fn with_value<T>(value: T, stamp: &Fact<()>) -> Fact<T> {
	Fact {
		value,
		observed_at: stamp.observed_at.clone(),
		support: stamp.support.clone(),
	}
}
fn stamp<T>(fact: &Fact<T>) -> Fact<()> {
	Fact {
		value: (),
		observed_at: fact.observed_at.clone(),
		support: fact.support.clone(),
	}
}
pub(super) fn directory(
	current: &mut DirectoryEntry,
	evidence: &mut DirectoryEvidence,
	incoming: &DirectoryEntry,
	incoming_evidence: &DirectoryEvidence,
) -> Result<()> {
	ensure!(current.key == incoming.key, "directory identity mismatch");
	let mut name = with_value(current.name.clone(), &evidence.name);
	name.reconcile(&with_value(incoming.name.clone(), &incoming_evidence.name))?;
	let mut position = with_value(current.position_ly, &evidence.position);
	position.reconcile(&with_value(
		incoming.position_ly,
		&incoming_evidence.position,
	))?;
	current.name.clone_from(&name.value);
	current.position_ly = position.value;
	evidence.name = stamp(&name);
	evidence.position = stamp(&position);
	optional(
		&mut evidence.source_coordinates,
		incoming_evidence.source_coordinates.as_ref(),
	)?;
	current.validate()
}
fn canonical_identity(
	identity: &BodyIdentity,
	aliases: &BTreeMap<SystemAddress, SystemAddress>,
) -> BodyIdentity {
	match identity {
		BodyIdentity::BodyAddress(address) => aliases
			.get(address)
			.map_or_else(|| identity.clone(), |id| BodyIdentity::GameBodyId(*id)),
		BodyIdentity::GameBodyId(_) => identity.clone(),
	}
}
const PARENT_NAMESPACE: &str = "edda.v1";
const PARENT_FIELD: &str = "parentBodyEvidence";

// Keep original relationship observations because a later alias witness can
// make formerly conflicting values equivalent and change their tie ordering.
// This focused lineage is bounded like other extension histories.
pub(super) fn capture_parent(
	station: &mut StationDetail,
	aliases: &BTreeMap<SystemAddress, SystemAddress>,
) -> Result<()> {
	let Some(parent) = &station.parent_body else {
		return Ok(());
	};
	let fields = station
		.extensions
		.entry(PARENT_NAMESPACE.into())
		.or_default();
	let observation = Fact {
		value: serde_json::to_value(&parent.value)?,
		observed_at: parent.observed_at.clone(),
		support: parent.support.clone(),
	};
	if let Some(history) = fields.get_mut(PARENT_FIELD) {
		let mut covered = BTreeSet::new();
		for prior in &history.observations {
			let identity: BodyIdentity = serde_json::from_value(prior.value.clone())?;
			if canonical_identity(&identity, aliases) == canonical_identity(&parent.value, aliases)
				&& normalized_time(prior.observed_at.as_deref())?
					== normalized_time(parent.observed_at.as_deref())?
			{
				covered.extend(prior.support.clone());
			}
		}
		if !parent.support.is_subset(&covered) {
			history.observe(observation)?;
		}
	} else {
		fields.insert(PARENT_FIELD.into(), observation.into());
	}
	Ok(())
}
fn resolve_parent(
	station: &mut StationDetail,
	aliases: &BTreeMap<SystemAddress, SystemAddress>,
) -> Result<()> {
	if let Some(history) = station
		.extensions
		.get(PARENT_NAMESPACE)
		.and_then(|v| v.get(PARENT_FIELD))
	{
		let mut parent = None;
		for observation in &history.observations {
			let identity: BodyIdentity = serde_json::from_value(observation.value.clone())?;
			optional(
				&mut parent,
				Some(&Fact {
					value: canonical_identity(&identity, aliases),
					observed_at: observation.observed_at.clone(),
					support: observation.support.clone(),
				}),
			)?;
		}
		station.parent_body = parent;
	}
	Ok(())
}
pub(super) fn merge_body(target: &mut BodyDetail, body: &BodyDetail) -> Result<()> {
	ensure!(target.identity == body.identity, "body identity mismatch");
	if let (Some(a), Some(b)) = (target.body_address, body.body_address) {
		ensure!(a == b, "conflicting body address alias");
	}
	target.body_address = target.body_address.or(body.body_address);
	target
		.identity_support
		.extend(body.identity_support.clone());
	optional(&mut target.name, body.name.as_ref())?;
	optional(&mut target.body_type, body.body_type.as_ref())?;
	optional(&mut target.sub_type, body.sub_type.as_ref())?;
	optional(&mut target.main_star, body.main_star.as_ref())?;
	optional(&mut target.spectral_class, body.spectral_class.as_ref())?;
	optional(&mut target.landable, body.landable.as_ref())?;
	optional(&mut target.temperature_k, body.temperature_k.as_ref())?;
	optional(
		&mut target.materials_percent,
		body.materials_percent.as_ref(),
	)?;
	optional(&mut target.parents, body.parents.as_ref())?;
	extensions(&mut target.extensions, &body.extensions)
}

pub(super) fn merge_metadata(target: &mut SystemMetadata, metadata: &SystemMetadata) -> Result<()> {
	optional(&mut target.population, metadata.population.as_ref())?;
	optional(&mut target.allegiance, metadata.allegiance.as_ref())?;
	optional(&mut target.government, metadata.government.as_ref())?;
	extensions(&mut target.extensions, &metadata.extensions)
}

pub(super) fn merge_station(target: &mut StationDetail, station: &StationDetail) -> Result<()> {
	ensure!(
		target.market_id == station.market_id,
		"station identity mismatch"
	);
	target
		.identity_support
		.extend(station.identity_support.clone());
	optional(&mut target.parent_body, station.parent_body.as_ref())?;
	optional(&mut target.name, station.name.as_ref())?;
	optional(&mut target.station_type, station.station_type.as_ref())?;
	optional(
		&mut target.carrier_docking_access,
		station.carrier_docking_access.as_ref(),
	)?;
	optional(&mut target.services, station.services.as_ref())?;
	extensions(&mut target.extensions, &station.extensions)
}

/// Reconcile on a clone, so alias conflicts, caps and validation never publish a
/// partial update. Both database writes and adapter fixtures use this reducer.
///
/// The 256-witness fact cap fails closed with `fact provenance cap exceeded`
/// and the caller defers the source record. Success at the cap can depend on
/// grouping: merging A with B can overflow, while merging B with a newer C
/// first can replace B's witnesses before merging with A.
///
/// # Errors
/// Returns an error when identities, provenance, or the merged details are invalid.
pub fn reconcile_details(
	current: &SystemDetails,
	incoming: &SystemDetails,
) -> Result<SystemDetails> {
	current.validate()?;
	incoming.validate()?;
	ensure!(current.key == incoming.key, "cross-system detail merge");
	let mut next = current.clone();
	let mut incoming = incoming.clone();
	merge_metadata(&mut next.metadata, &incoming.metadata)?;
	let mut aliases = BTreeMap::new();
	let mut addresses = BTreeMap::new();
	for body in next.bodies.iter().chain(&incoming.bodies) {
		if let (BodyIdentity::GameBodyId(id), Some(address)) = (&body.identity, body.body_address) {
			if let Some(prior) = aliases.insert(address, *id) {
				ensure!(prior == *id, "conflicting body alias witness");
			}
			if let Some(prior) = addresses.insert(*id, address) {
				ensure!(prior == address, "conflicting body address alias");
			}
		}
	}
	for station in next.stations.iter_mut().chain(&mut incoming.stations) {
		capture_parent(station, &aliases)?;
	}
	let mut bodies = BTreeMap::<BodyIdentity, BodyDetail>::new();
	for mut body in next.bodies.into_iter().chain(incoming.bodies) {
		body.identity = canonical_identity(&body.identity, &aliases);
		if let Some(target) = bodies.get_mut(&body.identity) {
			merge_body(target, &body)?;
		} else {
			bodies.insert(body.identity.clone(), body);
		}
	}
	next.bodies = bodies.into_values().collect();
	for station in incoming.stations {
		if let Some(target) = next
			.stations
			.iter_mut()
			.find(|s| s.market_id == station.market_id)
		{
			merge_station(target, &station)?;
		} else {
			next.stations.push(station);
		}
	}
	for station in &mut next.stations {
		resolve_parent(station, &aliases)?;
	}
	next.bodies.sort_by(|a, b| a.identity.cmp(&b.identity));
	next.stations.sort_by_key(|s| s.market_id);
	next.refresh_primary_star_class();
	next.validate()?;
	Ok(next)
}
