//! Returned JSON hides which fields a caller can rely on.
use super::Finding;
use crate::api::Api;

const JSON: [&str; 2] = ["serde_json::value::Value", "serde_json::map::Map"];

pub(super) fn check(api: &Api) -> Vec<Finding> {
	api.functions()
		.filter(|public| {
			let output = public.function.sig.output.as_ref();
			output.is_some_and(|kind| api.mentions(kind, &JSON))
		})
		.map(|public| Finding::new(public.path, public.item))
		.collect()
}
