use crate::event::Event;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where the commander last arrived, as the game said.
///
/// It comes from a `Location`, `FSDJump` or `CarrierJump`. The names and the times are
/// those of that event, so the commander may be somewhere else in the same system.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
	/// The name of the system, as the game wrote it. `None` if the event had none.
	pub system_name: Option<String>,
	/// The game's 64-bit address of the system, as a decimal text. `None` if the event
	/// had none that is a whole number.
	pub system_address: Option<String>,
	/// The place of the system in the galaxy, as x, y and z in light-years from Sol.
	/// These are the game's own axes.
	pub star_pos_ly: [f64; 3],
	/// The time that the game wrote into the event, in its original text. `None` if there
	/// was none, or it was not valid. With [parser version](crate#parser-versions) 1 it
	/// can be a text that is no time.
	pub observed_at: Option<String>,
	/// When the server received the record, in Unix seconds by its own clock.
	pub received_at_unix: u64,
	/// The [sequence](crate#records-and-their-order) of the record.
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
