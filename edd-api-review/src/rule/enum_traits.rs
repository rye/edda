//! A caller can only copy or compare a plain value if its type lets it.
use super::{Finding, repeated_enums::names};
use crate::api::Api;

const WANTED: [(&str, &str); 2] = [("core::marker::Copy", "Copy"), ("core::cmp::Eq", "Eq")];

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.items()
		.filter_map(|(path, item)| {
			let values = names(api.description(), item)?;
			// Nothing copies an error, and a new variant can bring a source with it.
			if values.is_empty() || api.implements(item, "core::error::Error") {
				return None;
			}
			let missing = WANTED
				.iter()
				.filter(|(wanted, _)| !api.implements(item, wanted));
			let missing: Vec<_> = missing.map(|(_, name)| *name).collect();
			let subject = format!("{path} ({})", missing.join(", "));
			(!missing.is_empty()).then(|| Finding::new(subject, item))
		})
		.collect()
}
