//! The monthly dump that a chain of dumps starts from, until it is imported.
use crate::{
	download::Artifact,
	spansh_chain::{self, MonthMode},
};
use anyhow::Result;
use edd_eddn::storage::load;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) const BOOTSTRAP_PIN: &str = "spansh-bootstrap.json";

pub(crate) const REBOOTSTRAP_PIN: &str = "spansh-rebootstrap.json";

impl MonthMode {
	pub(crate) fn pin_file(self) -> Option<&'static str> {
		match self {
			Self::Normal => None,
			Self::Bootstrap => Some(BOOTSTRAP_PIN),
			Self::Rebootstrap => Some(REBOOTSTRAP_PIN),
		}
	}
}

pub(crate) fn load_month_pin(root: &Path) -> Result<Option<(MonthMode, Artifact)>> {
	for (mode, file) in [
		(MonthMode::Rebootstrap, REBOOTSTRAP_PIN),
		(MonthMode::Bootstrap, BOOTSTRAP_PIN),
	] {
		match load(&root.join(file)) {
			Ok(Some(artifact)) => return Ok(Some((mode, artifact))),
			Ok(None) => {}
			Err(error)
				if error
					.downcast_ref::<std::io::Error>()
					.is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
			Err(error) => return Err(error),
		}
	}
	Ok(None)
}

pub(crate) fn maintenance_coverage_status(root: &Path, scope_hash: &str) -> Result<Value> {
	let mut status = spansh_chain::State::load(root, scope_hash)?.local_status(root)?;
	if let Some((mode, artifact)) = load_month_pin(root)? {
		status["month_pin"] = json!({
			"artifact": artifact.id(),
			"manifest": artifact,
			"reason": if matches!(mode, MonthMode::Bootstrap) {
				"month bootstrap"
			} else {
				"month re-bootstrap"
			},
		});
	}
	Ok(status)
}
