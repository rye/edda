//! The game's words for a reputation, by the thresholds of the journal manual.
use serde_json::Value;

/// A reputation on the game's scale, from -100 to +100.
pub(crate) fn reputation(value: &Value) -> Option<f64> {
	value
		.as_f64()
		.filter(|reputation| (-100.0..=100.0).contains(reputation))
}

/// The manual gives each range with both of its ends. A value on a threshold
/// has the better standing.
pub(crate) fn standing(reputation: f64) -> &'static str {
	match reputation {
		..-90.0 => "hostile",
		..-35.0 => "unfriendly",
		..4.0 => "neutral",
		..35.0 => "cordial",
		..90.0 => "friendly",
		_ => "allied",
	}
}

#[cfg(test)]
mod tests {
	use super::standing;

	#[test]
	fn a_threshold_has_the_better_standing() {
		for (reputation, expected) in [
			(-100.0, "hostile"),
			(-90.0, "unfriendly"),
			(-35.5, "unfriendly"),
			(-35.0, "neutral"),
			(0.0, "neutral"),
			(4.0, "cordial"),
			(35.0, "friendly"),
			(89.9, "friendly"),
			(90.0, "allied"),
			(100.0, "allied"),
		] {
			assert_eq!(standing(reputation), expected, "{reputation}");
		}
	}
}
