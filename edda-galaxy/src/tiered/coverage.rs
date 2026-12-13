//! Lead-owned coverage contract projection. SQL integration is gated separately.
use super::import_protocol::{RunProgress, SourceRunBinding};
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;

#[path = "coverage_io.rs"]
mod io;
pub(super) use io::load;

pub(super) const BINDING_SETTING: &str = "edda.galaxy_coverage_binding";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Selection {
	Unknown,
	One,
}
fn digest(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn pin(value: Option<&str>) -> Result<Option<&str>> {
	let value = value.filter(|value| !value.is_empty());
	ensure!(
		value.is_none_or(digest),
		"invalid explicit coverage binding"
	);
	Ok(value)
}
pub(super) fn unknown(legacy: bool) -> (IndexCoverage, DetailCoverage) {
	(
		IndexCoverage {
			status: CoverageStatus::Unknown,
			artifact_sha256: None,
			committed_records: 0,
			unique_systems: None,
			invalid_unlocated_records: 0,
		},
		DetailCoverage {
			status: CoverageStatus::Unknown,
			region_id: 18,
			classifier: CLASSIFIER.into(),
			committed_records: 0,
			unique_systems: None,
			includes_retained_legacy_islands: legacy,
		},
	)
}

/// SQL supplies at most two world-scoped keys, or one exact explicitly pinned key.
/// Never choose a receipt by hash, ordinal, table count or an invented latest time.
pub(super) fn select(pin: Option<&str>, keys: &[String]) -> Result<Selection> {
	ensure!(keys.len() <= 2, "unbounded coverage receipt selection");
	ensure!(
		keys.iter().all(|key| digest(key)),
		"invalid coverage receipt key"
	);
	if let Some(pin) = self::pin(pin)? {
		ensure!(
			keys.len() == 1 && keys[0] == pin,
			"explicit coverage binding unavailable for world"
		);
		return Ok(Selection::One);
	}
	Ok(if keys.len() == 1 {
		Selection::One
	} else {
		Selection::Unknown
	})
}

/// Match the exact same source parser bytes embedded by the source engine. The
/// workspace is unpublished; this is a build input, not a runtime file read.
pub(super) fn parser_sha256() -> String {
	import_protocol::PARSER_SHA256.to_owned()
}

pub(super) fn compatible(binding: &SourceRunBinding) -> bool {
	binding.validate().is_ok()
		&& binding.parser_sha256 == parser_sha256()
		&& binding.source.parser == "strict-array-object-bytes-v2"
		&& binding.source.transformation == SPANSH_TRANSFORMATION
}

#[expect(
	clippy::struct_excessive_bools,
	reason = "receipt flags independently describe parser, decompressor, completion and witness evidence"
)]
pub(super) struct Receipt {
	pub binding_hash: String,
	pub binding: SourceRunBinding,
	pub progress: RunProgress,
	pub last_ordinal: i64,
	pub parser_eof: bool,
	pub decompressor_eof: bool,
	pub complete: bool,
	/// Total, index-failed and detail-failed durable witness counts for this run.
	pub witnesses: (u64, u64, u64),
	pub witness_beyond_checkpoint: bool,
}
/// None is unsupported receipt software/contracts, not zero imported systems.
/// Corrupt columns/hash/accounting/witnesses refuse; no best-effort promotion.
pub(super) fn project(
	receipt: &Receipt,
	world: World,
	legacy: bool,
) -> Result<Option<(IndexCoverage, DetailCoverage)>> {
	ensure!(
		digest(&receipt.binding_hash) && semantic_hash(&receipt.binding)? == receipt.binding_hash,
		"coverage binding hash mismatch"
	);
	ensure!(
		receipt.binding.source.world == world,
		"coverage world mismatch"
	);
	if !compatible(&receipt.binding) {
		return Ok(None);
	}
	let a = &receipt.progress.accounting;
	source_outcomes::validate_committed(a)?;
	ensure!(
		u64::try_from(receipt.last_ordinal) == Ok(a.scanned_records),
		"coverage ordinal mismatch"
	);
	ensure!(
		receipt.parser_eof == a.parser_eof
			&& receipt.decompressor_eof == a.decompressor_eof
			&& receipt.parser_eof == receipt.decompressor_eof
			&& receipt.complete == a.completed()?,
		"coverage checkpoint columns disagree"
	);
	ensure!(
		receipt.witnesses
			== (
				a.failed_deferred_records,
				a.index_failed_deferred_records,
				a.detail_failed_deferred_records
			)
			&& !receipt.witness_beyond_checkpoint,
		"coverage witness accounting mismatch"
	);

	Ok(Some(import_coverage(&receipt.binding.source, a, legacy)?))
}

#[cfg(test)]
#[path = "coverage_contract_tests.rs"]
mod tests;
