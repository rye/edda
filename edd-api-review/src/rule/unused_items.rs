//! Reports public items that no code of the workspace names, or only tests.
//!
//! The compiler does not report such code.
use super::Finding;
use crate::{
	api::Api,
	uses::{Use, Uses},
};
use rustdoc_types::{Id, Item, ItemEnum};

pub(super) fn check<'a>(api: &'a Api, uses: &Uses) -> Vec<Finding<'a>> {
	if !uses.complete {
		return Vec::new();
	}
	let types = api.items().filter(|(_, item)| can_be_unused(item));
	let types = types.map(|(path, item)| (path.to_owned(), item));
	let functions = api.functions().map(|public| (public.path, public.item));
	types
		.chain(functions)
		.filter_map(|(path, item)| {
			let most = names(api, item.id).filter_map(|name| uses.of(name)).max();
			let subject = match most {
				None => path,
				Some(Use::Tests) if !uses.for_tests => format!("{path} (only in tests)"),
				Some(_) => return None,
			};
			Some(Finding::new(subject, item))
		})
		.collect()
}

/// Whether code has to name such an item to use it. A trait can be imported for its
/// methods alone. Functions are listed with the methods.
fn can_be_unused(item: &Item) -> bool {
	matches!(
		item.inner,
		ItemEnum::Struct(_)
			| ItemEnum::Enum(_)
			| ItemEnum::Union(_)
			| ItemEnum::TypeAlias(_)
			| ItemEnum::Constant { .. }
			| ItemEnum::Static(_)
	)
}

/// Its name in each module that exports it.
fn names(api: &Api, id: Id) -> impl Iterator<Item = &str> {
	let paths = api.paths(id).iter();
	paths.map(|path| path.rsplit("::").next().unwrap_or(path))
}
