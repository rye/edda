//! Reading fields of journal events, and writing numbers for clients that can't
//! hold 64 bits.
use serde::Serializer;
use serde_json::Value;

/// Text to show. `None` when it is missing, empty, too long or has control
/// characters.
pub(crate) fn label(event: &Value, key: &str) -> Option<String> {
	event[key]
		.as_str()
		.filter(|text| !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control))
		.map(str::to_owned)
}

/// Whole credits, also when written as `0.0`.
#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "checked to be a whole number in the exact f64 range"
)]
pub(crate) fn credits(value: &Value) -> Option<u64> {
	value.as_u64().or_else(|| {
		value
			.as_f64()
			.filter(|n| (0.0..9_007_199_254_740_992.0).contains(n) && n.fract() == 0.0)
			.map(|n| n as u64)
	})
}

/// Writes a number as text.
#[expect(
	clippy::trivially_copy_pass_by_ref,
	reason = "serde passes serialize_with fields by reference"
)]
pub(crate) fn decimal<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
	serializer.collect_str(value)
}

/// Writes a number as text, or null.
#[expect(
	clippy::ref_option,
	reason = "serde passes serialize_with fields by reference"
)]
pub(crate) fn optional_decimal<S: Serializer>(
	value: &Option<u64>,
	serializer: S,
) -> Result<S::Ok, S::Error> {
	match value {
		Some(value) => serializer.collect_str(value),
		None => serializer.serialize_none(),
	}
}
