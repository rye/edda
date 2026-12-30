//! A glob makes every later `pub` item of a module part of the API without a visible change.
use super::Finding;
use crate::api::Api;
use rustdoc_types::ItemEnum;

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	let index = &api.description().index;
	let modules = api.items().filter_map(|(path, item)| match &item.inner {
		ItemEnum::Module(module) => Some((path, module)),
		_ => None,
	});
	modules
		.flat_map(|(path, module)| module.items.iter().map(move |id| (path, id)))
		.filter_map(|(path, id)| {
			let item = index.get(id)?;
			let ItemEnum::Use(reexport) = &item.inner else {
				return None;
			};
			// The variants of an enum are a closed set. Another crate's items are its own.
			let target = index.get(&reexport.id?)?;
			let is_module = matches!(target.inner, ItemEnum::Module(_)) && target.crate_id == 0;
			(reexport.is_glob && is_module).then(|| {
				let mut finding = Finding::new(format!("{path} ({}::*)", reexport.source), item);
				finding.paths = vec![path.to_owned()];
				finding
			})
		})
		.collect()
}
