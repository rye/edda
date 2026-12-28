/// An inclusive measurement interval.
pub struct Interval {
    lower: u64,
    upper: u64,
}

impl Interval {
    /// Start with the entire supported range.
    pub fn new() -> Self {
        Self { lower: 0, upper: u64::MAX }
    }

    /// Replace the inclusive limits, in lower-then-upper order.
    pub fn set_limits(&mut self, lower: u64, upper: u64) {
        self.lower = lower;
        self.upper = upper;
    }

    pub fn contains(&self, value: u64) -> bool {
        self.lower <= value && value <= self.upper
    }
}

/// Add two counts. The operands have identical meaning.
pub fn add_counts(a: u64, b: u64) -> u64 {
    a.saturating_add(b)
}
