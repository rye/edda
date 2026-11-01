//! Focused extension codec. JSONB keeps unknown source JSON as an encoded string
//! so PostgreSQL numeric normalization cannot alter its value/hash on a round trip.
use super::*;

fn extension_values(value: &mut Value, encode: bool) -> Result<()> {
	for fields in value
		.as_object_mut()
		.context("extension namespaces must be object")?
		.values_mut()
	{
		for extension in fields
			.as_object_mut()
			.context("extension fields must be object")?
			.values_mut()
		{
			let object = extension
				.as_object_mut()
				.context("extension must be object")?;
			if encode {
				ensure!(
					object
						.insert("encoding".into(), json!("source-json-v1"))
						.is_none(),
					"unexpected extension encoding"
				);
			} else {
				ensure!(
					object.remove("encoding") == Some(json!("source-json-v1")),
					"unsupported extension encoding"
				);
			}
			for observation in object
				.get_mut("observations")
				.and_then(Value::as_array_mut)
				.context("extension observations missing")?
			{
				let field = observation
					.get_mut("value")
					.context("extension value missing")?;
				*field = if encode {
					Value::String(serde_json::to_string(field)?)
				} else {
					serde_json::from_str(
						field
							.as_str()
							.context("encoded source JSON must be string")?,
					)?
				};
			}
		}
	}
	Ok(())
}
pub(super) fn extensions(value: &Extensions) -> Result<Value> {
	let mut value = serde_json::to_value(value)?;
	extension_values(&mut value, true)?;
	Ok(value)
}
pub(super) fn decode_extensions(mut value: Value) -> Result<Extensions> {
	extension_values(&mut value, false)?;
	let extensions = serde_json::from_value(value)?;
	validate_extensions(&extensions)?;
	Ok(extensions)
}
fn encode_packed(packed: &PackedDetails) -> Result<Value> {
	let mut value = serde_json::to_value(packed)?;
	for system in value["systems"]
		.as_array_mut()
		.context("packed systems missing")?
	{
		for field in ["bodies", "stations"] {
			for record in system[field]
				.as_array_mut()
				.context("packed members missing")?
			{
				extension_values(&mut record["extensions"], true)?;
			}
		}
	}
	Ok(value)
}
/// Count physical escaping/markers before deciding whether subdivision is needed.
pub(super) fn packed_size(packed: &PackedDetails) -> Result<usize> {
	encoded_bytes(&encode_packed(packed)?, usize::MAX)
}
pub(super) fn packed(packed: &PackedDetails) -> Result<Value> {
	encoded_bytes(packed, MAX_CHUNK_BYTES)?;
	let value = encode_packed(packed)?;
	encoded_bytes(&value, MAX_CHUNK_BYTES)?;
	Ok(value)
}
pub(super) fn decode_packed(mut value: Value) -> Result<PackedDetails> {
	encoded_bytes(&value, MAX_CHUNK_BYTES)?;
	for system in value["systems"]
		.as_array_mut()
		.context("packed systems missing")?
	{
		for field in ["bodies", "stations"] {
			for record in system[field]
				.as_array_mut()
				.context("packed members missing")?
			{
				extension_values(&mut record["extensions"], false)?;
			}
		}
	}
	let packed = serde_json::from_value(value)?;
	encoded_bytes(&packed, MAX_CHUNK_BYTES)?;
	Ok(packed)
}

pub(super) fn system_bytes(details: &SystemDetails) -> Result<usize> {
	encoded_bytes(details, MAX_SYSTEM_BYTES)?;
	let mut value = serde_json::to_value(details)?;
	extension_values(&mut value["metadata"]["extensions"], true)?;
	for field in ["bodies", "stations"] {
		for record in value[field]
			.as_array_mut()
			.context("detail members missing")?
		{
			extension_values(&mut record["extensions"], true)?;
		}
	}
	encoded_bytes(&value, MAX_SYSTEM_BYTES)
}
