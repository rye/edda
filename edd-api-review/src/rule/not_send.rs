//! Reports public types that can't be sent to another thread.
//!
//! A future that holds such a value can't be spawned, and no thread can hand the value over.
use super::Finding;
use crate::api::Api;

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.items()
		.filter(|(_, item)| api.refuses(item, "core::marker::Send"))
		.map(|(path, item)| Finding::new(path.to_owned(), item))
		.collect()
}
