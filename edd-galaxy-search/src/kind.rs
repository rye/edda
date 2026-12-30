//! The kinds of searches near a point.
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// A kind of search near a point.
///
/// Its text is the name in requests, in stored evidence and in reports, for example
/// `carrier-materials`. Each kind has its own type of filter and its own function.
// In the order of their names, which reports are sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchKind {
	/// [`find_bodies`](crate::find_bodies) with a [`BodySearch`](crate::BodySearch).
	Bodies,
	/// [`find_carrier_materials`](crate::find_carrier_materials) with a
	/// [`CarrierMaterialSearch`](crate::CarrierMaterialSearch).
	CarrierMaterials,
	/// [`find_changes`](crate::find_changes) with a
	/// [`ChangeSearch`](crate::ChangeSearch).
	Changes,
	/// [`find_colonies`](crate::find_colonies) with a
	/// [`ColonySearch`](crate::ColonySearch).
	Colonies,
	/// [`search_hotspots`](crate::search_hotspots) with a
	/// [`HotspotSearch`](crate::HotspotSearch).
	Hotspots,
	/// [`find_markets`](crate::find_markets) with a
	/// [`MarketSearch`](crate::MarketSearch).
	Markets,
	/// [`search_materials`](crate::search_materials) with a
	/// [`MaterialSearch`](crate::MaterialSearch).
	Materials,
	/// [`find_opportunities`](crate::find_opportunities) with a
	/// [`OpportunitySearch`](crate::OpportunitySearch).
	Opportunities,
	/// [`find_stations`](crate::find_stations) with a
	/// [`StationSearch`](crate::StationSearch).
	Stations,
	/// [`find_systems`](crate::find_systems) with a
	/// [`SystemSearch`](crate::SystemSearch).
	Systems,
	/// [`find_trades`](crate::find_trades) with a [`TradeSearch`](crate::TradeSearch).
	Trades,
}

impl SearchKind {
	/// Every kind, in the order of their names.
	pub const ALL: [Self; 11] = [
		Self::Bodies,
		Self::CarrierMaterials,
		Self::Changes,
		Self::Colonies,
		Self::Hotspots,
		Self::Markets,
		Self::Materials,
		Self::Opportunities,
		Self::Stations,
		Self::Systems,
		Self::Trades,
	];

	/// The name in requests, such as `carrier-materials`.
	#[must_use]
	pub const fn name(self) -> &'static str {
		match self {
			Self::Bodies => "bodies",
			Self::CarrierMaterials => "carrier-materials",
			Self::Changes => "changes",
			Self::Colonies => "colonies",
			Self::Hotspots => "hotspots",
			Self::Markets => "markets",
			Self::Materials => "materials",
			Self::Opportunities => "opportunities",
			Self::Stations => "stations",
			Self::Systems => "systems",
			Self::Trades => "trades",
		}
	}

	/// The number of the way in which the search looks for its rows.
	///
	/// It changes when the search works in another way. Measurements that
	/// [`qualify`](crate::qualify) has of the kind count only for the number that they
	/// were made with.
	//
	// Raise the number when a change can alter what a request costs: other statements,
	// steps, strategies, limits or a new index. All evidence for the kind is void from
	// then on, until somebody measures again.
	#[must_use]
	pub const fn strategy_revision(self) -> u32 {
		match self {
			// Distance ties of systems now sort by system address before the limit. Wide
			// value rankings of bodies can probe for and use body_value_best.
			Self::Bodies | Self::Systems => 2,
			Self::CarrierMaterials
			| Self::Changes
			| Self::Colonies
			| Self::Hotspots
			| Self::Markets
			| Self::Materials
			| Self::Opportunities
			| Self::Stations
			| Self::Trades => 1,
		}
	}

	/// Whether a search of this kind can go on where an earlier one ended, see
	/// [`Checkpoint`](crate::Checkpoint).
	///
	/// Some filters prevent it. [`obstacle`](crate::obstacle) says that for one request.
	#[must_use]
	pub const fn is_resumable(self) -> bool {
		match self {
			Self::Bodies
			| Self::CarrierMaterials
			| Self::Colonies
			| Self::Markets
			| Self::Stations
			| Self::Systems => true,
			Self::Changes
			| Self::Hotspots
			| Self::Materials
			| Self::Opportunities
			| Self::Trades => false,
		}
	}
}

impl fmt::Display for SearchKind {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.pad(self.name())
	}
}

impl FromStr for SearchKind {
	type Err = UnknownSearchKind;

	fn from_str(name: &str) -> Result<Self, Self::Err> {
		Self::ALL
			.into_iter()
			.find(|kind| kind.name() == name)
			.ok_or(UnknownSearchKind)
	}
}

/// A name that no [`SearchKind`] has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("there is no such search near a point")]
pub struct UnknownSearchKind;

/// Does something with the type of the filter of a kind of search.
macro_rules! by_kind {
	($kind:expr, $Filter:ident => $then:expr) => {
		match $kind {
			$crate::SearchKind::Bodies => by_kind!(@ $Filter = $crate::BodySearch, $then),
			$crate::SearchKind::CarrierMaterials => {
				by_kind!(@ $Filter = $crate::CarrierMaterialSearch, $then)
			}
			$crate::SearchKind::Changes => by_kind!(@ $Filter = $crate::ChangeSearch, $then),
			$crate::SearchKind::Colonies => by_kind!(@ $Filter = $crate::ColonySearch, $then),
			$crate::SearchKind::Hotspots => by_kind!(@ $Filter = $crate::HotspotSearch, $then),
			$crate::SearchKind::Markets => by_kind!(@ $Filter = $crate::MarketSearch, $then),
			$crate::SearchKind::Materials => by_kind!(@ $Filter = $crate::MaterialSearch, $then),
			$crate::SearchKind::Opportunities => {
				by_kind!(@ $Filter = $crate::OpportunitySearch, $then)
			}
			$crate::SearchKind::Stations => by_kind!(@ $Filter = $crate::StationSearch, $then),
			$crate::SearchKind::Systems => by_kind!(@ $Filter = $crate::SystemSearch, $then),
			$crate::SearchKind::Trades => by_kind!(@ $Filter = $crate::TradeSearch, $then),
		}
	};
	(@ $Filter:ident = $type:ty, $then:expr) => {{
		type $Filter = $type;
		$then
	}};
}
pub(crate) use by_kind;

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_kind_has_one_name_everywhere() {
		for kind in SearchKind::ALL {
			let name = kind.name();
			assert_eq!(name.parse(), Ok(kind));
			assert_eq!(kind.to_string(), name);
			assert_eq!(serde_json::to_value(kind).unwrap(), name);
			assert_eq!(serde_json::from_value(name.into()).ok(), Some(kind));
		}
		assert_eq!("terms".parse::<SearchKind>(), Err(UnknownSearchKind));
	}

	#[test]
	fn kinds_sort_by_their_names() {
		assert!(SearchKind::ALL.is_sorted());
		assert!(SearchKind::ALL.map(SearchKind::name).is_sorted());
	}
}
