//! Compiled retained-conversion binding/skip contract. No operational runner.
use super::*;
use crate::chunks::retained::Reference;
use serde::Serialize;

pub(crate) const VERSION: &str = "edda-retained-conversion-v1";
// Pinned revision identifiers. Change the applicable entries deliberately when semantics change.
const LEGACY_CONVERSION_INPUT_REVISIONS: &[(&str, &str)] = &[
	(
		"binding",
		"64e0653a65cda970be2e65bf68c80830b305da708304d9b3194a0c97dc28c1d8",
	),
	(
		"legacy_chunk_codec",
		"d225a6589d70faeb3000ddcd4d5589ff6759f71059246d3873ea6441c1d6a078",
	),
	(
		"legacy_field_merge",
		"5e0601b4adc85527bb0d7b131555d081dce650d210373394431486936586f04e",
	),
	(
		"mapper",
		"cb15801860afa2a9981bb18fb73b937766cd7e304e7889cbc4b9729b533e89db",
	),
	(
		"mapping_contract",
		"d08ccba64e87ecdc90e6997721ae464faaa96dfe0b76cf73d29d3d63f929e3dc",
	),
	(
		"physical_codec",
		"a418ffcf69d0945e2ca812ee243a121602419f720efc4a2a013d83e7dcbb22e9",
	),
	(
		"policy",
		"a222313aa735b9c2ee255f06f128417fae323c92db773b157d48e59e5e509418",
	),
	(
		"progress_sql",
		"9fddde29916ff7231bfdb890c0d04c9f81eeb6725e626aa95433ba21542d6e92",
	),
	(
		"read_contract",
		"7ffacffee79e6688f5aaef4756a0751a336c48b5c2e3b8cd9e997f06a28bccfa",
	),
	(
		"read_field_bridge",
		"31ab7e69ecfd03aaae0176ce84c5b31ae9aa8cf5f1711f06ba3f87aca27494e7",
	),
	(
		// Bumped from the dda5901 value when reconciliation began canonicalizing
		// extension histories (#19).
		"reconciliation",
		"d86a56e6f59a63da6a3b0db1c157262ccaa1a3c1861e88805badc1b2ba482a90",
	),
	(
		"retained_admission",
		"2b1e7953743f61b2819e2217c8111d98ee6c9634ef80ec7dba47feabf25a0faa",
	),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Descriptor {
	pub version: String,
	pub policy: String,
	pub world: World,
	pub canonical_contract: String,
	pub inputs: BTreeMap<String, String>,
}
/// Only this compiled implementation constructs an accepted descriptor. A digest
/// decoded from storage/request is evidence of past work, never acceptance.
#[derive(Debug, Clone)]
pub(crate) struct AcceptedBinding {
	descriptor: Descriptor,
	digest: [u8; 32],
}
impl AcceptedBinding {
	pub(crate) fn current() -> Result<Self> {
		let descriptor = Descriptor {
			version: VERSION.into(),
			policy: "non-commerce-whole-record-v1".into(),
			world: World::Live,
			canonical_contract: contract_fingerprint()?,
			inputs: LEGACY_CONVERSION_INPUT_REVISIONS
				.iter()
				.map(|&(name, revision)| (name.into(), revision.into()))
				.collect(),
		};
		// Canonical JSON, same deterministic hash algorithm as shared contracts.
		let hex = semantic_hash(&descriptor)?;
		let mut digest = [0; 32];
		for (byte, pair) in digest.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
			*byte = u8::from_str_radix(std::str::from_utf8(pair)?, 16)?;
		}
		Ok(Self { descriptor, digest })
	}
	pub(crate) fn descriptor(&self) -> &Descriptor {
		&self.descriptor
	}
	pub(crate) fn digest(&self) -> [u8; 32] {
		self.digest
	}
}
#[derive(Debug, Clone)]
pub(crate) struct Progress {
	pub key: SystemKey,
	pub legacy_chunk: String,
	pub legacy_ordinal: i32,
	pub binding: Option<Vec<u8>>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
	Skip,
	Revalidate,
}
fn valid_reference(reference: &Reference) -> bool {
	reference.key.world == World::Live
		&& reference.ordinal < 64
		&& reference.chunk.len() == 64
		&& reference
			.chunk
			.bytes()
			.all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
/// Inputs MUST come from one fresh repeatable snapshot after the dedicated
/// connection acquired old session exclusion while idle. This pure predicate
/// does not establish that lifecycle or authorize progress publication itself.
/// Missing old reference never authorizes deletion of target facts/history.
pub(crate) fn decision(
	accepted: &AcceptedBinding,
	progress: Option<&Progress>,
	current: Option<&Reference>,
	has_retained_membership: bool,
) -> Result<Decision> {
	let Some(current) = current else {
		return Ok(Decision::Revalidate);
	};
	ensure!(
		valid_reference(current),
		"invalid current retained reference"
	);
	let Some(progress) = progress else {
		return Ok(Decision::Revalidate);
	};
	ensure!(
		progress.key == current.key,
		"conversion progress identity mismatch"
	);
	let Some(binding) = &progress.binding else {
		return Ok(Decision::Revalidate);
	};
	ensure!(binding.len() == 32, "invalid stored conversion binding");
	if binding.as_slice() != accepted.digest || !has_retained_membership {
		return Ok(Decision::Revalidate);
	}
	// Old/unbound garbage tokens need revalidation, not retroactive normalization.
	// A row claiming this exact contract must have a valid processed token.
	ensure!(
		progress.legacy_ordinal >= 0
			&& progress.legacy_ordinal < 64
			&& progress.legacy_chunk.len() == 64
			&& progress
				.legacy_chunk
				.bytes()
				.all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
		"invalid bound conversion reference"
	);
	Ok(
		if progress.legacy_chunk == current.chunk
			&& progress.legacy_ordinal == i32::from(current.ordinal)
		{
			Decision::Skip
		} else {
			Decision::Revalidate
		},
	)
}
#[cfg(test)]
#[path = "legacy_conversion_tests.rs"]
mod tests;
