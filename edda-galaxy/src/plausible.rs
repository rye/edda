//! Limits for data that arrives in messages. They keep out data that would
//! store without an error and make later reads or writes fail.
use anyhow::Result;
use serde_json::{Number, Value};
use std::fmt;

/// Every system lies well within this distance of Sol on each axis. A `GiST`
/// index multiplies extents, so one extreme coordinate makes it refuse later
/// rows for other systems.
pub(crate) const MAX_COORDINATE_LY: f64 = 1e6;
/// Projection adds levels, and the JSON parser that reads stored data back
/// stops at 128.
const MAX_NESTING: u32 = 32;
/// `PostgreSQL` writes a number out in full, so its exponent becomes digits in
/// every read. This still covers every value of a 32-bit float, which is what
/// the game stores.
const MAX_EXPONENT: i32 = 64;

/// A message that carries impossible data. Nothing of it was written.
#[derive(Debug, PartialEq, Eq)]
pub struct Implausible(pub(crate) &'static str);

impl fmt::Display for Implausible {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "implausible {}", self.0)
	}
}
impl std::error::Error for Implausible {}

/// Check everything projection may copy from a message.
pub(crate) fn check_message(message: &Value) -> Result<(), Implausible> {
	check(message, MAX_NESTING)
}

fn check(value: &Value, nesting: u32) -> Result<(), Implausible> {
	let inner = || nesting.checked_sub(1).ok_or(Implausible("nesting"));
	match value {
		Value::Array(items) => {
			let nesting = inner()?;
			items.iter().try_for_each(|item| check(item, nesting))
		}
		Value::Object(fields) => {
			let nesting = inner()?;
			fields.values().try_for_each(|item| check(item, nesting))
		}
		Value::Number(number) if !is_plausible(number) => Err(Implausible("number")),
		_ => Ok(()),
	}
}

fn is_plausible(number: &Number) -> bool {
	let exponent = match number.as_str().split_once(['e', 'E']) {
		Some((_, exponent)) => exponent.parse().ok(),
		None => Some(0),
	};
	exponent.is_some_and(|exponent: i32| (-MAX_EXPONENT..=MAX_EXPONENT).contains(&exponent))
		&& number.as_f64().is_some_and(f64::is_finite)
}

/// Check coordinates that [`crate::coords`] accepted.
pub(crate) fn check_coordinates(coords: &Value) -> Result<(), Implausible> {
	let plausible = (0..3).all(|axis| {
		coords[axis]
			.as_f64()
			.is_some_and(|ly| ly.abs() <= MAX_COORDINATE_LY)
	});
	plausible.then_some(()).ok_or(Implausible("coordinates"))
}

/// Entries of one stock list. A station sells at most about 1,200 of the modules
/// in the game.
pub(crate) fn check_list_length(entries: usize) -> Result<(), Implausible> {
	(entries <= 4_096)
		.then_some(())
		.ok_or(Implausible("list length"))
}

/// Symbols in the game stay below 70 bytes. `PostgreSQL` refuses index entries
/// of a few thousand.
pub(crate) fn check_symbol(symbol: &str) -> Result<(), Implausible> {
	(symbol.len() <= 128)
		.then_some(())
		.ok_or(Implausible("symbol length"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::eddn_patches;
	use serde_json::json;

	fn parse(text: &str) -> Value {
		serde_json::from_str(text).expect("JSON")
	}
	fn refused(value: &Value) -> Option<&'static str> {
		check_message(value).err().map(|Implausible(what)| what)
	}

	#[test]
	fn numbers_that_expand_or_overflow_are_implausible() {
		for number in [
			"0",
			"-0.0",
			"18446744073709551615",
			"1.7976931348623157",
			"3.4028235e38",
			"1e-45",
			"-1.5E+10",
			"1e64",
			"1e-64",
			"0.000000",
		] {
			assert_eq!(refused(&json!({"a": [parse(number)]})), None, "{number}");
		}
		for number in [
			"1e65",
			"-1e300",
			"1e400",
			"1e131071",
			"1e2000000000",
			"1e99999999999999999999",
			"1e-65",
			"1e-400",
			"1e-16000",
			"0e-16000",
			"0e100000",
		] {
			assert_eq!(
				refused(&json!({"a": [parse(number)]})),
				Some("number"),
				"{number}"
			);
		}
		// No exponent, but outside the range of a float.
		assert_eq!(
			refused(&parse(&format!("1{}", "0".repeat(400)))),
			Some("number")
		);
	}

	#[test]
	fn deep_nesting_is_implausible() {
		let nested = |open: &str, close: &str, levels: usize| {
			parse(&format!("{}1{}", open.repeat(levels), close.repeat(levels)))
		};
		for (open, close) in [("[", "]"), ("{\"a\":", "}")] {
			assert_eq!(refused(&nested(open, close, 32)), None);
			assert_eq!(refused(&nested(open, close, 33)), Some("nesting"));
			assert_eq!(refused(&nested(open, close, 126)), Some("nesting"));
		}
	}

	/// Every spatial write of a message takes its position from the system
	/// patch, so each schema that carries one must refuse it here.
	#[test]
	fn every_route_hop_checks_its_coordinates() -> Result<()> {
		let envelope = |far: f64| {
			let hop = |address: u64, x: f64| json!({"StarSystem": "Hop", "SystemAddress": address, "StarPos": [0, x, 0]});
			json!({
				"$schemaRef": "https://eddn.edcd.io/schemas/navroute/1",
				"message": {
					"event": "NavRoute", "timestamp": "2026-10-31T00:00:00Z",
					"Route": [hop(1, 0.0), hop(2, far), hop(3, 0.0)],
				},
			})
		};
		assert_eq!(eddn_patches(&envelope(1e6))?.len(), 3);
		for far in [1_000_001.0, -1e7, 1e64] {
			let error = eddn_patches(&envelope(far)).expect_err("far hop");
			assert_eq!(
				error.downcast_ref(),
				Some(&Implausible("coordinates")),
				"{far}"
			);
		}
		Ok(())
	}

	#[test]
	fn every_positioned_message_checks_its_coordinates() -> Result<()> {
		for (schema, event) in [
			("journal/1", "FSDJump"),
			("journal/1", "Scan"),
			("journal/1", "Docked"),
			("journal/1", "SAASignalsFound"),
			("fssbodysignals/1", "FSSBodySignals"),
			("fssallbodiesfound/1", "FSSAllBodiesFound"),
			("scanorganic/1", "ScanOrganic"),
		] {
			let envelope = |position: Value| {
				json!({
					"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
					"header": {"gameversion": "4.0"},
					"message": {
						"event": event, "timestamp": "2026-10-31T00:00:00Z", "StarSystem": "Fixture",
						"SystemName": "Fixture", "SystemAddress": 1, "BodyID": 1, "BodyName": "Fixture 1",
						"StationName": "Port", "MarketID": 1, "Count": 1, "Signals": [], "StarPos": position,
					},
				})
			};
			let accepted = eddn_patches(&envelope(json!([-1e6, 1e6, 0])))?;
			assert!(!accepted.is_empty(), "{schema} {event}");
			for axis in 0..3 {
				for far in [1_000_001.0, -1e7, 1e64] {
					let mut position = json!([0, 0, 0]);
					position[axis] = json!(far);
					let error = eddn_patches(&envelope(position)).expect_err(event);
					assert_eq!(
						error.downcast_ref(),
						Some(&Implausible("coordinates")),
						"{schema} {event} {axis} {far}"
					);
				}
			}
		}
		Ok(())
	}
}
