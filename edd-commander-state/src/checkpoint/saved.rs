//! The JSON layout of a saved checkpoint. It is flat and older than the types
//! it is read into. Existing checkpoints and their hashes depend on every name
//! and on the order, so change neither.
use super::Checkpoint;
use crate::materials::{MaterialCategory, MaterialEvidence, Materials};
use crate::{Location, Progress, Situation};
use anyhow::{Result, ensure};
use edd_body_context::BodyContextState;
use edd_exploration::ExplorationState;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Cow;
use std::collections::BTreeMap;

const EVIDENCE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved<'a> {
	parser_version: u32,
	processed_through: u64,
	confirmed_location: Option<Cow<'a, Location>>,
	material_inventory: Cow<'a, BTreeMap<MaterialCategory, BTreeMap<String, u64>>>,
	inventory_complete: Cow<'a, BTreeMap<MaterialCategory, bool>>,
	inventory_observed_at: Option<Cow<'a, str>>,
	/// Older checkpoints don't have it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	inventory_evidence: Option<SavedEvidence<'a>>,
	unknown_events: u64,
	malformed_events: u64,
	warnings: Cow<'a, [String]>,
	exploration: Cow<'a, ExplorationState>,
	body_context: Cow<'a, BodyContextState>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedEvidence<'a> {
	version: u32,
	categories: Cow<'a, BTreeMap<MaterialCategory, MaterialEvidence>>,
}

impl SavedEvidence<'_> {
	fn restore(self) -> Result<BTreeMap<MaterialCategory, MaterialEvidence>> {
		ensure!(
			self.version == EVIDENCE_VERSION && !self.categories.is_empty(),
			"checkpoint inventory evidence version is unsupported or it names no category"
		);
		Ok(self.categories.into_owned())
	}
}

impl<'a> From<&'a Checkpoint> for Saved<'a> {
	fn from(checkpoint: &'a Checkpoint) -> Self {
		let Checkpoint {
			progress,
			situation,
		} = checkpoint;
		let materials = &situation.materials;
		Self {
			parser_version: progress.parser_version,
			processed_through: progress.processed_through,
			confirmed_location: situation.location.as_ref().map(Cow::Borrowed),
			material_inventory: Cow::Borrowed(&materials.counts),
			inventory_complete: Cow::Borrowed(&materials.complete),
			inventory_observed_at: materials.observed_at.as_deref().map(Cow::Borrowed),
			inventory_evidence: (!materials.evidence.is_empty()).then_some(SavedEvidence {
				version: EVIDENCE_VERSION,
				categories: Cow::Borrowed(&materials.evidence),
			}),
			unknown_events: progress.unknown_events,
			malformed_events: progress.malformed_events,
			warnings: Cow::Borrowed(&progress.warnings),
			exploration: Cow::Borrowed(&situation.exploration),
			body_context: Cow::Borrowed(&situation.body_context),
		}
	}
}

impl TryFrom<Saved<'_>> for Checkpoint {
	type Error = anyhow::Error;

	fn try_from(saved: Saved<'_>) -> Result<Self> {
		Ok(Self {
			progress: Progress {
				parser_version: saved.parser_version,
				processed_through: saved.processed_through,
				unknown_events: saved.unknown_events,
				malformed_events: saved.malformed_events,
				warnings: saved.warnings.into_owned(),
			},
			situation: Situation {
				location: saved.confirmed_location.map(Cow::into_owned),
				materials: Materials {
					counts: saved.material_inventory.into_owned(),
					complete: saved.inventory_complete.into_owned(),
					observed_at: saved.inventory_observed_at.map(Cow::into_owned),
					evidence: saved
						.inventory_evidence
						.map(SavedEvidence::restore)
						.transpose()?
						.unwrap_or_default(),
				},
				exploration: saved.exploration.into_owned(),
				body_context: saved.body_context.into_owned(),
			},
		})
	}
}

impl Serialize for Checkpoint {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		Saved::from(self).serialize(serializer)
	}
}

impl<'de> Deserialize<'de> for Checkpoint {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		Self::try_from(Saved::deserialize(deserializer)?).map_err(serde::de::Error::custom)
	}
}
