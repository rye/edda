//! Reports `pub use` of items that another crate defines.
//!
//! Such an item has two names, and nothing at the second one says where the item is from.
use super::Finding;
use crate::api::Api;
use rustdoc_types::{ItemEnum, Use};

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	let description = api.description();
	let mut findings = Vec::new();
	for (path, module) in api.items() {
		let ItemEnum::Module(contents) = &module.inner else {
			continue;
		};
		for item in contents
			.items
			.iter()
			.filter_map(|id| description.index.get(id))
		{
			let ItemEnum::Use(reexport) = &item.inner else {
				continue;
			};
			let Some(owner) = owner(api, reexport) else {
				continue;
			};
			let name = if reexport.is_glob {
				"*"
			} else {
				&reexport.name
			};
			let mut finding = Finding::new(format!("{path}::{name} ({owner})"), item);
			finding.paths = api
				.paths(module.id)
				.iter()
				.map(|path| format!("{path}::{name}"))
				.collect();
			findings.push(finding);
		}
	}
	findings
}

/// The other crate that a reexported item is from.
fn owner<'a>(api: &'a Api, reexport: &Use) -> Option<&'a str> {
	let description = api.description();
	let summary = description.paths.get(&reexport.id?)?;
	let owner = description.external_crates.get(&summary.crate_id)?;
	Some(&owner.name)
}
