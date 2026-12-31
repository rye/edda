//! Reports JSON that a public function returns, alone or in a public field.
//!
//! It hides which fields a caller can rely on.
use super::Finding;
use crate::api::{Api, PublicFunction, mentions_item};
use rustdoc_types::{Id, Item};
use std::collections::HashSet;

const JSON: [&str; 2] = ["serde_json::value::Value", "serde_json::map::Map"];

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	let functions: Vec<_> = api.functions().collect();
	let direct = functions
		.iter()
		.filter(|public| {
			let output = public.function.sig.output.as_ref();
			output.is_some_and(|kind| api.mentions(kind, &JSON))
		})
		.map(|public| Finding::new(public.path.clone(), public.item));
	let types = api
		.items()
		.filter_map(|(path, item)| carrier(api, &functions, path, item));
	direct.chain(types).collect()
}

/// A finding for a type with JSON in its public fields, if a function returns
/// it. One finding stands for all those functions, because one change to the
/// type answers all of them.
fn carrier<'a>(
	api: &'a Api,
	functions: &[PublicFunction<'_>],
	path: &str,
	item: &'a Item,
) -> Option<Finding<'a>> {
	let fields: Vec<_> = api
		.public_fields(item)
		.into_iter()
		.filter(|(_, kind)| api.mentions(kind, &JSON))
		.map(|(name, _)| name)
		.collect();
	if fields.is_empty() {
		return None;
	}
	let holders = holders(api, item.id);
	let returned_by: Vec<_> = functions
		.iter()
		.filter(|public| {
			let output = public.function.sig.output.as_ref();
			output.is_some_and(|kind| mentions_item(kind, public.owner, &holders))
		})
		.map(|public| public.path.clone())
		.collect();
	if returned_by.is_empty() {
		return None;
	}
	let fields = fields.join(", ");
	let subject = if fields.is_empty() {
		path.to_owned()
	} else {
		format!("{path} ({fields})")
	};
	let mut finding = Finding::new(subject, item);
	finding.returned_by = returned_by;
	finding.returned_by.sort();
	Some(finding)
}

/// A type, and the public types that have it in their public fields at any depth.
fn holders(api: &Api, id: Id) -> HashSet<Id> {
	let mut found = HashSet::from([id]);
	loop {
		let more: Vec<_> = api
			.items()
			.filter(|(_, item)| !found.contains(&item.id))
			.filter(|(_, item)| {
				let fields = api.public_fields(item);
				fields
					.iter()
					.any(|(_, kind)| mentions_item(kind, None, &found))
			})
			.map(|(_, item)| item.id)
			.collect();
		if more.is_empty() {
			return found;
		}
		found.extend(more);
	}
}
