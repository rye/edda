//! What a caller asks for, and the cursor that continues a search. A cursor grants no
//! access.
use anyhow::{Context, Result, ensure};
use edd_domain::{PositionLy, SystemAddress};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The longest cursor that [`search_material`](crate::search_material) accepts, in bytes.
///
/// It also never returns a longer one.
pub const MAX_CURSOR_BYTES: usize = 2048;

/// Limits on the bodies of a [`MaterialQuery`].
///
/// Bounds are inclusive. A body whose value is not known does not match a bound on that
/// value. In JSON a missing field means `None`, also for [`landable`](Self::landable).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MaterialFilters {
	/// The least share of the material in the surface, in percent from 0 to 100.
	pub min_material_percent: Option<f64>,
	/// Whether a ship can land on the body.
	///
	/// [`Default`] sets `Some(true)`. `Some(false)` finds only bodies that are known not
	/// to be landable. `None` finds all, also those of which it is not known.
	pub landable: Option<bool>,
	/// The lowest surface temperature in kelvins.
	pub min_temperature_k: Option<f64>,
	/// The highest surface temperature in kelvins.
	pub max_temperature_k: Option<f64>,
	/// The least distance from the star at which ships arrive, in light-seconds.
	pub min_arrival_distance_ls: Option<f64>,
	/// The greatest distance from the star at which ships arrive, in light-seconds.
	pub max_arrival_distance_ls: Option<f64>,
}
impl Default for MaterialFilters {
	fn default() -> Self {
		Self {
			min_material_percent: None,
			landable: Some(true),
			min_temperature_k: None,
			max_temperature_k: None,
			min_arrival_distance_ls: None,
			max_arrival_distance_ls: None,
		}
	}
}
impl MaterialFilters {
	/// Checks the filters without a database. The search does this too.
	///
	/// # Errors
	///
	/// Returns an error if a bound is negative or not finite, if the percentage is above
	/// 100, or if a minimum exceeds its maximum.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.min_material_percent
				.is_none_or(|n| n.is_finite() && (0.0..=100.0).contains(&n)),
			"minimum material percentage must be 0..100"
		);
		for (lo, hi, field) in [
			(
				self.min_temperature_k,
				self.max_temperature_k,
				"temperature",
			),
			(
				self.min_arrival_distance_ls,
				self.max_arrival_distance_ls,
				"arrival distance",
			),
		] {
			ensure!(
				lo.is_none_or(|n| n.is_finite() && n >= 0.0)
					&& hi.is_none_or(|n| n.is_finite() && n >= 0.0),
				"{field} bounds must be finite and nonnegative"
			);
			ensure!(
				!matches!((lo, hi), (Some(a), Some(b)) if a>b),
				"{field} minimum exceeds maximum"
			);
		}
		Ok(())
	}
	fn normalized(&self) -> Self {
		Self {
			min_material_percent: self.min_material_percent.map(zero),
			landable: self.landable,
			min_temperature_k: self.min_temperature_k.map(zero),
			max_temperature_k: self.max_temperature_k.map(zero),
			min_arrival_distance_ls: self.min_arrival_distance_ls.map(zero),
			max_arrival_distance_ls: self.max_arrival_distance_ls.map(zero),
		}
	}
}
/// A search for bodies with one material around a point.
///
/// Any values can be put in. [`search_material`](crate::search_material) checks them.
#[derive(Debug, Clone)]
pub struct MaterialQuery {
	/// The middle of the search, in the game's galactic coordinates.
	pub center: PositionLy,
	/// How far a system may be from the center, in light-years from 0 to 1,000.
	pub radius_ly: f64,
	/// The name of the material as in the journal of the game, for example `polonium`.
	///
	/// The search ignores case. It accepts 1 to 64 ASCII letters and underscores, and
	/// does not check that such a material exists. An unknown one finds nothing.
	pub material: String,
	/// How many bodies a page has at most, from 1 to 100.
	pub limit: u32,
	/// What else a body must be like.
	pub filters: MaterialFilters,
	/// Where to go on: the [`next_cursor`](crate::MaterialPage::next_cursor) of the page
	/// before.
	///
	/// `None` starts at the first page. Apart from this field and
	/// [`resolved_center_generation`](Self::resolved_center_generation), the query must
	/// be the same as for the page before, also in its page size.
	pub cursor: Option<String>,
	/// The catalog generation in which the position of the center was looked up.
	///
	/// Set it if the center is a system of the catalog. The search then fails with
	/// [`QueryError::CenterResolutionStale`](crate::QueryError::CenterResolutionStale) if
	/// the catalog has changed since the lookup. `None` means that the center came from
	/// somewhere else, and nothing is checked.
	pub resolved_center_generation: Option<i64>,
}
impl MaterialQuery {
	/// Makes a query for the first page, for landable bodies and without other filters.
	///
	/// Nothing is checked here.
	#[must_use]
	pub fn new(center: PositionLy, radius_ly: f64, material: &str, limit: u32) -> Self {
		Self {
			center,
			radius_ly,
			material: material.into(),
			limit,
			filters: MaterialFilters::default(),
			cursor: None,
			resolved_center_generation: None,
		}
	}
	pub(crate) fn normalized(&self) -> Result<Self> {
		self.center.validate()?;
		ensure!(
			self.radius_ly.is_finite() && (0.0..=1000.0).contains(&self.radius_ly),
			"radius must be 0..1000 ly"
		);
		ensure!((1..=100).contains(&self.limit), "limit must be 1..100");
		ensure!(
			!self.material.is_empty()
				&& self.material.len() <= 64
				&& self
					.material
					.bytes()
					.all(|b| b.is_ascii_alphabetic() || b == b'_'),
			"invalid material key"
		);
		self.filters.validate()?;
		ensure!(
			self.resolved_center_generation
				.is_none_or(|generation| generation >= 0),
			"invalid public center generation"
		);
		ensure!(
			self.cursor
				.as_ref()
				.is_none_or(|s| !s.is_empty() && s.len() <= MAX_CURSOR_BYTES),
			"invalid bounded search cursor"
		);
		Ok(Self {
			center: PositionLy {
				x: zero(self.center.x),
				y: zero(self.center.y),
				z: zero(self.center.z),
			},
			radius_ly: zero(self.radius_ly),
			material: self.material.to_ascii_lowercase(),
			limit: self.limit,
			filters: self.filters.normalized(),
			cursor: self.cursor.clone(),
			resolved_center_generation: self.resolved_center_generation,
		})
	}
	pub(crate) fn fingerprint(&self) -> Result<String> {
		// Continuation position/generation is deliberately excluded, so pages
		// suggest the same bounded hydration intent rather than one per page.
		Ok(format!(
			"{:x}",
			Sha256::digest(serde_json::to_vec(&(
				"material-query-v2",
				self.center,
				self.radius_ly,
				&self.material,
				self.limit,
				&self.filters
			))?)
		))
	}
}
fn zero(value: f64) -> f64 {
	if value == 0.0 { 0.0 } else { value }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cursor {
	version: u8,
	query_sha256: String,
	pub catalog_generation: i64,
	distance_bits: u64,
	percent_bits: u64,
	pub system_address: String,
	pub game_body_id: i64,
}
impl Cursor {
	pub(crate) fn new(
		query_sha256: String,
		catalog_generation: i64,
		body: &crate::MaterialBody,
	) -> Self {
		Self {
			version: 1,
			query_sha256,
			catalog_generation,
			distance_bits: body.distance_ly.to_bits(),
			percent_bits: body.material_percent.to_bits(),
			system_address: body.system_address.clone(),
			game_body_id: body.game_body_id,
		}
	}
	pub(crate) fn distance(&self) -> f64 {
		f64::from_bits(self.distance_bits)
	}
	pub(crate) fn percent(&self) -> f64 {
		f64::from_bits(self.percent_bits)
	}
	pub(crate) fn encode(&self) -> Result<String> {
		use std::fmt::Write;
		let raw = serde_json::to_vec(self)?;
		let mut encoded = String::with_capacity(raw.len() * 2 + 6);
		encoded.push_str("edda1.");
		for byte in raw {
			write!(encoded, "{byte:02x}")?;
		}
		ensure!(
			encoded.len() <= MAX_CURSOR_BYTES,
			"search cursor exceeds bound"
		);
		Ok(encoded)
	}
	pub(crate) fn decode(encoded: &str, query: &MaterialQuery, fingerprint: &str) -> Result<Self> {
		ensure!(
			encoded.len() <= MAX_CURSOR_BYTES,
			"search cursor exceeds bound"
		);
		let hex = encoded
			.strip_prefix("edda1.")
			.context("unsupported search cursor")?;
		let raw = decode_hex(hex).context("malformed search cursor")?;
		let value: Self = serde_json::from_slice(&raw).context("malformed search cursor")?;
		ensure!(
			value.version == 1 && value.query_sha256 == fingerprint,
			crate::QueryError::CursorQueryMismatch
		);
		ensure!(
			value.catalog_generation >= 0
				&& value.distance().is_finite()
				&& (0.0..=query.radius_ly).contains(&value.distance())
				&& value.percent().is_finite()
				&& (0.0..=100.0).contains(&value.percent())
				&& value.game_body_id >= 0,
			"invalid search cursor sort position"
		);
		value
			.system_address
			.parse::<SystemAddress>()
			.context("invalid cursor system address")?;
		Ok(value)
	}
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
	let digit = |byte: u8| char::from(byte).to_digit(16);
	let (pairs, []) = hex.as_bytes().as_chunks::<2>() else {
		return None;
	};
	pairs
		.iter()
		.map(|&[high, low]| u8::try_from((digit(high)? << 4) | digit(low)?).ok())
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn hex_takes_both_cases_and_only_whole_bytes() {
		assert_eq!(decode_hex("00aFfa"), Some(vec![0, 0xaf, 0xfa]));
		for malformed in ["0", "0g", "+1", "ü"] {
			assert_eq!(decode_hex(malformed), None);
		}
	}

	#[test]
	fn cursors_issued_before_the_rename_still_decode() -> Result<()> {
		let issued = concat!(
			"edda1.7b2276657273696f6e223a312c2271756572795f736861323536223a226161616161616161",
			"61616161616161616161616161616161616161616161616161616161616161616161616161616161",
			"61616161616161616161616161616161222c22636174616c6f675f67656e65726174696f6e223a37",
			"2c2264697374616e63655f62697473223a343631323831313931383333343233303532382c227065",
			"7263656e745f62697473223a343630393433343231383631333730323635362c2273797374656d5f",
			"61646472657373223a223432222c2267616d655f626f64795f6964223a337d",
		);
		let origin = PositionLy {
			x: 0.0,
			y: 0.0,
			z: 0.0,
		};
		let query = MaterialQuery::new(origin, 5.0, "polonium", 100);
		let cursor = Cursor::decode(issued, &query, &"a".repeat(64))?;
		assert_eq!(cursor.system_address, "42");
		assert_eq!(cursor.encode()?, issued);
		Ok(())
	}
}
