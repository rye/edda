//! Bounded, typed detail updates for one system, independent of its residency.
use super::{
	Extensions, MAX_SYSTEM_BYTES, SystemAddress, SystemDetails, SystemKey, SystemMetadata, Value,
	encoded_bytes, read, reconcile_details,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PendingSystemUpdate {
	source_position: u64,
	delta: SystemDetails,
}

impl PendingSystemUpdate {
	/// Wrap a canonical delta. Omitted fields and members leave existing facts
	/// intact. The reducer derives primary-star classification from body facts.
	///
	/// Source position is the stable sequence of a record in one configured
	/// capture stream (for EDDN, a queue sequence). The caller binds stream
	/// identity and reuses the position when retrying a record.
	///
	/// # Errors
	/// Returns an error if the delta is invalid or exceeds the encoded size limit.
	pub fn new(source_position: u64, delta: SystemDetails) -> Result<Self> {
		delta.validate()?;
		Self::bounded(source_position, delta)
	}

	fn bounded(source_position: u64, delta: SystemDetails) -> Result<Self> {
		let update = Self {
			source_position,
			delta,
		};
		update.encoded_len()?;
		Ok(update)
	}

	#[must_use]
	pub fn key(&self) -> SystemKey {
		self.delta.key
	}

	/// Greatest included source position. This does not certify a contiguous
	/// consumed prefix or identify every included record.
	#[must_use]
	pub fn source_position(&self) -> u64 {
		self.source_position
	}

	/// # Errors
	/// Returns an error if the update cannot be encoded within the size limit.
	pub fn encoded_len(&self) -> Result<usize> {
		encoded_bytes(self, MAX_SYSTEM_BYTES).context("encoding pending system update")
	}

	/// Convert a legacy system row with expanded field provenance.
	///
	/// # Errors
	/// Returns an error if the row or its provenance cannot form a bounded delta.
	pub fn from_system_overlay(
		key: SystemKey,
		source_position: u64,
		data: &Value,
		provenance: &Value,
	) -> Result<Self> {
		let mut delta = empty_delta(key);
		delta.metadata = read::project_system_metadata_overlay(key, data, provenance)?;
		Self::new(source_position, delta)
	}

	/// Convert a legacy body row with expanded field provenance.
	///
	/// # Errors
	/// Returns an error if the row or its provenance cannot form a bounded delta.
	pub fn from_body_overlay(
		key: SystemKey,
		id: SystemAddress,
		source_position: u64,
		data: &Value,
		provenance: &Value,
	) -> Result<Self> {
		read::check_overlay_world(key, data)?;
		let mut body = read::project_body_overlay(key, id, data, provenance)?;
		if body.identity_support.is_empty() {
			body.identity_support = read::overlay_key_support(data, provenance)?;
		}
		let mut delta = empty_delta(key);
		delta.bodies.push(body);
		Self::new(source_position, delta)
	}

	/// Convert a legacy station row with expanded field provenance. A station
	/// recorded in another system yields no update for this system.
	///
	/// # Errors
	/// Returns an error if the row or its provenance cannot form a bounded delta.
	pub fn from_station_overlay(
		key: SystemKey,
		market_id: SystemAddress,
		source_position: u64,
		data: &Value,
		provenance: &Value,
	) -> Result<Option<Self>> {
		let Some(mut station) = read::project_station_overlay(key, market_id, data, provenance)?
		else {
			return Ok(None);
		};
		if station.identity_support.is_empty() {
			station.identity_support = read::overlay_key_support(data, provenance)?;
		}
		let mut delta = empty_delta(key);
		delta.stations.push(station);
		Ok(Some(Self::new(source_position, delta)?))
	}

	/// Merge typed deltas from the same capture stream. Positions track progress;
	/// the reducer still processes lower positions and replays by observation rank.
	/// Any error leaves both inputs available to the caller for deferral.
	///
	/// # Errors
	/// Returns an error if the inputs cannot be reconciled within the update limits.
	pub fn coalesce(&self, incoming: &Self) -> Result<Self> {
		let delta = reconcile_details(&self.delta, &incoming.delta)
			.context("coalescing pending system updates")?;
		Self::bounded(self.source_position.max(incoming.source_position), delta)
	}

	/// # Errors
	/// Returns an error if the update cannot be reconciled with the supplied details.
	pub fn apply(&self, details: &SystemDetails) -> Result<SystemDetails> {
		reconcile_details(details, &self.delta)
	}
}

impl<'de> Deserialize<'de> for PendingSystemUpdate {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		#[serde(deny_unknown_fields)]
		struct Wire {
			source_position: u64,
			delta: SystemDetails,
		}

		let wire = Wire::deserialize(deserializer)?;
		Self::new(wire.source_position, wire.delta).map_err(serde::de::Error::custom)
	}
}

fn empty_delta(key: SystemKey) -> SystemDetails {
	SystemDetails {
		key,
		metadata: SystemMetadata {
			primary_star_class: None,
			primary_star_class_ambiguous: false,
			population: None,
			allegiance: None,
			government: None,
			extensions: Extensions::new(),
		},
		bodies: vec![],
		stations: vec![],
	}
}
