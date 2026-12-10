//! Compiled retained-conversion binding/skip contract. No operational runner.
use super::*;
use crate::chunks::retained::Reference;
use serde::Serialize;
use sha2::{Digest, Sha256};

pub(crate) const VERSION: &str = "edda-retained-conversion-v1";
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
		let sources = [
			("binding", bound_source!("legacy_conversion.rs")),
			(
				"policy",
				include_str!("../../../edda-galaxy-contract/LEGACY-PROGRESS.md"),
			),
			(
				"mapping_contract",
				include_str!("../../../edda-galaxy-contract/LEGACY-MAPPINGS.md"),
			),
			(
				"read_contract",
				include_str!("../../../edda-galaxy-contract/LEGACY-CONVERSION.md"),
			),
			("mapper", include_str!("legacy_adapter.rs")),
			("read_field_bridge", include_str!("../retained_baseline.rs")),
			("legacy_chunk_codec", include_str!("../chunks.rs")),
			("legacy_field_merge", bound_source!("../lib.rs")),
			("reconciliation", include_str!("merge.rs")),
			("retained_admission", include_str!("storage.rs")),
			("physical_codec", include_str!("codec.rs")),
			(
				"progress_sql",
				include_str!("../../../edda-galaxy-contract/sql/legacy_conversion.sql"),
			),
		];
		let descriptor = Descriptor {
			version: VERSION.into(),
			policy: "non-commerce-whole-record-v1".into(),
			world: World::Live,
			canonical_contract: contract_fingerprint()?,
			inputs: sources
				.into_iter()
				.map(|(name, bytes)| (name.into(), format!("{:x}", Sha256::digest(bytes))))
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
