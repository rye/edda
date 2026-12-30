//! Reports `bool` arguments, unless the name of the function says what the value is.
//!
//! Such an argument chooses what the function does, but `true` says nothing where it is called.
use super::{Finding, swappable_arguments::clippy_reports_bools};
use crate::api::Api;
use rustdoc_types::Type;

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.functions()
		.filter(|public| !clippy_reports_bools(public.function))
		.filter_map(|public| {
			let function = public.item.name.as_deref().unwrap_or_default();
			let inputs = public.function.sig.inputs.iter();
			let names: Vec<_> = inputs
				.filter(|(name, kind)| is_bool(kind) && !says(function, name))
				.map(|(name, _)| name.as_str())
				.collect();
			let subject = format!("{} ({})", public.path, names.join(", "));
			(!names.is_empty()).then(|| Finding::new(subject, public.item))
		})
		.collect()
}

/// Whether the name of a function says what the value is, as for `set_paused(paused)`,
/// `pause(paused)` or `paused(paused)`.
fn says(function: &str, argument: &str) -> bool {
	let stem = function.strip_prefix("set_").unwrap_or(function);
	!stem.is_empty() && argument.starts_with(stem)
}

fn is_bool(kind: &Type) -> bool {
	matches!(kind, Type::Primitive(name) if name == "bool")
}
