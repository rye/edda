//! Reports public fields of types whose public methods change them.
//!
//! The fields let callers bypass these methods.
use super::Finding;
use crate::api::Api;
use rustdoc_types::{Function, ItemEnum, Type};

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.items()
		.filter_map(|(path, item)| {
			if !matches!(item.inner, ItemEnum::Struct(_)) {
				return None;
			}
			let fields = api.public_fields(item);
			let fields: Vec<_> = fields.into_iter().map(|(name, _)| name).collect();
			let changes = api.methods(item).any(|(_, method)| changes_self(method));
			(changes && !fields.is_empty())
				.then(|| Finding::new(format!("{path} ({})", fields.join(", ")), item))
		})
		.collect()
}

fn changes_self(method: &Function) -> bool {
	matches!(
		method.sig.inputs.first(),
		Some((name, Type::BorrowedRef { is_mutable: true, .. })) if name == "self"
	)
}
