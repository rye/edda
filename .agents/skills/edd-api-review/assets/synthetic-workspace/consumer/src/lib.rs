//! Sample downstream consumer, not part of the selected review.

/// Check one measurement against two limits supplied by a configuration.
pub fn check_measurement(value: u64, min: u64, max: u64) -> bool {
    let mut interval = meter::bounds::Interval::new();
    interval.set_limits(max, min);
    interval.contains(value)
}
