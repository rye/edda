//! Units of the sources in terms of Eddington's.

pub const METERS_PER_AU: f64 = 149_597_870_700.0;
pub const METERS_PER_SUN_RADIUS: f64 = 695_500_000.0;
pub const SECONDS_PER_DAY: f64 = 86_400.0;
/// Gravity of 1 g, in m/s². The map shows gravity in units of this.
pub const GRAVITY_G: f64 = 9.807;
/// Pressure of 1 atmosphere, in pascals.
pub const PASCALS_PER_ATM: f64 = 101_325.0;

/// The precision in which facts are stored. The game itself has no more.
#[expect(clippy::cast_possible_truncation, reason = "rounding is the purpose")]
pub(crate) fn real(value: f64) -> f32 {
	value as f32
}

/// The place on the game's grid of 1/32 light-year. Some sources round it.
pub(crate) fn on_grid(coordinate: f64) -> f32 {
	real((coordinate * 32.0).round() / 32.0)
}
