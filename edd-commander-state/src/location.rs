use crate::event::Event;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where the game last confirmed the commander to be.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
	pub system_name: Option<String>,
	pub system_address: Option<String>,
	pub star_pos_ly: [f64; 3],
	pub observed_at: Option<String>,
	pub received_at_unix: u64,
	pub sequence: u64,
}

impl Location {
	/// `None` when the event has no usable position.
	pub(crate) fn reported_by(event: &Event<'_>) -> Option<Self> {
		let position = event.fields.get("StarPos")?.as_array()?;
		let [x, y, z] = position.as_slice() else {
			return None;
		};
		let star_pos_ly = [x.as_f64()?, y.as_f64()?, z.as_f64()?];
		star_pos_ly
			.iter()
			.all(|axis| axis.is_finite())
			.then(|| Self {
				system_name: event
					.fields
					.get("StarSystem")
					.and_then(Value::as_str)
					.map(str::to_owned),
				system_address: decimal_address(event.fields.get("SystemAddress")),
				star_pos_ly,
				observed_at: event.timestamp().map(str::to_owned),
				received_at_unix: event.received_at_unix,
				sequence: event.sequence,
			})
	}
}

fn decimal_address(value: Option<&Value>) -> Option<String> {
	match value? {
		Value::String(text) => text.parse::<u64>().ok().map(|n| n.to_string()),
		Value::Number(number) => number.as_u64().map(|n| n.to_string()),
		_ => None,
	}
}
