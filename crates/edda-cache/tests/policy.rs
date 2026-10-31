mod support;
use anyhow::{Result, ensure};
use edda_cache::{DemandRequest, priority};
use support::{policy, request};
#[test]
fn finite_limits_and_priority_ignore_receipt_recency() -> Result<()> {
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
    let live = priority(false, false, Some(0.0), false, 150.0);
    let stale = priority(false, false, Some(0.0), true, 150.0);
    ensure!(
        live.score > stale.score
            && stale.score > 0
            && priority(false, false, Some(150.1), false, 150.0).score == 0
    );
    ensure!(
        priority(true, true, None, true, 150.0).score == 100
            && priority(false, true, None, true, 150.0).score == 90
    );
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
