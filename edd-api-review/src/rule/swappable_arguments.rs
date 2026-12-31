//! Reports neighboring arguments of the same plain type.
//!
//! The compiler can't notice when two of them are swapped.
use super::Finding;
use crate::api::Api;
use rustdoc_types::{Abi, Function, Type};

/// Clippy's default `max-fn-params-bools`.
const CLIPPY_BOOLS: usize = 3;

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.functions()
		.filter_map(|public| {
			let inputs = &public.function.sig.inputs;
			let clippy_has_bools = clippy_reports_bools(public.function);
			let pairs: Vec<_> = inputs
				.windows(2)
				.filter_map(|pair| {
					let [(left, kind), (right, other)] = pair else {
						return None;
					};
					let kind = plain_type(api, kind)?;
					if clippy_has_bools && kind == "bool" {
						return None;
					}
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

/// Whether `clippy::fn_params_excessive_bools` covers the `bool` arguments, so
/// that reporting them here too would repeat it. It skips other ABIs.
pub(super) fn clippy_reports_bools(function: &Function) -> bool {
	let inputs = function.sig.inputs.iter();
	let bools = inputs.filter(|(_, kind)| matches!(kind, Type::Primitive(name) if name == "bool"));
	matches!(function.header.abi, Abi::Rust) && bools.count() > CLIPPY_BOOLS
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
