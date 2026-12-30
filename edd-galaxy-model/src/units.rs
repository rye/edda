//! Factors to convert the units of the sources to those of [`report`](crate::report).

/// The meters in one astronomical unit. The journal gives the axis of an orbit in meters.
pub const METERS_PER_AU: f64 = 149_597_870_700.0;
/// The meters in one solar radius. Spansh gives the size of a star in solar radii.
pub const METERS_PER_SUN_RADIUS: f64 = 695_500_000.0;
/// The seconds in a day of 24 hours. The journal gives orbital periods and rotations in
/// seconds.
pub const SECONDS_PER_DAY: f64 = 86_400.0;
/// The gravity of 1 g, in m/s². The journal gives m/s², and the map in the game shows g.
pub const GRAVITY_G: f64 = 9.807;
/// The pascals in a pressure of 1 atmosphere. The journal gives pascals.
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
