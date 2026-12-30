//! A `bool` argument that chooses what a function does says nothing where it is called.
use super::{Finding, swappable_arguments::clippy_reports_bools};
use crate::api::{Api, PublicFunction};
use rustdoc_types::Type;

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.functions()
		.filter(|public| !is_setter(public) && !clippy_reports_bools(public.function))
		.filter_map(|public| {
			let inputs = public.function.sig.inputs.iter();
			let names: Vec<_> = inputs
				.filter(|(_, kind)| is_bool(kind))
				.map(|(name, _)| name.as_str())
				.collect();
			let subject = format!("{} ({})", public.path, names.join(", "));
			(!names.is_empty()).then(|| Finding::new(subject, public.item))
		})
		.collect()
}

/// A function such as `set_paused(paused: bool)` or `paused(paused: bool)`, whose name says
/// what the value is.
fn is_setter(public: &PublicFunction<'_>) -> bool {
	let name = public.item.name.as_deref().unwrap_or_default();
	let mut inputs = public.function.sig.inputs.iter();
	name.starts_with("set_") || inputs.any(|(argument, kind)| argument == name && is_bool(kind))
}

fn is_bool(kind: &Type) -> bool {
	matches!(kind, Type::Primitive(name) if name == "bool")
}
