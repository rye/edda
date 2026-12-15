//! Messages that the game wrote before it had loaded what they describe.
//!
//! They are ignored, so nobody sees them. A rule here must therefore match a
//! known placeholder exactly, and must not match any message that a player can
//! send in normal play. Anything else that is wrong with a message is an error,
//! which keeps the message and reports it.
use serde_json::Value;

/// The ignored outcome's reason for [`station_not_loaded`].
const STATION_NOT_LOADED: &str = "station_not_loaded";

/// Why nothing of a message can be used, or `None` for every other message.
pub(crate) fn reason(envelope: &Value) -> Option<&'static str> {
	let schema = crate::eddn_short_schema(envelope["$schemaRef"].as_str().unwrap_or(""));
	(schema == "journal/1" && station_not_loaded(&envelope["message"]))
		.then_some(STATION_NOT_LOADED)
}

/// A `Location` at a station that has no name and no type yet, and whose market
/// identity is the placeholder. What else the message says about the system comes
/// with the next jump, docking or login there.
fn station_not_loaded(message: &Value) -> bool {
	message["event"] == "Location"
		&& message["Docked"] == true
		&& message["StationName"].is_null()
		&& message["StationType"].is_null()
		&& is_no_identity(&message["MarketID"])
}

/// The largest unsigned 64-bit integer, which stands for "no identity". A sender
/// that reads numbers as doubles rounds it to 2^64.
fn is_no_identity(value: &Value) -> bool {
	const ROUNDED: f64 = 18_446_744_073_709_551_616.0;
	match value.as_u64() {
		Some(identity) => identity == u64::MAX,
		None => value.as_f64() == Some(ROUNDED),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn envelope(market: &str) -> Value {
		let market: Value = serde_json::from_str(market).expect("JSON");
		json!({
			"$schemaRef": "https://eddn.edcd.io/schemas/journal/1",
			"header": {"gameversion": "4.5.0.0"},
			"message": {
				"event": "Location", "timestamp": "2026-10-31T00:00:00Z", "Docked": true,
				"StarSystem": "Fixture", "SystemAddress": 1, "StarPos": [0, 0, 0],
				"Body": "Port", "BodyID": 46, "BodyType": "Station",
				"StationGovernment": "$government_None;", "MarketID": market,
			},
		})
	}

	#[test]
	fn a_location_at_a_station_that_is_not_loaded_is_unusable() {
		for market in [
			"1.8446744073709552e+19",
			"18446744073709551616",
			"18446744073709551615",
		] {
			assert_eq!(
				reason(&envelope(market)),
				Some("station_not_loaded"),
				"{market}"
			);
		}
	}

	#[test]
	fn other_market_identities_are_not_unusable() {
		for market in [
			"4408791811",
			"4408791811.0",
			"18446744073709551614",
			"1.8446744073709556e+19",
			"1e19",
			"1e30",
			"-1",
			"0",
			"null",
			"\"18446744073709551615\"",
			"{}",
		] {
			assert_eq!(reason(&envelope(market)), None, "{market}");
		}
	}

	#[test]
	fn every_other_sign_of_a_station_that_is_not_loaded_is_required() {
		let usable = |change: fn(&mut Value)| {
			let mut envelope = envelope("1.8446744073709552e+19");
			change(&mut envelope);
			assert_eq!(reason(&envelope), None, "{envelope}");
		};
		usable(|v| v["message"]["StationName"] = json!("Port"));
		usable(|v| v["message"]["StationName"] = json!(""));
		usable(|v| v["message"]["StationType"] = json!("Coriolis"));
		usable(|v| v["message"]["Docked"] = json!(false));
		usable(|v| _ = v["message"].as_object_mut().unwrap().remove("Docked"));
		usable(|v| _ = v["message"].as_object_mut().unwrap().remove("MarketID"));
		usable(|v| v["message"]["event"] = json!("Docked"));
		usable(|v| v["message"]["event"] = json!("CarrierJump"));
		usable(|v| v["$schemaRef"] = json!("https://eddn.edcd.io/schemas/dockinggranted/1"));
	}
}
