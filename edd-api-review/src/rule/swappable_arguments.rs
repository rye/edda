//! The compiler can't notice two swapped arguments of the same plain type.
use super::Finding;
use crate::api::Api;
use rustdoc_types::Type;

pub(super) fn check(api: &Api) -> Vec<Finding> {
	api.functions()
		.filter_map(|public| {
			let inputs = &public.function.sig.inputs;
			let pairs: Vec<_> = inputs
				.windows(2)
				.filter_map(|pair| {
					let [(left, kind), (right, other)] = pair else {
						return None;
					};
					let kind = plain_type(api, kind)?;
					(plain_type(api, other)? == kind).then(|| format!("{left}, {right}: {kind}"))
				})
				.collect();
			(!pairs.is_empty()).then(|| {
				let subject = format!("{} ({})", public.path, pairs.join("; "));
				Finding::new(subject, public.item)
			})
		})
		.collect()
}

/// The name of a type that says nothing about the meaning of its value.
fn plain_type(api: &Api, kind: &Type) -> Option<String> {
	match kind {
		Type::Primitive(name) => Some(name.clone()),
		Type::ResolvedPath(path) => {
			(api.definition(path) == "alloc::string::String").then(|| "String".to_owned())
		}
		Type::BorrowedRef {
			is_mutable, type_, ..
		} => {
			let inner = plain_type(api, type_)?;
			Some(format!("&{}{inner}", if *is_mutable { "mut " } else { "" }))
		}
		_ => None,
	}
}
