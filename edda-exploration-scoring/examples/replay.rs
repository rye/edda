//! Read one journal JSON event per stdin line; print structured assessments.
use edda_exploration_scoring::ScoringState;
use std::io::{self, BufRead};
fn main() -> Result<(), Box<dyn std::error::Error>> {
	let mut scorer = ScoringState::default();
	for line in io::stdin().lock().lines() {
		let event: serde_json::Value = serde_json::from_str(&line?)?;
		if let Some(observation) = scorer.observe(&event) {
			println!(
				"{}",
				serde_json::json!({"body_id":observation.body_id,"assessment":observation.assessment,"alerts":observation.alerts})
			);
		}
	}
	Ok(())
}
