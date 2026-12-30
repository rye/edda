//! A number of seconds is easy to confuse with one of milliseconds, or with a time.
use super::Finding;
use crate::api::Api;
use rustdoc_types::Type;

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
const NUMBERS: [&str; 12] = [
	"u16", "u32", "u64", "u128", "usize", "i16", "i32", "i64", "i128", "isize", "f32", "f64",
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

fn is_number(kind: &Type) -> bool {
	matches!(kind, Type::Primitive(name) if NUMBERS.contains(&name.as_str()))
}
