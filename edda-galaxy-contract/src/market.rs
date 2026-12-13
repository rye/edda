//! One market observation model and reconciliation path for every source.
use crate::{
	Fact, MARKET_MAX_AGE_SECONDS, SystemAddress, SystemKey, World, compare_observation_rank,
	normalized_time, semantic_hash,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, TimeDelta};
pub use edda_domain::query::CommoditySide;
use edda_domain::query::{PadSize, default_min_demand, is_default_min_demand};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Existing application query, after explicit/confirmed centre resolution.
/// No origin, source-visibility or alternate-pool selector exists.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommodityQuery {
	pub commodity: String,
	pub center_ly: [f64; 3],
	pub radius_ly: f64,
	pub limit: u32,
	pub min_stock: u64,
	#[serde(default, skip_serializing_if = "CommoditySide::is_buy")]
	pub side: CommoditySide,
	#[serde(
		default = "default_min_demand",
		skip_serializing_if = "is_default_min_demand"
	)]
	pub min_demand: u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub quantity: Option<u64>,
	pub max_age_seconds: Option<u64>,
	pub include_carriers: bool,
	/// Minimum landing pad size. Requires observed pad counts unless inference is enabled.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_pad: Option<PadSize>,
	/// Allow station-type inference to satisfy the pad filter when observed counts are missing.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub allow_inferred_pads: bool,
	/// Maximum arrival distance in light seconds. Excludes unknown distances when set.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_arrival_ls: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketKey {
	pub world: World,
	pub market_id: SystemAddress,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommodityValues {
	pub stock: Option<u64>,
	pub demand: Option<u64>,
	pub buy_price: Option<u64>,
	pub sell_price: Option<u64>,
	/// Source-namespaced unsupported market fields; this is market lifecycle data.
	pub extensions: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommoditySnapshot {
	/// An explicitly supplied complete commodity list. Empty is authoritative.
	/// Missing/null source lists produce no snapshot, rather than an empty map.
	pub commodities: BTreeMap<String, CommodityValues>,
	pub extensions: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketObservation {
	pub key: MarketKey,
	pub location: SystemKey,
	pub snapshot: Fact<CommoditySnapshot>,
}

impl MarketObservation {
	/// The head key already scopes world/market/kind/time. Names belong only to
	/// independently reconciled `MarketContext` and cannot alter snapshot identity.
	///
	/// # Errors
	/// Returns an error if the snapshot cannot be serialized for hashing.
	pub fn payload_digest(&self) -> Result<String> {
		semantic_hash(&(self.location, &self.snapshot.value))
	}
}

/// Dump shipyard/outfitting snapshots are kept outside regional chunks too.
/// V1 retains their source-specific payloads without inventing a shared module
/// registry or adding another commodity-query path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuxiliaryMarketKind {
	Shipyard,
	Outfitting,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuxiliaryMarketObservation {
	pub key: MarketKey,
	pub kind: AuxiliaryMarketKind,
	pub location: SystemKey,
	pub snapshot: Fact<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
	tag = "kind",
	content = "observation",
	rename_all = "snake_case",
	deny_unknown_fields
)]
pub enum CommerceObservation {
	Commodity(MarketObservation),
	Auxiliary(AuxiliaryMarketObservation),
	Context(MarketContext),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketContext {
	pub key: MarketKey,
	pub name: Option<Fact<String>>,
	pub station_type: Option<Fact<String>>,
	pub carrier_docking_access: Option<Fact<String>>,
	pub location: Option<Fact<SystemKey>>,
}

impl MarketContext {
	/// # Errors
	/// Returns an error if context facts or supporting records violate the market context contract.
	pub fn validate(&self) -> Result<()> {
		for value in [&self.name, &self.station_type, &self.carrier_docking_access]
			.into_iter()
			.flatten()
		{
			value.validate()?;
		}
		if let Some(location) = &self.location {
			location.validate()?;
			ensure!(
				location.value.world == self.key.world,
				"cross-world market context"
			);
		}
		Ok(())
	}
	/// Display and position observations reconcile independently of inventory.
	/// A missing name preserves a known name, without touching the head/marker.
	///
	/// # Errors
	/// Returns an error if context facts cannot be validated or reconciled.
	pub fn reconcile(&mut self, incoming: &Self) -> Result<()> {
		fn merge<T: Serialize + Clone>(
			current: &mut Option<Fact<T>>,
			incoming: Option<&Fact<T>>,
		) -> Result<()> {
			if let Some(incoming) = incoming {
				if let Some(current) = current {
					current.reconcile(incoming)?;
				} else {
					*current = Some(incoming.clone());
				}
			}
			Ok(())
		}
		self.validate()?;
		incoming.validate()?;
		ensure!(self.key == incoming.key, "market context identity mismatch");
		let mut next = self.clone();
		merge(&mut next.name, incoming.name.as_ref())?;
		merge(&mut next.station_type, incoming.station_type.as_ref())?;
		merge(
			&mut next.carrier_docking_access,
			incoming.carrier_docking_access.as_ref(),
		)?;
		merge(&mut next.location, incoming.location.as_ref())?;
		next.validate()?;
		*self = next;
		Ok(())
	}
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketHead {
	pub key: MarketKey,
	pub observed_at: String,
	pub digest: String,
	pub payload: Option<MarketObservation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketPosition {
	pub key: MarketKey,
	pub location: Fact<SystemKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketDisposition {
	Applied,
	Equivalent,
	Older,
	Expired,
	Future,
	UnknownTime,
	EvictedReplay,
}

/// Persist this monotonic retention clock before deleting ordering markers.
/// Backward wall-clock movement must not make previously expired data eligible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketClock {
	pub high_water: String,
}
impl MarketClock {
	/// All snapshot kinds share this observation-age policy. Receipt clocks do
	/// not establish inventory freshness; a missing clock remains unknown.
	///
	/// # Errors
	/// Returns an error if the observed time or the clock's high-water timestamp is invalid.
	pub fn classify_observation(&self, observed_at: Option<&str>) -> Result<MarketDisposition> {
		self.validate()?;
		match normalized_time(observed_at)? {
			None => Ok(MarketDisposition::UnknownTime),
			Some(time) => self.eligible(&time),
		}
	}
	/// # Errors
	/// Returns an error if the clock high-water timestamp is invalid.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			normalized_time(Some(&self.high_water))?.as_deref() == Some(self.high_water.as_str()),
			"noncanonical market retention clock"
		);
		Ok(())
	}
	/// # Errors
	/// Returns an error if `now` cannot be parsed as a timestamp.
	pub fn new(now: &str) -> Result<Self> {
		Ok(Self {
			high_water: normalized_time(Some(now))?.context("missing market clock timestamp")?,
		})
	}
	/// # Errors
	/// Returns an error if `now` cannot be parsed as a timestamp.
	pub fn advance(&mut self, now: &str) -> Result<()> {
		self.validate()?;
		let now = normalized_time(Some(now))?.context("missing market clock timestamp")?;
		self.high_water = self.high_water.clone().max(now);
		Ok(())
	}
	fn eligible(&self, observed: &str) -> Result<MarketDisposition> {
		self.validate()?;
		let now = DateTime::parse_from_rfc3339(&self.high_water)?;
		let observed = DateTime::parse_from_rfc3339(observed)?;
		Ok(if observed > now {
			MarketDisposition::Future
		} else if observed <= now - TimeDelta::seconds(MARKET_MAX_AGE_SECONDS) {
			MarketDisposition::Expired
		} else {
			MarketDisposition::Applied
		})
	}
}

impl MarketHead {
	/// # Errors
	/// Returns an error if the snapshot, context, location, or retention marker is inconsistent.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			normalized_time(Some(&self.observed_at))?.as_deref() == Some(self.observed_at.as_str()),
			"noncanonical market ordering time"
		);
		ensure!(
			self.digest.len() == 64
				&& self
					.digest
					.bytes()
					.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
			"invalid market ordering hash"
		);
		if let Some(payload) = &self.payload {
			payload.snapshot.validate()?;
			ensure!(
				payload.key == self.key
					&& payload.location.world == self.key.world
					&& payload.snapshot.observed_at.as_deref() == Some(self.observed_at.as_str()),
				"market head/payload identity mismatch"
			);
			ensure!(
				payload.payload_digest()? == self.digest,
				"market head/payload hash mismatch"
			);
		}
		Ok(())
	}
	/// Historical payload insertion/deduplication is separate from this current
	/// head reducer. The database backend must apply this before stock/limit tests.
	///
	/// # Errors
	/// Returns an error if the incoming observation or recorded state is invalid or cannot be
	/// ranked.
	pub fn reconcile(
		current: Option<Self>,
		mut incoming: MarketObservation,
		clock: &MarketClock,
	) -> Result<(Option<Self>, MarketDisposition)> {
		incoming.snapshot.validate()?;
		ensure!(
			incoming.location.world == incoming.key.world,
			"cross-world market location"
		);
		if let Some(head) = &current {
			head.validate()?;
			ensure!(head.key == incoming.key, "market identity mismatch");
		}
		let Some(time) = normalized_time(incoming.snapshot.observed_at.as_deref())? else {
			return Ok((current, MarketDisposition::UnknownTime));
		};
		let eligible = clock.eligible(&time)?;
		if eligible != MarketDisposition::Applied {
			return Ok((current, eligible));
		}
		incoming.snapshot.observed_at = Some(time.clone());
		let digest = incoming.payload_digest()?;
		if let Some(mut head) = current {
			let rank = compare_observation_rank(
				Some(&head.observed_at),
				&head.digest,
				Some(&time),
				&digest,
			)?;
			if rank.is_lt() {
				return Ok((Some(head), MarketDisposition::Older));
			}
			if rank.is_eq() {
				if let Some(existing) = &mut head.payload {
					existing.snapshot.support.extend(incoming.snapshot.support);
					existing.snapshot.validate()?;
					return Ok((Some(head), MarketDisposition::Equivalent));
				}
				return Ok((Some(head), MarketDisposition::EvictedReplay));
			}
		}
		Ok((
			Some(Self {
				key: incoming.key,
				observed_at: time,
				digest,
				payload: Some(incoming),
			}),
			MarketDisposition::Applied,
		))
	}
	/// # Errors
	/// Returns an error if the market state or observation clock is invalid.
	pub fn current(&self, clock: &MarketClock) -> Result<Option<&MarketObservation>> {
		self.validate()?;
		if clock.eligible(&self.observed_at)? != MarketDisposition::Applied {
			return Ok(None);
		}
		Ok(self.payload.as_ref())
	}
	/// # Errors
	/// Returns an error if the market, position, or clock evidence cannot be validated or compared.
	pub fn current_at_position(
		&self,
		clock: &MarketClock,
		position: &MarketPosition,
	) -> Result<Option<&MarketObservation>> {
		position.location.validate()?;
		ensure!(
			position.key == self.key && position.location.value.world == self.key.world,
			"market position identity mismatch"
		);
		let Some(payload) = self.current(clock)? else {
			return Ok(None);
		};
		if payload.location != position.location.value {
			return Ok(None);
		}
		if let Some(time) = normalized_time(position.location.observed_at.as_deref())?
			&& time > self.observed_at
		{
			return Ok(None);
		}
		Ok(Some(payload))
	}
	pub fn evict_payload(&mut self) {
		self.payload = None;
	}
	/// # Errors
	/// Returns an error if the retained marker or clock has an invalid timestamp.
	pub fn marker_can_expire(&self, clock: &MarketClock) -> Result<bool> {
		self.validate()?;
		Ok(clock.eligible(&self.observed_at)? == MarketDisposition::Expired)
	}
}
