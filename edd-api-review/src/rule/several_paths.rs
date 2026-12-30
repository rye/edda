//! With two paths to an item, some code uses one and some the other, and a search for either
//! misses half of it.
use super::Finding;
use crate::api::Api;

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.items()
		.filter(|(_, item)| api.paths(item.id).len() > 1)
		.map(|(path, item)| Finding::new(path.to_owned(), item))
		.collect()
}
