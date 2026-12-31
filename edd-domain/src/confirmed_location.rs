//! Reads where a commander is from the server's answer about them.
//!
//! The answer describes a commander's *context*. Its `confirmed_location` is the last
//! place that a journal event of the game named together with coordinates, for example
//! after a jump. A destination does not count.
//!
//! ```
//! use edd_domain::confirmed_location::{DecodeError, decode};
//! use serde_json::json;
//!
//! let context = json!({"confirmed_location": {
//!     "system_address": "42",
//!     "star_pos_ly": [3.0, 0.0, 4.0],
//!     "observed_at": "1970-01-01T00:16:40Z",
//!     "received_at_unix": 1002,
//! }});
//! let location = decode(&context, 1060).unwrap();
//! assert_eq!(location.position.x, 3.0);
//! assert_eq!(location.source_age.seconds(), Some(60));
//! assert_eq!(location.receipt_age.seconds(), Some(58));
//!
//! // Before the first jump, nothing is known.
//! let empty = json!({"confirmed_location": null});
//! let unknown = decode(&empty, 1060);
//! assert_eq!(unknown.unwrap_err(), DecodeError::InvalidLocation);
//! ```
use crate::{PositionLy, SystemAddress};
use serde_json::{Map, Value};
use std::fmt;

/// Why the answer has no position that can be used.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
	/// The answer has no field `confirmed_location`.
	MissingLocation,
	/// `confirmed_location` is not an object. It is null as long as no location is known.
	InvalidLocation,
	/// The location has no list `star_pos_ly`.
	MissingCoordinates,
	/// `star_pos_ly` does not have exactly three entries.
	WrongCoordinateCount,
	/// An entry of `star_pos_ly` is not a usable number.
	InvalidCoordinate(
		/// The axis: `x`, `y` or `z`.
		&'static str,
	),
	/// A coordinate is infinite or undefined.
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

/// How long ago something was, compared with the time that the caller gave.
///
/// The two times can come from different clocks, so an event that has just happened can
/// seem to lie in the future.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ObservationAge {
	/// The time has passed.
	Known(
		/// The age in whole seconds.
		u64,
	),
	/// The time is later than the caller's.
	FutureTimestamp,
	/// There is no time, or it could not be read.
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

	/// The age in seconds, if the time has passed.
	#[must_use]
	pub fn seconds(self) -> Option<u64> {
		match self {
			Self::Known(seconds) => Some(seconds),
			Self::FutureTimestamp | Self::Unknown => None,
		}
	}

	/// A word for an answer in JSON: `known`, `future_timestamp` or `unknown`.
	#[must_use]
	pub fn status(self) -> &'static str {
		match self {
			Self::Known(_) => "known",
			Self::FutureTimestamp => "future_timestamp",
			Self::Unknown => "unknown",
		}
	}
}

/// Where the commander was when the game last said so.
#[derive(Debug)]
pub struct ConfirmedLocation<'a> {
	/// The position of the system, not of the ship within it. It is finite.
	pub position: PositionLy,
	/// When the game says that it happened, in the text of the journal event.
	///
	/// The text is not checked. If it is not an RFC 3339 time,
	/// [`source_age`](Self::source_age) is unknown.
	pub observed_at: Option<&'a str>,
	/// How long ago [`observed_at`](Self::observed_at) was.
	pub source_age: ObservationAge,
	/// When the server received that journal event: seconds since 1970, by the server's
	/// clock.
	///
	/// After an interruption this can be much later than
	/// [`observed_at`](Self::observed_at).
	pub received_at_unix: Option<u64>,
	/// How long ago [`received_at_unix`](Self::received_at_unix) was.
	pub receipt_age: ObservationAge,
	/// The whole `confirmed_location` object, with fields that this type does not have.
	///
	/// For example, it has the name of the system in `system_name`.
	pub fields: &'a Map<String, Value>,
}

impl ConfirmedLocation<'_> {
	/// The address of the system, or `None` if it is missing or not a valid address.
	///
	/// It is read exactly, whether the answer has it as text or as a number.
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

/// Reads the position from the answer of `GET /v1/commander/context`.
///
/// `now` is the caller's time in seconds since 1970, and is used only for the ages. An
/// old position is not refused: the caller decides what is too old. Only
/// `confirmed_location.star_pos_ly` is read as the position. A target or a plotted route
/// in the same answer is ignored.
///
/// # Errors
///
/// Returns an error if there is no confirmed location, or its coordinates are missing or
/// invalid. A missing or invalid time or address is not an error.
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
