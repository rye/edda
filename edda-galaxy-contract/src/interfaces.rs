//! Versioned adapter/storage boundary. Implementations may not change these
//! meanings independently; the integrator updates this package and fixtures.
use crate::{
	Accounting, CLASSIFIER, CommerceObservation, DirectoryEntry, DirectoryEvidence, Fact,
	ImportBinding, PositionLy, SystemDetails, SystemKey,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalInput {
	pub directory: DirectoryEntry,
	pub directory_evidence: DirectoryEvidence,
	pub details: SystemDetails,
	pub commerce: Vec<CommerceObservation>,
}
impl CanonicalInput {
	/// # Errors
	/// Returns an error if directory, detail, or commerce values or their evidence violate the canonical input contract.
	pub fn validate(&self) -> Result<()> {
		self.directory.validate()?;
		self.directory_evidence.name.validate()?;
		self.directory_evidence.position.validate()?;
		if let Some(exact) = &self.directory_evidence.source_coordinates {
			exact.validate()?;
		}
		self.details.validate()?;
		ensure!(
			self.directory.key == self.details.key,
			"adapter identity mismatch"
		);
		for observation in &self.commerce {
			let (key, location) = match observation {
				CommerceObservation::Commodity(o) => {
					o.snapshot.validate()?;
					(&o.key, &o.location)
				}
				CommerceObservation::Auxiliary(o) => {
					o.snapshot.validate()?;
					(&o.key, &o.location)
				}
				CommerceObservation::Context(o) => {
					o.validate()?;
					ensure!(
						o.key.world == self.directory.key.world,
						"adapter context world mismatch"
					);
					if let Some(v) = &o.location {
						ensure!(
							v.value == self.directory.key,
							"adapter context location mismatch"
						);
					}
					(&o.key, &self.directory.key)
				}
			};
			ensure!(
				*location == self.directory.key && key.world == location.world,
				"adapter commerce location mismatch"
			);
			ensure!(
				self.details
					.stations
					.iter()
					.any(|s| s.market_id == key.market_id),
				"adapter market has no source station relationship"
			);
		}
		Ok(())
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
	Unknown,
	Partial,
	CompleteForArtifact,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexCoverage {
	pub status: CoverageStatus,
	pub artifact_sha256: Option<String>,
	pub committed_records: u64,
	pub unique_systems: Option<u64>,
	pub invalid_unlocated_records: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailCoverage {
	pub status: CoverageStatus,
	pub region_id: u8,
	pub classifier: String,
	pub committed_records: u64,
	pub unique_systems: Option<u64>,
	pub includes_retained_legacy_islands: bool,
}

/// Only verified durable accounting can promote coverage. EOF alone, a present
/// detail tree, or a directory lookup cannot establish selection completeness.
///
/// # Errors
/// Returns an error if the import binding or accounting counters are inconsistent.
pub fn import_coverage(
	binding: &ImportBinding,
	accounting: &Accounting,
	includes_retained_legacy_islands: bool,
) -> Result<(IndexCoverage, DetailCoverage)> {
	binding.validate()?;
	accounting.validate()?;
	let status = |complete| {
		if complete {
			CoverageStatus::CompleteForArtifact
		} else {
			CoverageStatus::Partial
		}
	};
	Ok((
		IndexCoverage {
			status: status(accounting.index_completed()?),
			artifact_sha256: Some(binding.artifact_sha256.clone()),
			committed_records: accounting.index_committed_records,
			unique_systems: Some(accounting.unique_index_systems),
			invalid_unlocated_records: accounting.invalid_unlocated_records,
		},
		DetailCoverage {
			status: status(accounting.details_completed()?),
			region_id: 18,
			classifier: CLASSIFIER.into(),
			committed_records: accounting.details_committed_records,
			unique_systems: Some(accounting.unique_detail_systems),
			includes_retained_legacy_islands,
		},
	))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemRead {
	pub key: SystemKey,
	pub name: Option<Fact<String>>,
	pub position_ly: Option<Fact<PositionLy>>,
	pub details: Option<SystemDetails>,
	pub index_coverage: IndexCoverage,
	pub detail_coverage: DetailCoverage,
}
