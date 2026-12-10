//! Private key/uncertainty contract for a future authority-bound context index.
//! This module creates no prefix certification, source port or normalization.
use anyhow::{Context, Result};
use edda_galaxy_contract::{SystemAddress, normalized_time, semantic_hash};
use serde::{
	Deserialize,
	de::{self, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use std::{fmt, str::FromStr};

const VERSION: &str = "edda-companion-context-key-v1";
pub(super) fn fingerprint() -> Result<String> {
	semantic_hash(&(
		VERSION,
		edda_galaxy_contract::contract_fingerprint()?,
		edda_galaxy_contract::bound_source!("market_context_keys.rs"),
		include_str!("market_context_candidate.rs"),
		include_str!("../../edda-journal-protocol/src/lib.rs"),
		include_str!("../../edda-journal-protocol/src/companion_context.rs"),
		edda_journal_protocol::MARKET_CONTEXT_MAPPING_REVISION,
	))
}
/// Deliberately no world/system: those are competing proof outcomes, not filters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct LookupKey {
	market: SystemAddress,
	instant: String,
}
impl LookupKey {
	pub(super) fn components(&self) -> (SystemAddress, &str) {
		(self.market, &self.instant)
	}
	pub(super) fn new(market: SystemAddress, instant: &str) -> Result<Self> {
		Ok(Self {
			market,
			instant: normalized_time(Some(instant))?.context("missing original instant")?,
		})
	}
}
/// Missing components mean wildcard uncertainty, never absent evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Uncertainty {
	market: Option<SystemAddress>,
	instant: Option<String>,
}
impl Uncertainty {
	pub(super) fn components(&self) -> (Option<SystemAddress>, Option<&str>) {
		(self.market, self.instant.as_deref())
	}
	pub(super) fn can_match(&self, key: &LookupKey) -> bool {
		self.market.is_none_or(|m| m == key.market)
			&& self.instant.as_ref().is_none_or(|t| t == &key.instant)
	}
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Classification {
	NotMarket,
	Market(LookupKey),
	Uncertain(Uncertainty),
}
// Retain at most 128 scalar bytes. Complex or oversized values are consumed with
// IgnoredAny and classified uncertain; never allocate their complete Value tree.
#[derive(Debug)]
enum Scalar {
	Text(String),
	Unsigned(u64),
	Other,
}
impl<'de> Deserialize<'de> for Scalar {
	fn deserialize<D: de::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
		struct ScalarVisitor;
		impl<'de> Visitor<'de> for ScalarVisitor {
			type Value = Scalar;
			fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
				f.write_str("bounded source scalar")
			}
			fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Scalar, E> {
				Ok(if v.len() <= 128 {
					Scalar::Text(v.into())
				} else {
					Scalar::Other
				})
			}
			fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Scalar, E> {
				Ok(Scalar::Unsigned(v))
			}
			fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<Scalar, E> {
				Ok(Scalar::Other)
			}
			fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Scalar, E> {
				Ok(Scalar::Other)
			}
			fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<Scalar, E> {
				Ok(Scalar::Other)
			}
			fn visit_unit<E: de::Error>(self) -> std::result::Result<Scalar, E> {
				Ok(Scalar::Other)
			}
			fn visit_seq<A: SeqAccess<'de>>(
				self,
				mut a: A,
			) -> std::result::Result<Scalar, A::Error> {
				while a.next_element::<IgnoredAny>()?.is_some() {}
				Ok(Scalar::Other)
			}
			fn visit_map<A: MapAccess<'de>>(
				self,
				mut a: A,
			) -> std::result::Result<Scalar, A::Error> {
				while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
				Ok(Scalar::Other)
			}
		}
		d.deserialize_any(ScalarVisitor)
	}
}
#[derive(Deserialize)]
struct Keys {
	event: Option<Scalar>,
	timestamp: Option<Scalar>,
	#[serde(rename = "MarketID")]
	market: Option<Scalar>,
}
fn market(value: Option<&Scalar>) -> Option<SystemAddress> {
	match value {
		Some(Scalar::Unsigned(n)) => Some(SystemAddress::new(*n)),
		Some(Scalar::Text(s)) if s.len() <= 20 => SystemAddress::from_str(s).ok(),
		_ => None,
	}
}
fn instant(value: Option<&Scalar>) -> Option<String> {
	match value {
		Some(Scalar::Text(s)) if s.len() <= 64 => normalized_time(Some(s)).ok().flatten(),
		_ => None,
	}
}
fn wildcard() -> Classification {
	Classification::Uncertain(Uncertainty {
		market: None,
		instant: None,
	})
}
/// Classifies one exact UTF-8 complete journal line. Caller must FIRST verify its
/// authority/hash/sequence; no completeness or trust is created by parsing it.
pub(super) fn classify(raw: &str) -> Classification {
	if raw.len() > edda_journal_protocol::MAX_RECORD_BYTES
		|| !raw.ends_with('\n')
		|| raw[..raw.len() - 1].contains('\n')
		|| !raw
			.trim_start_matches([' ', '\t', '\r', '\n'])
			.starts_with('{')
	{
		return wildcard();
	}
	let Ok(keys) = serde_json::from_str::<Keys>(raw) else {
		return wildcard();
	};
	let market = market(keys.market.as_ref());
	let instant = instant(keys.timestamp.as_ref());
	match keys.event.as_ref() {
		Some(Scalar::Text(event)) if event == "Market" => match (market, instant) {
			(Some(market), Some(instant)) => Classification::Market(LookupKey { market, instant }),
			(market, instant) => Classification::Uncertain(Uncertainty { market, instant }),
		},
		Some(Scalar::Text(event)) if super::market_context_candidate::known_non_market(event) => {
			Classification::NotMarket
		}
		_ => Classification::Uncertain(Uncertainty { market, instant }),
	}
}
#[cfg(test)]
#[path = "market_context_keys_tests.rs"]
mod tests;
