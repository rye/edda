//! The policy's limits and scores.

mod support;
use anyhow::{Result, ensure};
use edd_cache::{PIN_SCORE, interest_score};
use edd_cache_client::DemandRequest;
use support::{policy, request};
#[test]
fn finite_limits_and_scores_ignore_receipt_recency() -> Result<()> {
	let mut p = policy();
	p.validate()?;
	p.max_job_bytes = 0;
	ensure!(p.validate().is_err());
	p = policy();
	p.protected_radius_ly = f64::INFINITY;
	ensure!(p.validate().is_err());
	p = policy();
	p.background_job_slots = 64;
	ensure!(p.validate().is_err());
	// The numbers that migration 0021 computes in SQL.
	ensure!(PIN_SCORE == 100);
	for (distance, stale, radius, score) in [
		(Some(0.0), false, 150.0, 75),
		(Some(14.9), false, 150.0, 75),
		(Some(15.0), false, 150.0, 74),
		(Some(150.0), false, 150.0, 65),
		(Some(150.1), false, 150.0, 0),
		(Some(0.0), true, 150.0, 35),
		(Some(150.0), true, 150.0, 25),
		(Some(0.5), false, 0.5, 70),
		(Some(f64::NAN), false, 150.0, 0),
		(None, false, 150.0, 0),
	] {
		ensure!(
			interest_score(distance, stale, radius) == score,
			"{distance:?} stale={stale} radius={radius}"
		);
	}
	let mut r = request(0.0, 150.0, "synthetic-key-0001");
	r.validate()?;
	r.center.x = f64::NAN;
	ensure!(r.validate().is_err());
	let mut raw = serde_json::to_value(request(0.0, 1.0, "synthetic-key-0001"))?;
	raw["commander_id"] = serde_json::json!("other");
	ensure!(
		serde_json::from_value::<DemandRequest>(raw).is_err(),
		"request accepted caller-supplied commander scope"
	);
	Ok(())
}
