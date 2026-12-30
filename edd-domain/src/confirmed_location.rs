//! Decode confirmed movement evidence from a commander context response.
use crate::{PositionLy, SystemAddress};
use serde_json::{Map, Value};
use std::fmt;

/// Why a commander context has no usable confirmed position.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
	MissingLocation,
	InvalidLocation,
	MissingCoordinates,
	WrongCoordinateCount,
	/// The named axis has no number.
	InvalidCoordinate(&'static str),
	NonFiniteCoordinates,
}

impl fmt::Display for DecodeError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::MissingLocation => f.write_str("no confirmed location"),
			Self::InvalidLocation => f.write_str("invalid confirmed location"),
			Self::MissingCoordinates => f.write_str("confirmed coordinates missing"),
			Self::WrongCoordinateCount => f.write_str("invalid confirmed position"),
			Self::InvalidCoordinate(axis) => write!(f, "invalid {axis}"),
			Self::NonFiniteCoordinates => f.write_str("non-finite coordinates"),
		}
	}
}

impl std::error::Error for DecodeError {}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ObservationAge {
	Known(u64),
	FutureTimestamp,
	#[default]
	Unknown,
}

impl ObservationAge {
	fn at(timestamp: Option<u64>, now: u64) -> Self {
		match timestamp {
			Some(at) if at <= now => Self::Known(now - at),
			Some(_) => Self::FutureTimestamp,
			None => Self::Unknown,
		}
	}

	#[must_use]
	pub fn seconds(self) -> Option<u64> {
		match self {
			Self::Known(seconds) => Some(seconds),
			Self::FutureTimestamp | Self::Unknown => None,
		}
	}

	#[must_use]
	pub fn status(self) -> &'static str {
		match self {
			Self::Known(_) => "known",
			Self::FutureTimestamp => "future_timestamp",
			Self::Unknown => "unknown",
		}
	}
}

#[derive(Debug)]
pub struct ConfirmedLocation<'a> {
	pub position: PositionLy,
	pub observed_at: Option<&'a str>,
	pub source_age: ObservationAge,
	pub received_at_unix: Option<u64>,
	pub receipt_age: ObservationAge,
	/// Original metadata for adapters that retain the response's JSON representation.
	pub fields: &'a Map<String, Value>,
}

impl ConfirmedLocation<'_> {
	/// Accept both decimal strings and unsigned JSON integers without losing precision.
	#[must_use]
	pub fn system_address(&self) -> Option<SystemAddress> {
		let address = self.fields.get("system_address")?;
		match address {
			Value::String(decimal) => decimal.parse().ok(),
			Value::Number(number) => number.as_u64().map(SystemAddress::new),
			_ => None,
		}
	}
}

/// Read only confirmed coordinates. The caller supplies Unix time in seconds.
///
/// # Errors
/// Returns an error when confirmed coordinates are missing or invalid.
pub fn decode(value: &Value, now: u64) -> Result<ConfirmedLocation<'_>, DecodeError> {
	let fields = value
		.get("confirmed_location")
		.ok_or(DecodeError::MissingLocation)?
		.as_object()
		.ok_or(DecodeError::InvalidLocation)?;
	let coordinates = fields
		.get("star_pos_ly")
		.and_then(Value::as_array)
		.ok_or(DecodeError::MissingCoordinates)?;
	let [x, y, z] = coordinates.as_slice() else {
		return Err(DecodeError::WrongCoordinateCount);
	};
	let position = PositionLy {
		x: x.as_f64().ok_or(DecodeError::InvalidCoordinate("x"))?,
		y: y.as_f64().ok_or(DecodeError::InvalidCoordinate("y"))?,
		z: z.as_f64().ok_or(DecodeError::InvalidCoordinate("z"))?,
	}
	.validate()
	.map_err(|_not_finite| DecodeError::NonFiniteCoordinates)?;
	let observed_at = fields.get("observed_at").and_then(Value::as_str);
	let source_at_unix = observed_at
		.and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
		.and_then(|value| u64::try_from(value.timestamp()).ok());
	let received_at_unix = fields.get("received_at_unix").and_then(Value::as_u64);
	Ok(ConfirmedLocation {
		position,
		observed_at,
		source_age: ObservationAge::at(source_at_unix, now),
		received_at_unix,
		receipt_age: ObservationAge::at(received_at_unix, now),
		fields,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn requires_confirmed_location_and_rejects_invalid_coordinates() {
		for (context, error) in [
			(json!({}), DecodeError::MissingLocation),
			(
				json!({"target":{"star_pos_ly":[1,2,3]}}),
				DecodeError::MissingLocation,
			),
			(
				json!({"confirmed_location":null, "coords":{"x":0,"y":0,"z":0}}),
				DecodeError::InvalidLocation,
			),
			(
				json!({"confirmed_location":{}}),
				DecodeError::MissingCoordinates,
			),
			(
				json!({"confirmed_location":{"star_pos_ly":[]}}),
				DecodeError::WrongCoordinateCount,
			),
			(
				// With arbitrary_precision, as_f64 rejects overflow before NonFiniteCoordinates.
				serde_json::from_str(r#"{"confirmed_location":{"star_pos_ly":[1,1e400,3]}}"#)
					.unwrap(),
				DecodeError::InvalidCoordinate("y"),
			),
		] {
			assert_eq!(decode(&context, 1000).unwrap_err(), error);
		}
	}

	#[test]
	fn retains_lossless_system_address_and_keeps_observation_clocks_independent() {
		let mut context = json!({"confirmed_location":{
			"system_address":"18446744073709551615",
			"star_pos_ly":[0,0,0],
			"observed_at":"1970-01-01T00:16:41Z",
			"received_at_unix":1000
		}});
		let location = decode(&context, 1000).unwrap();
		assert_eq!(
			location.system_address(),
			Some(SystemAddress::new(u64::MAX))
		);
		assert_eq!(location.fields["system_address"], "18446744073709551615");
		assert_eq!(
			location.position,
			PositionLy {
				x: 0.0,
				y: 0.0,
				z: 0.0
			}
		);
		assert_eq!(location.source_age, ObservationAge::FutureTimestamp);
		assert_eq!(location.receipt_age, ObservationAge::Known(0));

		context["confirmed_location"]["system_address"] = json!(u64::MAX);
		context["confirmed_location"]["observed_at"] = Value::Null;
		context["confirmed_location"]["received_at_unix"] = json!(1001);
		let location = decode(&context, 1000).unwrap();
		assert_eq!(
			location.system_address(),
			Some(SystemAddress::new(u64::MAX))
		);
		assert_eq!(location.source_age, ObservationAge::Unknown);
		assert_eq!(location.receipt_age, ObservationAge::FutureTimestamp);
	}
}
