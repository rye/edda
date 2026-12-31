//! Reports `pub use module::*` of a module of the crate.
//!
//! A glob makes every later `pub` item of the module part of the API without a visible change.
use super::Finding;
use crate::api::Api;
use rustdoc_types::ItemEnum;

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	let index = &api.description().index;
	let modules = api.items().filter_map(|(path, item)| match &item.inner {
		ItemEnum::Module(module) => Some((path, item.id, module)),
		_ => None,
	});
	modules
		.flat_map(|(path, exporter, module)| {
			let items = module.items.iter();
			items.map(move |id| (path, exporter, id))
		})
		.filter_map(|(path, exporter, id)| {
			let item = index.get(id)?;
			let ItemEnum::Use(reexport) = &item.inner else {
				return None;
			};
			// The variants of an enum are a closed set. Another crate's items are its own.
			let target = index.get(&reexport.id?)?;
			let is_module = matches!(target.inner, ItemEnum::Module(_)) && target.crate_id == 0;
			(reexport.is_glob && is_module).then(|| {
				let mut finding = Finding::new(format!("{path} ({}::*)", reexport.source), item);
				finding.paths = api.paths(exporter).to_vec();
				finding
			})
		})
		.collect()
}
