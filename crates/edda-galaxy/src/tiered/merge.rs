use super::*;
use serde::Serialize;

pub(super) fn optional<T: Serialize + Clone>(
	current: &mut Option<Fact<T>>,
	incoming: &Option<Fact<T>>,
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
	for (namespace, fields) in incoming {
		for (field, value) in fields {
			let target = current.entry(namespace.clone()).or_default();
			if let Some(target) = target.get_mut(field) {
				for observation in &value.observations {
					target.observe(observation.clone())?;
				}
			} else {
				target.insert(field.clone(), value.clone());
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
	current.name = name.value.clone();
	current.position_ly = position.value;
	evidence.name = stamp(&name);
	evidence.position = stamp(&position);
	optional(
		&mut evidence.source_coordinates,
		&incoming_evidence.source_coordinates,
	)?;
	current.validate()
}
fn remap(stations: &mut [StationDetail], from: &BodyIdentity, to: &BodyIdentity) {
	for station in stations {
		if let Some(parent) = &mut station.parent_body
			&& &parent.value == from
		{
			parent.value = to.clone();
		}
	}
}

/// Reconcile on a clone, so alias conflicts, caps and validation never publish a
/// partial update. Both database writes and adapter fixtures use this reducer.
pub fn reconcile_details(
	current: &SystemDetails,
	incoming: &SystemDetails,
) -> Result<SystemDetails> {
	current.validate()?;
	incoming.validate()?;
	ensure!(current.key == incoming.key, "cross-system detail merge");
	let mut next = current.clone();
	let mut incoming = incoming.clone();
	optional(&mut next.metadata.population, &incoming.metadata.population)?;
	optional(&mut next.metadata.allegiance, &incoming.metadata.allegiance)?;
	optional(&mut next.metadata.government, &incoming.metadata.government)?;
	extensions(&mut next.metadata.extensions, &incoming.metadata.extensions)?;
	for mut body in incoming.bodies {
		let index = next
			.bodies
			.iter()
			.position(|b| b.identity == body.identity)
			.or_else(|| {
				body.body_address.and_then(|address| {
					next.bodies
						.iter()
						.position(|b| b.body_address == Some(address))
				})
			});
		if let Some(index) = index {
			let target = &mut next.bodies[index];
			if target.identity != body.identity {
				match (&target.identity, &body.identity) {
					(BodyIdentity::BodyAddress(_), BodyIdentity::GameBodyId(_)) => {
						remap(&mut next.stations, &target.identity, &body.identity);
						target.identity = body.identity.clone();
					}
					(BodyIdentity::GameBodyId(_), BodyIdentity::BodyAddress(_)) => {
						remap(&mut incoming.stations, &body.identity, &target.identity);
						body.identity = target.identity.clone();
					}
					_ => anyhow::bail!("conflicting body alias witness"),
				}
			}
			if let (Some(a), Some(b)) = (target.body_address, body.body_address) {
				ensure!(a == b, "conflicting body address alias");
			}
			target.body_address = target.body_address.or(body.body_address);
			target.identity_support.extend(body.identity_support);
			optional(&mut target.name, &body.name)?;
			optional(&mut target.body_type, &body.body_type)?;
			optional(&mut target.sub_type, &body.sub_type)?;
			optional(&mut target.main_star, &body.main_star)?;
			optional(&mut target.spectral_class, &body.spectral_class)?;
			optional(&mut target.landable, &body.landable)?;
			optional(&mut target.temperature_k, &body.temperature_k)?;
			optional(&mut target.materials_percent, &body.materials_percent)?;
			optional(&mut target.parents, &body.parents)?;
			extensions(&mut target.extensions, &body.extensions)?;
		} else {
			next.bodies.push(body);
		}
	}
	for station in incoming.stations {
		if let Some(target) = next
			.stations
			.iter_mut()
			.find(|s| s.market_id == station.market_id)
		{
			target.identity_support.extend(station.identity_support);
			optional(&mut target.parent_body, &station.parent_body)?;
			optional(&mut target.name, &station.name)?;
			optional(&mut target.station_type, &station.station_type)?;
			optional(
				&mut target.carrier_docking_access,
				&station.carrier_docking_access,
			)?;
			optional(&mut target.services, &station.services)?;
			extensions(&mut target.extensions, &station.extensions)?;
		} else {
			next.stations.push(station);
		}
	}
	next.bodies.sort_by(|a, b| a.identity.cmp(&b.identity));
	next.stations.sort_by_key(|s| s.market_id);
	next.refresh_primary_star_class();
	next.validate()?;
	Ok(next)
}
