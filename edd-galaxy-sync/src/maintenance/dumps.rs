//! The latest dump of each rolling tier that the site has offered, for the dashboard.
//! Nothing is selected or skipped by it.
use crate::{artifact_kind::ArtifactKind, download::Artifact, spansh_chain};
use anyhow::Result;
use chrono::{DateTime, Utc};
use edd_eddn::storage::{atomic, load};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const FILE: &str = "spansh-dumps.json";

#[derive(Serialize, Deserialize)]
struct Known {
	artifact: Artifact,
	checked_at: DateTime<Utc>,
}

/// By tier. A file that cannot be read is as good as none, since the next check of the
/// site replaces it.
fn read(root: &Path) -> BTreeMap<ArtifactKind, Known> {
	load(&root.join(FILE)).unwrap_or_default()
}

pub(super) fn remember(root: &Path, artifact: &Artifact) -> Result<()> {
	let mut known = read(root);
	let checked = Known {
		artifact: artifact.clone(),
		checked_at: Utc::now(),
	};
	known.insert(artifact.kind, checked);
	atomic(&root.join(FILE), &known)
}

/// What the status row says about them, by tier.
pub(super) fn report(root: &Path, state: &spansh_chain::State) -> Value {
	let describe = |known: &Known| {
		let artifact = &known.artifact;
		let end = spansh_chain::cutoff(artifact.coverage_end);
		let imported = state.generation(artifact).filter(|dump| dump.complete);
		json!({
			"artifact": artifact.id(),
			"published_at": artifact.coverage_end,
			"window_start": spansh_chain::window_start(artifact.kind, end),
			"window_end": end,
			"bytes": artifact.bytes,
			"checked_at": known.checked_at,
			"imported": imported.is_some(),
			"imported_at": imported.and_then(|dump| dump.imported_at),
		})
	};
	let known = read(root);
	let tiers = known
		.iter()
		.map(|(tier, known)| (tier.to_string(), describe(known)));
	Value::Object(tiers.collect())
}
