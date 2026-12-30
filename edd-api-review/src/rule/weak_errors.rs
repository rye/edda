//! Reports functions whose error type does not implement `Error`.
//!
//! Such an error can't be a source, and needs a conversion at each caller.
use super::Finding;
use crate::api::Api;
use rustdoc_types::{GenericArg, GenericArgs, ItemEnum, Type};

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.functions()
		.filter_map(|public| {
			let error = error(api, public.function.sig.output.as_ref()?)?;
			let name = weak(api, error)?;
			Some(Finding::new(
				format!("{} ({name})", public.path),
				public.item,
			))
		})
		.collect()
}

/// The error of a `Result`. An alias such as `anyhow::Result` chose its own.
fn error<'a>(api: &Api, output: &'a Type) -> Option<&'a Type> {
	let Type::ResolvedPath(path) = output else {
		return None;
	};
	if api.definition(path) != "core::result::Result" {
		return None;
	}
	match path.args.as_deref()? {
		GenericArgs::AngleBracketed { args, .. } => match args.as_slice() {
			[_, GenericArg::Type(error)] => Some(error),
			_ => None,
		},
		_ => None,
	}
}

/// What the error is, if it does not implement `Error`. Types of other crates are not
/// checked.
fn weak(api: &Api, error: &Type) -> Option<String> {
	match error {
		_ if api.is_text(error) => Some("text".to_owned()),
		Type::Tuple(parts) if parts.is_empty() => Some("()".to_owned()),
		Type::ResolvedPath(path) => {
			let item = api.description().index.get(&path.id)?;
			let is_type = matches!(item.inner, ItemEnum::Struct(_) | ItemEnum::Enum(_));
			(is_type && !api.implements(item, "core::error::Error"))
				.then(|| item.name.clone().unwrap_or_default())
		}
		_ => None,
	}
}
