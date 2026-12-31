//! Reports tuples in signatures and public fields whose parts are easy to confuse.
//!
//! The parts have no names, so only a comment tells two numbers apart.
use super::{Finding, is_number};
use crate::api::{Api, has_tuple};
use rustdoc_types::{Function, Item, Type};

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	let functions = api
		.functions()
		.filter_map(|public| signature(&public.path, public.item, public.function));
	let traits = api.items().flat_map(|(path, item)| {
		let methods = api.trait_methods(item);
		methods.filter_map(move |(method, function)| {
			let name = method.name.as_deref().unwrap_or_default();
			let mut finding = signature(&format!("{path}::{name}"), method, function)?;
			let paths = api.paths(item.id).iter();
			finding.paths = paths.map(|path| format!("{path}::{name}")).collect();
			Some(finding)
		})
	});
	let types = api.items().filter_map(|(path, item)| {
		let fields = api.public_fields(item).into_iter();
		let fields: Vec<_> = fields
			.filter(|(_, kind)| is_unclear(kind))
			.map(|(name, _)| name)
			.collect();
		let subject = match fields.join(", ") {
			// An alias is itself such a type.
			names if names.is_empty() => path.to_owned(),
			names => format!("{path} ({names})"),
		};
		(!fields.is_empty()).then(|| Finding::new(subject, item))
	});
	functions.chain(traits).chain(types).collect()
}

fn signature<'a>(path: &str, item: &'a Item, function: &Function) -> Option<Finding<'a>> {
	let inputs = function.sig.inputs.iter();
	let mut places: Vec<_> = inputs
		.filter(|(_, kind)| is_unclear(kind))
		.map(|(name, _)| name.as_str())
		.collect();
	if function.sig.output.as_ref().is_some_and(is_unclear) {
		places.push("returns");
	}
	let subject = format!("{path} ({})", places.join(", "));
	(!places.is_empty()).then(|| Finding::new(subject, item))
}

fn is_unclear(kind: &Type) -> bool {
	has_tuple(kind, &are_unclear)
}

/// Whether a reader has to look up which part is which: there are more than two, or two
/// of the same type or both numbers.
fn are_unclear(parts: &[Type]) -> bool {
	match parts {
		[a, b] => are_same(a, b) || is_number(a) && is_number(b),
		_ => parts.len() > 2,
	}
}

/// Whether two types are equal, whatever the lifetimes of their references are.
fn are_same(a: &Type, b: &Type) -> bool {
	match (a, b) {
		(
			Type::BorrowedRef {
				is_mutable, type_, ..
			},
			Type::BorrowedRef {
				is_mutable: other_mutable,
				type_: other,
				..
			},
		) => is_mutable == other_mutable && are_same(type_, other),
		_ => a == b,
	}
}
