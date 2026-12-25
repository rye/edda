//! Public fields let callers bypass the methods that change a type.
use super::Finding;
use crate::api::Api;
use rustdoc_types::{Function, ItemEnum, Type};

pub(super) fn check(api: &Api) -> Vec<Finding> {
	api.items()
		.filter_map(|(path, item)| {
			let ItemEnum::Struct(kind) = &item.inner else {
				return None;
			};
			let fields = api.public_fields(kind);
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
