//! Versioned source-run accounting. This extends, rather than changes, the
//! canonical adapter/selection contract used by the concurrent preflight.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;
use serde::{Deserialize, Serialize};

pub const VERSION: &str = "edda-source-run-v1";
pub const IMPORT_ADVISORY_LOCK: i64 = 6_731_800_002;
pub const MAX_DEFERRED_RECORDS: u64 = 1_000_000;
pub const MAX_DEFERRED_ALLOCATION_BYTES: u64 = 128 * 1024 * 1024;

/// Snapshot observations, never context-write, system-record or unique-market counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketAccounting {
	pub applied: u64,
	pub equivalent: u64,
	pub older: u64,
	pub expired: u64,
	pub future: u64,
	pub unknown_time: u64,
	pub evicted_replay: u64,
}
impl MarketAccounting {
	/// # Errors
	/// Returns an error if a market counter would overflow.
	pub fn record(&mut self, disposition: MarketDisposition) -> Result<()> {
		let counter = match disposition {
			MarketDisposition::Applied => &mut self.applied,
			MarketDisposition::Equivalent => &mut self.equivalent,
			MarketDisposition::Older => &mut self.older,
			MarketDisposition::Expired => &mut self.expired,
			MarketDisposition::Future => &mut self.future,
			MarketDisposition::UnknownTime => &mut self.unknown_time,
			MarketDisposition::EvictedReplay => &mut self.evicted_replay,
		};
		*counter = counter
			.checked_add(1)
			.context("market outcome counter overflow")?;
		Ok(())
	}
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunProgress {
	pub accounting: Accounting,
	pub markets: MarketAccounting,
}

// Pinned revision identifiers. Change each deliberately when its semantics change.
// The adapter revision was bumped from the dda5901 value when reconciliation began
// canonicalizing extension histories (#19).
const STAGE_FINGERPRINT: &str = "794ed2fce1ae507d255f2bd23af79d71715a15baf5ed0249f2b9b758e030bba1";
const ADAPTER_FINGERPRINT: &str =
	"e9d3c6569d6bf64f565e24b310c7809797f4bb39573be92016615f9db42154b5";
/// Pinned parser revision shared by source import and coverage checks. Update on semantic changes.
pub const PARSER_SHA256: &str = "b0bbce8795f1a890afd30cef1e9fa003144f1ce76c9c6950fc51b2cf91f29e75";

/// Returns the pinned import stage fingerprint.
///
/// # Errors
/// The current implementation always returns the pinned value.
/// The result type preserves the existing API.
pub fn fingerprint() -> Result<String> {
	Ok(STAGE_FINGERPRINT.to_owned())
}

/// Returns the pinned import adapter fingerprint.
///
/// # Errors
/// The current implementation always returns the pinned value.
/// The result type preserves the existing API.
pub fn adapter_fingerprint() -> Result<String> {
	Ok(ADAPTER_FINGERPRINT.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRunBinding {
	pub source: ImportBinding,
	pub stage_contract: String,
	pub stage_fingerprint: String,
	pub parser_sha256: String,
	pub adapter_sha256: String,
	pub artifact_bytes: u64,
}
fn digest(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl SourceRunBinding {
	/// # Errors
	/// Returns an error if the source binding or stage metadata is incompatible with this importer.
	pub fn validate(&self) -> Result<()> {
		self.source.validate()?;
		ensure!(
			self.stage_contract == VERSION && self.stage_fingerprint == fingerprint()?,
			"incompatible source-run contract"
		);
		ensure!(
			self.artifact_bytes > 0 && digest(&self.parser_sha256) && digest(&self.adapter_sha256),
			"missing source implementation identity"
		);
		ensure!(
			self.adapter_sha256 == adapter_fingerprint()?,
			"incompatible adapter implementation"
		);
		Ok(())
	}
	/// # Errors
	/// Returns an error if either source-run binding is invalid or they differ.
	pub fn can_resume(&self, requested: &Self) -> Result<()> {
		self.validate()?;
		requested.validate()?;
		ensure!(self == requested, "source-run checkpoint binding mismatch");
		Ok(())
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Classification {
	Selected,
	Outside,
	InvalidUnlocated,
}

/// These are source/adapter refusals only. A SQL, storage, lock, admission or
/// cancellation failure rolls back the whole batch; it is never this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeferralReason {
	DirectoryRejected,
	Unlocated,
	DetailRejected,
	IndexDependency,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordOutcome {
	pub ordinal: u64,
	pub address: Option<SystemAddress>,
	pub raw_record_sha256: String,
	pub classification: Classification,
	pub index_reason: Option<DeferralReason>,
	pub detail_reason: Option<DeferralReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeferredWitness {
	pub ordinal: u64,
	pub address: Option<SystemAddress>,
	pub raw_record_sha256: String,
	pub index_reason: Option<DeferralReason>,
	pub detail_reason: Option<DeferralReason>,
}

/// Rebuild from raw headers and logged outcomes, without adapting canonical
/// details. The caller must still compare the entire prefix Accounting receipt.
///
/// # Errors
/// Returns an error if the deferral witness disagrees with the record identity or
/// classification.
pub fn reconstruct(
	ordinal: u64,
	address: Option<SystemAddress>,
	raw_record_sha256: String,
	classification: Classification,
	witness: Option<&DeferredWitness>,
) -> Result<RecordOutcome> {
	if let Some(witness) = witness {
		ensure!(
			witness.ordinal == ordinal
				&& witness.address == address
				&& witness.raw_record_sha256 == raw_record_sha256,
			"deferred source witness mismatch"
		);
		ensure!(
			witness.index_reason.is_some() || witness.detail_reason.is_some(),
			"empty deferral witness"
		);
	}
	Ok(RecordOutcome {
		ordinal,
		address,
		raw_record_sha256,
		classification,
		index_reason: witness.and_then(|v| v.index_reason),
		detail_reason: witness.and_then(|v| v.detail_reason),
	})
}

/// Mandatory resume gate after rebuilding the complete committed prefix. Count
/// every logged witness in this run, including any beyond `last_ordinal`, so an
/// extra/stale row cannot hide by being skipped during streaming reconstruction.
///
/// # Errors
/// Returns an error if the rebuilt counters disagree with committed accounting or witness
/// counts.
pub fn verify_rebuilt_accounting(
	committed: &Accounting,
	rebuilt: &Accounting,
	witness_records: u64,
) -> Result<()> {
	committed.validate()?;
	rebuilt.validate()?;
	ensure!(
		!committed.parser_eof && !committed.decompressor_eof,
		"source run has reached EOF; resume cannot append"
	);
	ensure!(
		committed == rebuilt,
		"reconstructed source checkpoint mismatch"
	);
	ensure!(
		witness_records == committed.failed_deferred_records,
		"logged source witness count mismatch"
	);
	Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seen {
	pub first_ordinal: u64,
	pub first_selected_ordinal: Option<u64>,
	pub index_committed: bool,
	pub details_committed: bool,
}

/// Pure transition shared by normal ingestion and prefix reconstruction. The
/// caller publishes both values in the same outer transaction as domain writes.
/// On error neither input changes. `prior` must belong to outcome.address in the
/// lease's one world; an absent address never enters the uniqueness table.
///
/// # Errors
/// Returns an error if the outcome is out of sequence, inconsistent with prior state, or
/// overflows counters.
#[expect(
	clippy::too_many_lines,
	reason = "counter updates and the per-system outcome are one protocol transition"
)]
pub fn advance(
	prior_counts: &Accounting,
	prior: Option<&Seen>,
	outcome: &RecordOutcome,
) -> Result<(Accounting, Option<Seen>)> {
	fn add(value: &mut u64, delta: bool) -> Result<()> {
		*value = value
			.checked_add(u64::from(delta))
			.context("source accounting overflow")?;
		Ok(())
	}
	prior_counts.validate()?;
	ensure!(
		!prior_counts.parser_eof && !prior_counts.decompressor_eof,
		"cannot append after EOF"
	);
	ensure!(
		prior_counts.scanned_records.checked_add(1) == Some(outcome.ordinal)
			&& i64::try_from(outcome.ordinal).is_ok(),
		"noncontiguous source ordinal"
	);
	ensure!(
		digest(&outcome.raw_record_sha256),
		"missing complete raw-record witness"
	);
	ensure!(
		outcome.address.is_some() || prior.is_none(),
		"unknown identity has prior state"
	);
	let selected = outcome.classification == Classification::Selected;
	let indexed = outcome.index_reason.is_none();
	ensure!(
		!indexed
			|| (outcome.address.is_some()
				&& outcome.classification != Classification::InvalidUnlocated),
		"invalid index success"
	);
	ensure!(
		matches!(
			outcome.index_reason,
			None | Some(DeferralReason::DirectoryRejected | DeferralReason::Unlocated)
		),
		"invalid index deferral reason"
	);
	ensure!(
		outcome.classification != Classification::InvalidUnlocated
			|| outcome.index_reason == Some(DeferralReason::Unlocated),
		"unlocated record requires attributed index refusal"
	);
	ensure!(
		outcome.index_reason != Some(DeferralReason::Unlocated)
			|| outcome.classification == Classification::InvalidUnlocated,
		"located record has unlocated refusal"
	);
	ensure!(
		selected || outcome.detail_reason.is_none(),
		"unselected details cannot fail"
	);
	ensure!(
		!selected
			|| if indexed {
				matches!(
					outcome.detail_reason,
					None | Some(DeferralReason::DetailRejected)
				)
			} else {
				outcome.detail_reason == Some(DeferralReason::IndexDependency)
			},
		"invalid detail outcome"
	);
	if let Some(seen) = prior {
		ensure!(
			seen.first_ordinal > 0 && seen.first_ordinal < outcome.ordinal,
			"invalid prior occurrence"
		);
		ensure!(
			seen.first_selected_ordinal
				.is_none_or(|v| v >= seen.first_ordinal && v < outcome.ordinal),
			"invalid first selected occurrence"
		);
		ensure!(
			!seen.details_committed
				|| (seen.index_committed && seen.first_selected_ordinal.is_some()),
			"invalid retained success flags"
		);
	}
	let details = selected && outcome.detail_reason.is_none();
	let mut seen = outcome.address.map(|_| {
		prior.cloned().unwrap_or(Seen {
			first_ordinal: outcome.ordinal,
			first_selected_ordinal: None,
			index_committed: false,
			details_committed: false,
		})
	});
	let new_index = indexed && seen.as_ref().is_some_and(|v| !v.index_committed);
	let new_details = details && seen.as_ref().is_some_and(|v| !v.details_committed);
	if let Some(seen) = &mut seen {
		if selected && seen.first_selected_ordinal.is_none() {
			seen.first_selected_ordinal = Some(outcome.ordinal);
		}
		seen.index_committed |= indexed;
		seen.details_committed |= details;
	}
	let mut counts = prior_counts.clone();
	add(&mut counts.scanned_records, true)?;
	add(&mut counts.selected_records, selected)?;
	add(
		&mut counts.outside_records,
		outcome.classification == Classification::Outside,
	)?;
	add(
		&mut counts.invalid_unlocated_records,
		outcome.classification == Classification::InvalidUnlocated,
	)?;
	add(&mut counts.duplicate_records, prior.is_some())?;
	add(&mut counts.index_committed_records, indexed)?;
	add(&mut counts.details_committed_records, details)?;
	add(&mut counts.index_failed_deferred_records, !indexed)?;
	add(
		&mut counts.detail_failed_deferred_records,
		outcome.detail_reason.is_some(),
	)?;
	add(
		&mut counts.failed_deferred_records,
		!indexed || outcome.detail_reason.is_some(),
	)?;
	add(&mut counts.unique_index_systems, new_index)?;
	add(&mut counts.unique_detail_systems, new_details)?;
	counts.validate()?;
	Ok((counts, seen))
}

#[cfg(test)]
#[path = "import_recovery_tests.rs"]
mod sql_tests;

#[cfg(test)]
mod tests {
	use super::*;
	fn fixture() -> Value {
		serde_json::from_str(include_str!(
			"../../../edda-galaxy-contract/tests/fixtures/import-recovery.json"
		))
		.unwrap()
	}
	#[test]
	fn shared_failure_then_success_and_rebuild() -> Result<()> {
		let fixture = fixture();
		let outcomes: Vec<RecordOutcome> = serde_json::from_value(fixture["outcomes"].clone())?;
		let mut final_state = None;
		for split in 0..=outcomes.len() {
			let mut counts = Accounting::default();
			let mut seen = BTreeMap::new();
			for (index, outcome) in outcomes.iter().enumerate() {
				let (next, state) = advance(
					&counts,
					outcome.address.and_then(|id| seen.get(&id)),
					outcome,
				)?;
				counts = next;
				if let (Some(id), Some(state)) = (outcome.address, state) {
					seen.insert(id, state);
				}
				if index + 1 == split {
					// A crash loses UNLOGGED rows. Reconstruct only from original
					// classification/identity and durable adapter outcome witnesses.
					let mut rebuilt_counts = Accounting::default();
					let mut rebuilt = BTreeMap::new();
					for old in &outcomes[..split] {
						let (next, state) = advance(
							&rebuilt_counts,
							old.address.and_then(|id| rebuilt.get(&id)),
							old,
						)?;
						rebuilt_counts = next;
						if let (Some(id), Some(state)) = (old.address, state) {
							rebuilt.insert(id, state);
						}
					}
					assert_eq!(counts, rebuilt_counts);
					assert_eq!(seen, rebuilt);
					seen = rebuilt;
				}
			}
			assert_eq!(serde_json::to_value(&counts)?, fixture["before_eof"]);
			counts.parser_eof = true;
			counts.decompressor_eof = true;
			assert!(!counts.index_completed()? && !counts.details_completed()?);
			if let Some((expected_counts, expected_seen)) = &final_state {
				assert_eq!(&counts, expected_counts);
				assert_eq!(&seen, expected_seen);
			}
			final_state = Some((counts, seen));
		}
		Ok(())
	}
	#[test]
	fn invalid_outcomes_never_mutate_inputs() -> Result<()> {
		let mut outcome: RecordOutcome = serde_json::from_value(fixture()["outcomes"][0].clone())?;
		let counts = Accounting::default();
		for invalid in 0..6 {
			let original = outcome.clone();
			match invalid {
				0 => outcome.ordinal = 2,
				1 => outcome.address = None,
				2 => outcome.raw_record_sha256 = "x".into(),
				3 => outcome.detail_reason = Some(DeferralReason::IndexDependency),
				4 => outcome.classification = Classification::InvalidUnlocated,
				_ => outcome.index_reason = Some(DeferralReason::DetailRejected),
			}
			assert!(advance(&counts, None, &outcome).is_err());
			assert_eq!(counts, Accounting::default());
			outcome = original;
		}
		let (counts, seen) = advance(&counts, None, &outcome)?;
		assert!(advance(&counts, seen.as_ref(), &outcome).is_err());
		assert_eq!(fingerprint()?.len(), 64);
		Ok(())
	}
	#[test]
	fn unknown_identity_and_eof_are_honest() -> Result<()> {
		let mut record: RecordOutcome = serde_json::from_value(fixture()["outcomes"][0].clone())?;
		record.address = None;
		record.index_reason = Some(DeferralReason::DirectoryRejected);
		record.detail_reason = Some(DeferralReason::IndexDependency);
		let (counts, seen) = advance(&Accounting::default(), None, &record)?;
		assert!(seen.is_none());
		record.ordinal = 2;
		let (mut counts, seen) = advance(&counts, None, &record)?;
		assert!(seen.is_none());
		assert_eq!(
			(
				counts.duplicate_records,
				counts.unique_index_systems,
				counts.unique_detail_systems
			),
			(0, 0, 0)
		);
		assert_eq!(
			(
				counts.failed_deferred_records,
				counts.index_failed_deferred_records,
				counts.detail_failed_deferred_records
			),
			(2, 2, 2)
		);
		for eof in 0..2 {
			counts.parser_eof = eof == 0;
			counts.decompressor_eof = eof == 1;
			record.ordinal = 3;
			assert!(advance(&counts, None, &record).is_err());
			assert!(!counts.completed()?);
		}
		Ok(())
	}
	#[test]
	fn source_run_binding_requires_exact_implementation() -> Result<()> {
		let binding = SourceRunBinding {
			source: ImportBinding {
				artifact_sha256: "a".repeat(64),
				contract: edda_galaxy_contract::VERSION.into(),
				contract_fingerprint: contract_fingerprint()?,
				parser: "fixture-parser-v1".into(),
				classifier: CLASSIFIER.into(),
				transformation: SPANSH_TRANSFORMATION.into(),
				world: World::Live,
				index_scope: Scope::DumpWide,
				detail_scope: Scope::Region18,
			},
			stage_contract: VERSION.into(),
			stage_fingerprint: fingerprint()?,
			parser_sha256: "b".repeat(64),
			adapter_sha256: adapter_fingerprint()?,
			artifact_bytes: 128,
		};
		binding.can_resume(&binding)?;
		for change in 0..5 {
			let mut requested = binding.clone();
			match change {
				0 => requested.parser_sha256 = "c".repeat(64),
				1 => requested.adapter_sha256 = "d".repeat(64),
				2 => requested.artifact_bytes += 1,
				3 => requested.stage_fingerprint = "e".repeat(64),
				_ => requested.source.world = World::Legacy,
			}
			assert!(binding.can_resume(&requested).is_err());
		}
		assert_eq!(
			binding.source.contract_fingerprint,
			"dbbae1aca0254da56cdb7225e8abff48776e4158304cd8fa140a73bf85967a31"
		);
		Ok(())
	}
	#[test]
	fn duplicate_identity_survives_header_failure() -> Result<()> {
		let raw = json!({"id64":u64::MAX,"name":null,"coords":null,"date":"invalid"});
		assert_eq!(
			spansh_system_key(&raw, World::Legacy)?,
			SystemKey {
				world: World::Legacy,
				address: SystemAddress::new(u64::MAX)
			}
		);
		assert!(spansh_directory(&raw, World::Legacy, None).is_err());
		assert!(spansh_system_key(&json!({"id64":"0001"}), World::Live).is_err());
		assert!(spansh_system_key(&json!({"id64":-1}), World::Live).is_err());
		Ok(())
	}
}
