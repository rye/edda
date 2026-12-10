//! Dedicated market Value codec: physical wrappers never enter canonical hashes.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub(super) fn encode_value(value: &Value) -> Result<Value> {
	let original = serde_json::to_string(value)?;
	// Refuse before writing if the same bounded decoder cannot read the Value.
	serde_json::from_str::<Value>(&original)?;
	Ok(json!({"encoding":"source-json-v1","value":original}))
}
pub(super) fn decode_value(value: Value) -> Result<Value> {
	let object = value
		.as_object()
		.context("encoded market Value must be object")?;
	ensure!(
		object.len() == 2
			&& object.get("encoding").and_then(Value::as_str) == Some("source-json-v1"),
		"unsupported market Value encoding"
	);
	Ok(serde_json::from_str(
		object
			.get("value")
			.and_then(Value::as_str)
			.context("encoded market Value must contain JSON string")?,
	)?)
}
fn extensions(value: &mut Value, encode: bool) -> Result<()> {
	for value in value
		.as_object_mut()
		.context("market extensions must be object")?
		.values_mut()
	{
		*value = if encode {
			encode_value(value)?
		} else {
			decode_value(value.take())?
		};
	}
	Ok(())
}
pub(super) fn commodity_values(mut value: Value, encode: bool) -> Result<Value> {
	extensions(
		value
			.get_mut("extensions")
			.context("commodity extensions missing")?,
		encode,
	)?;
	Ok(value)
}
pub(super) fn payload(kind: &str, mut value: Value, encode: bool) -> Result<Value> {
	if kind != "commodity" {
		return if encode {
			encode_value(&value)
		} else {
			decode_value(value)
		};
	}
	extensions(
		value
			.get_mut("extensions")
			.context("snapshot extensions missing")?,
		encode,
	)?;
	for commodity in value
		.get_mut("commodities")
		.and_then(Value::as_object_mut)
		.context("commodities missing")?
		.values_mut()
	{
		*commodity = commodity_values(commodity.take(), encode)?;
	}
	Ok(value)
}
