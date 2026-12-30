//! Reports number arguments with a unit of time in their name, such as `timeout_ms`.
//!
//! A number of seconds is easy to confuse with one of milliseconds, or with a time.
use super::{Finding, is_number};
use crate::api::Api;

const UNITS: [&str; 13] = [
	"days",
	"hours",
	"minutes",
	"seconds",
	"secs",
	"sec",
	"milliseconds",
	"millis",
	"ms",
	"microseconds",
	"micros",
	"nanoseconds",
	"nanos",
];

pub(super) fn check(api: &Api) -> Vec<Finding<'_>> {
	api.functions()
		.filter_map(|public| {
			let inputs = public.function.sig.inputs.iter();
			let names: Vec<_> = inputs
				.filter(|(name, kind)| {
					let unit = name.rsplit('_').next().unwrap_or(name);
					UNITS.contains(&unit) && is_number(api.some(kind))
				})
				.map(|(name, _)| name.as_str())
				.collect();
			let subject = format!("{} ({})", public.path, names.join(", "));
			(!names.is_empty()).then(|| Finding::new(subject, public.item))
		})
		.collect()
}
