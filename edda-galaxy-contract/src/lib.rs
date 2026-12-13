//! Draft V1 shared interfaces and reference rules. No database or application
//! wiring. The contract gate remains open until the full package is reviewed.
use anyhow::{Result, ensure};
pub use edda_domain::PositionLy;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
mod region;
pub use region::region;
mod canonical;
pub use canonical::*;
mod envelope;
pub use envelope::*;
mod market;
pub use market::*;
mod interfaces;
pub use interfaces::*;

pub const VERSION: &str = "edda-tiered-galaxy-v1-draft-4";
pub const CLASSIFIER: &str = "ed-region-6c1191a58e1e593966f44f16235ab39d1ad24d84-rust-f64-v1";
pub const OVERALL_CEILING_BYTES: u64 = 236_990_713_146;
/// User-approved total for the single market lifecycle; no source/visibility split.
pub const MARKET_BUDGET_BYTES: u64 = 1_073_741_824;
pub const MARKET_MAX_AGE_SECONDS: i64 = 30 * 24 * 60 * 60;
pub const MARKET_IN_FLIGHT_BYTES: u64 = 64 * 1024 * 1024;
pub const MARKET_MAX_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;
pub const MARKET_MAX_BATCH_BYTES: usize = 8 * 1024 * 1024;
pub const MARKET_MAX_HEADS: u64 = 1_000_000;
pub const TICKS_PER_LY: i64 = 1024;
pub const ROOT_TICKS: i64 = 1 << 20;
pub const MAX_DEPTH: u8 = 20;
pub const SPLIT_SYSTEMS: usize = 1024;
pub const SPLIT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_SYSTEM_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CHUNK_BYTES: usize = 64 * 1024 * 1024;
/// Global locks precede all root locks, whose injective keys use a separate prefix.
pub const MARKET_ADVISORY_LOCK: i64 = 6_731_800_000;
pub const DIRECTORY_ADVISORY_LOCK: i64 = 6_731_800_001;

/// Rebuildable `import_seen` stores unsigned address bits in signed bigint.
/// Canonical authority continues to use decimal text, never this encoding.
#[must_use]
pub const fn address_bits(value: SystemAddress) -> i64 {
	i64::from_be_bytes(value.get().to_be_bytes())
}
#[must_use]
pub const fn address_from_bits(value: i64) -> SystemAddress {
	SystemAddress::new(u64::from_be_bytes(value.to_be_bytes()))
}

/// Reuses the existing unsigned value, with a strict canonical wire boundary.
/// Existing domain consumers intentionally retain their original parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SystemAddress(edda_domain::SystemAddress);
impl SystemAddress {
	#[must_use]
	pub const fn new(value: u64) -> Self {
		Self(edda_domain::SystemAddress::new(value))
	}
	#[must_use]
	pub const fn get(self) -> u64 {
		self.0.get()
	}
}
impl FromStr for SystemAddress {
	type Err = anyhow::Error;
	fn from_str(value: &str) -> Result<Self> {
		let address: edda_domain::SystemAddress = value.parse()?;
		ensure!(
			value == address.to_string(),
			"noncanonical unsigned identity"
		);
		Ok(Self(address))
	}
}
impl TryFrom<String> for SystemAddress {
	type Error = anyhow::Error;
	fn try_from(value: String) -> Result<Self> {
		value.parse()
	}
}
impl From<SystemAddress> for String {
	fn from(value: SystemAddress) -> String {
		value.0.to_string()
	}
}
impl fmt::Display for SystemAddress {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.0.fmt(f)
	}
}

fn strict_position<'de, D: serde::Deserializer<'de>>(
	d: D,
) -> std::result::Result<PositionLy, D::Error> {
	#[derive(Deserialize)]
	#[serde(deny_unknown_fields)]
	struct Wire {
		x: f64,
		y: f64,
		z: f64,
	}
	let p = Wire::deserialize(d)?;
	let p = PositionLy {
		x: p.x,
		y: p.y,
		z: p.z,
	};
	ticks(p).map_err(serde::de::Error::custom)?;
	Ok(p)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum World {
	Live,
	Legacy,
	Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemKey {
	pub world: World,
	pub address: SystemAddress,
}

/// The directory contains no mutable classification, membership or detail data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryEntry {
	pub key: SystemKey,
	pub name: String,
	#[serde(deserialize_with = "strict_position")]
	pub position_ly: PositionLy,
}

/// Semantic wire shape; SQL stores a shared descriptor/base stamp and sparse
/// per-field exceptions. Null fact values stand for stamps only, not deletion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryEvidence {
	pub name: Fact<()>,
	pub position: Fact<()>,
	pub source_coordinates: Option<Fact<serde_json::Value>>,
}
impl DirectoryEntry {
	/// # Errors
	/// Returns an error for an empty system name or invalid coordinates.
	pub fn validate(&self) -> Result<()> {
		ensure!(!self.name.is_empty(), "empty system name");
		ticks(self.position_ly)?;
		Ok(())
	}
}

/// Addressing alone uses ticks. Retained positions are not rounded to ticks.
/// Binary scaling is exact for finite f64s in the accepted coordinate range.
///
/// # Errors
/// Returns an error for non-finite coordinates or values outside ±10,000,000 Ly.
#[expect(
	clippy::cast_possible_truncation,
	reason = "floored coordinates are bounded to ±10,240,000,000 ticks"
)]
pub fn ticks(position: PositionLy) -> Result<[i64; 3]> {
	let values = [position.x, position.y, position.z];
	ensure!(
		values
			.iter()
			.all(|v| v.is_finite() && v.abs() <= 10_000_000.),
		"coordinates must be finite and within ±10000000 Ly"
	);
	let scale = f64::from(i32::try_from(TICKS_PER_LY)?);
	Ok(values.map(|v| (v * scale).floor() as i64))
}

/// Root coordinates plus a sentinel-prefixed octree path. World scopes chunk
/// identity separately. Compact encoding is 3 big-endian i32s + one u64.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "CellWire", into = "CellWire")]
pub struct Cell {
	root: [i32; 3],
	path: u64,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CellWire {
	root: [i32; 3],
	path: u64,
}
impl TryFrom<CellWire> for Cell {
	type Error = anyhow::Error;
	fn try_from(value: CellWire) -> Result<Self> {
		ensure!(value.path > 0, "missing root sentinel");
		let bits = value.path.ilog2();
		ensure!(
			bits.is_multiple_of(3) && bits / 3 <= u32::from(MAX_DEPTH),
			"invalid octree path"
		);
		Ok(Self {
			root: value.root,
			path: value.path,
		})
	}
}
impl From<Cell> for CellWire {
	fn from(cell: Cell) -> Self {
		Self {
			root: cell.root,
			path: cell.path,
		}
	}
}
impl Cell {
	#[must_use]
	pub fn root_coordinates(self) -> [i32; 3] {
		self.root
	}
	/// # Errors
	/// Returns an error if a root axis falls outside the lock key's address space.
	pub fn root_lock(self, world: World) -> Result<i64> {
		// Accepted XYZ implies roots within ±9766. Fifteen biased bits per axis
		// leave space for world and a disjoint prefix without lossy hashing.
		ensure!(
			self.root.iter().all(|v| (-16384..16384).contains(v)),
			"root outside lock address space"
		);
		let world = match world {
			World::Live => 0,
			World::Legacy => 1,
			World::Unknown => 2,
		};
		let mut key = (0x4544_i64 << 47) | (world << 45);
		for (axis, value) in self.root.iter().enumerate() {
			key |= i64::from(value + 16384) << (15 * (2 - axis));
		}
		Ok(key)
	}
	/// # Errors
	/// Returns an error if the position is non-finite or outside the supported coordinate range.
	pub fn root_for(position: PositionLy) -> Result<Self> {
		let [x, y, z] = ticks(position)?.map(|v| i32::try_from(v.div_euclid(ROOT_TICKS)));
		let root = [x?, y?, z?];
		Ok(Self { root, path: 1 })
	}
	#[expect(
		clippy::cast_possible_truncation,
		reason = "a 64-bit path encodes at most 21 levels"
	)]
	#[must_use]
	pub fn depth(self) -> u8 {
		(self.path.ilog2() / 3) as u8
	}
	/// # Errors
	/// Returns an error if `number` exceeds seven or the cell is already at maximum depth.
	pub fn child(self, number: u8) -> Result<Self> {
		ensure!(
			number < 8 && self.depth() < MAX_DEPTH,
			"invalid child/depth"
		);
		Ok(Self {
			root: self.root,
			path: (self.path << 3) | u64::from(number),
		})
	}
	#[must_use]
	pub fn bounds_ticks(self) -> ([i64; 3], [i64; 3]) {
		let mut low = self.root.map(|v| i64::from(v) * ROOT_TICKS);
		let mut width = ROOT_TICKS;
		for level in (0..self.depth()).rev() {
			width /= 2;
			let child = ((self.path >> (3 * level)) & 7) as u8;
			for (axis, value) in low.iter_mut().enumerate() {
				if child & (1 << axis) != 0 {
					*value += width;
				}
			}
		}
		(low, low.map(|v| v + width))
	}
	/// # Errors
	/// Returns an error if the position is non-finite or outside the supported coordinate range.
	pub fn contains(self, position: PositionLy) -> Result<bool> {
		let p = ticks(position)?;
		let (low, high) = self.bounds_ticks();
		Ok((0..3).all(|i| low[i] <= p[i] && p[i] < high[i]))
	}
	#[must_use]
	pub fn compact(self) -> [u8; 20] {
		let mut out = [0; 20];
		for (i, value) in self.root.iter().enumerate() {
			out[4 * i..4 * i + 4].copy_from_slice(&value.to_be_bytes());
		}
		out[12..].copy_from_slice(&self.path.to_be_bytes());
		out
	}
	#[must_use]
	pub fn readable(self) -> String {
		let mut out = format!("v1/{}/{}/{}/", self.root[0], self.root[1], self.root[2]);
		for level in (0..self.depth()).rev() {
			out.push(char::from(b'0' + ((self.path >> (3 * level)) & 7) as u8));
		}
		out
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Representation {
	Packed,
	Unpacked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
	DumpWide,
	Region18,
}

/// A progress file can only resume with an equal binding. Source artifact IDs
/// alone are insufficient. SHA identifies compressed bytes, not unique systems.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportBinding {
	pub artifact_sha256: String,
	pub contract: String,
	pub contract_fingerprint: String,
	pub parser: String,
	pub classifier: String,
	pub transformation: String,
	pub world: World,
	pub index_scope: Scope,
	pub detail_scope: Scope,
}
impl ImportBinding {
	/// # Errors
	/// Returns an error if the source digest, version, world, or scope violates the import binding
	/// contract.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.artifact_sha256.len() == 64
				&& self
					.artifact_sha256
					.bytes()
					.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
			"invalid artifact digest"
		);
		ensure!(
			self.contract == VERSION && self.classifier == CLASSIFIER,
			"incompatible contract/classifier"
		);
		ensure!(
			self.contract_fingerprint == contract_fingerprint()?,
			"contract bundle fingerprint mismatch"
		);
		ensure!(
			!self.parser.is_empty() && !self.transformation.is_empty(),
			"missing parser/transform version"
		);
		ensure!(
			self.index_scope == Scope::DumpWide && self.detail_scope == Scope::Region18,
			"unapproved initial scope"
		);
		Ok(())
	}
	/// # Errors
	/// Returns an error if either binding is invalid or the bindings differ.
	pub fn can_resume(&self, requested: &Self) -> Result<()> {
		self.validate()?;
		requested.validate()?;
		ensure!(self == requested, "checkpoint binding mismatch");
		Ok(())
	}
}

// Pinned revision identifier. Change deliberately when canonical contract semantics change.
const CONTRACT_FINGERPRINT: &str =
	"dbbae1aca0254da56cdb7225e8abff48776e4158304cd8fa140a73bf85967a31";

/// Returns the pinned galaxy contract fingerprint.
///
/// # Errors
/// The current implementation always returns the pinned value.
/// The result type preserves the existing API.
pub fn contract_fingerprint() -> Result<String> {
	Ok(CONTRACT_FINGERPRINT.to_owned())
}

/// Counts are records, except explicitly named unique-system counters. Duplicate
/// records are a secondary metric; never subtract them from traversal totals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accounting {
	pub scanned_records: u64,
	pub selected_records: u64,
	pub outside_records: u64,
	pub invalid_unlocated_records: u64,
	pub duplicate_records: u64,
	pub index_committed_records: u64,
	pub details_committed_records: u64,
	pub failed_deferred_records: u64,
	pub index_failed_deferred_records: u64,
	pub detail_failed_deferred_records: u64,
	pub unique_index_systems: u64,
	pub unique_detail_systems: u64,
	pub parser_eof: bool,
	pub decompressor_eof: bool,
}
impl Accounting {
	/// # Errors
	/// Returns an error if counters violate the import accounting constraints.
	pub fn validate(&self) -> Result<()> {
		let classified = self
			.selected_records
			.checked_add(self.outside_records)
			.and_then(|n| n.checked_add(self.invalid_unlocated_records));
		ensure!(
			classified == Some(self.scanned_records),
			"record classification mismatch"
		);
		ensure!(
			self.index_committed_records
				<= self.selected_records.saturating_add(self.outside_records),
			"too many index commits"
		);
		ensure!(
			self.details_committed_records <= self.selected_records,
			"too many detail commits"
		);
		ensure!(
			self.duplicate_records <= self.scanned_records
				&& self.failed_deferred_records <= self.scanned_records
				&& self.index_failed_deferred_records <= self.failed_deferred_records
				&& self.detail_failed_deferred_records <= self.failed_deferred_records
				&& self.detail_failed_deferred_records <= self.selected_records,
			"invalid secondary counters"
		);
		ensure!(
			self.failed_deferred_records
				<= self
					.index_failed_deferred_records
					.saturating_add(self.detail_failed_deferred_records),
			"unattributed failed/deferred record"
		);
		ensure!(
			self.unique_index_systems <= self.index_committed_records
				&& self.unique_detail_systems <= self.details_committed_records
				&& self.unique_detail_systems <= self.unique_index_systems
				&& self.details_committed_records <= self.index_committed_records,
			"invalid unique counts"
		);
		ensure!(
			self.unique_index_systems - self.unique_detail_systems
				<= self.index_committed_records - self.details_committed_records,
			"index-only records cannot explain distinct indexed identities"
		);
		ensure!(
			(self.index_committed_records == 0) == (self.unique_index_systems == 0)
				&& (self.details_committed_records == 0) == (self.unique_detail_systems == 0),
			"nonzero commits require nonzero unique systems"
		);
		ensure!(
			self.index_committed_records - self.unique_index_systems <= self.duplicate_records
				&& self.details_committed_records - self.unique_detail_systems
					<= self.duplicate_records,
			"duplicate counts cannot explain committed identities"
		);
		if self.index_committed_records == self.scanned_records {
			ensure!(
				self.duplicate_records == self.index_committed_records - self.unique_index_systems,
				"complete index accounting requires exact duplicate counts"
			);
		}
		Ok(())
	}
	/// # Errors
	/// Returns an error if the import counters are inconsistent.
	pub fn completed(&self) -> Result<bool> {
		Ok(self.index_completed()? && self.details_completed()?)
	}
	/// # Errors
	/// Returns an error if the import counters are inconsistent.
	pub fn index_completed(&self) -> Result<bool> {
		self.validate()?;
		Ok(self.parser_eof
			&& self.decompressor_eof
			&& self.invalid_unlocated_records == 0
			&& self.index_failed_deferred_records == 0
			&& self.index_committed_records == self.selected_records + self.outside_records)
	}
	/// # Errors
	/// Returns an error if the import counters are inconsistent.
	pub fn details_completed(&self) -> Result<bool> {
		self.validate()?;
		Ok(self.parser_eof
			&& self.decompressor_eof
			&& self.invalid_unlocated_records == 0
			&& self.detail_failed_deferred_records == 0
			&& self.details_committed_records == self.selected_records)
	}
}

/// Every retained market structure and replacement reservation is charged to
/// the user's approved single market allocation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketAllocation {
	pub payloads: u64,
	pub provenance: u64,
	pub current_projections: u64,
	pub ordering_coverage: u64,
	pub access_lru: u64,
	pub indexes: u64,
	pub latest_history_files: u64,
	pub staging_replacement: u64,
	pub retained_market_backups: u64,
}
impl MarketAllocation {
	/// # Errors
	/// Returns an error if the allocation sum exceeds `u64::MAX`.
	pub fn bytes(&self) -> Result<u64> {
		[
			self.payloads,
			self.provenance,
			self.current_projections,
			self.ordering_coverage,
			self.access_lru,
			self.indexes,
			self.latest_history_files,
			self.staging_replacement,
			self.retained_market_backups,
		]
		.into_iter()
		.try_fold(0u64, |sum, v| {
			sum.checked_add(v)
				.ok_or_else(|| anyhow::anyhow!("market accounting overflow"))
		})
	}
	/// # Errors
	/// Returns an error if the allocation sum exceeds `u64::MAX`.
	pub fn fits(&self, approved_bytes: u64) -> Result<bool> {
		ensure!(
			approved_bytes > 0 && approved_bytes <= MARKET_BUDGET_BYTES,
			"invalid explicit market budget"
		);
		Ok(self.bytes()? <= approved_bytes)
	}
}
