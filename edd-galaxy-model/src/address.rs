//! What a system's address says about where the system is.
//!
//! An address is not a serial number. Its bits place the system in a cube of the galaxy,
//! and the generated part of most system names spells the same bits: see
//! [`names`](crate::names). From the lowest bit:
//!
//! | How many bits | Meaning |
//! | --- | --- |
//! | 3 | Size class `s` of the cube: its edge is `10 * 2^s` light-years |
//! | `7 - s`, then 7 | Cube within its sector, then the sector, along z |
//! | `7 - s`, then 6 | The same along y |
//! | `7 - s`, then 7 | The same along x |
//! | the rest of the lowest 55 | Number of the system in its cube |
//! | the highest 9 | Body ID, zero for the system itself |
//!
//! A [`Sector`] is a cube with an edge of 1,280 light-years, and the largest cube there
//! is. Cubes of the smaller sizes divide it. Two systems can be near each other and yet
//! be in cubes of different sizes, so a search around a point has to look at each size.
//!
//! Positions are in light-years from Sol along the game's axes x, y and z.
//!
//! ```
//! use edd_galaxy_model::address::SystemAddress;
//!
//! let address = SystemAddress::new(2_557_351_138_058).expect("fits an address");
//! let (cube, number) = address.parts();
//! assert_eq!((cube.size(), cube.edge_ly(), number), (2, 40.0, 9));
//! assert!(cube.contains([-251.25, 130.75, 294.6875]));
//!
//! let planet = address.body(4).expect("a possible body ID");
//! assert_eq!(SystemAddress::split_body(planet), (address, 4));
//! ```
use std::fmt;

/// The position of sector (0, 0, 0)'s lowest corner, in light-years.
const ORIGIN: [f64; 3] = [-49_985.0, -40_985.0, -24_105.0];
/// The edge of a sector, in light-years.
pub const SECTOR_LY: f64 = 1_280.0;
/// The number of bits that address a system. A body ID fills the rest.
const SYSTEM_BITS: u32 = 55;
/// The largest body ID that fits in a body address.
pub const MAX_BODY_ID: u16 = 511;

/// Whether a body, barycenter or ring can have this ID, from 0 to [`MAX_BODY_ID`].
#[must_use]
pub fn is_body_id(id: i16) -> bool {
	u16::try_from(id).is_ok_and(|id| id <= MAX_BODY_ID)
}
/// Bits of the sector number along x, y and z.
const SECTOR_BITS: [u32; 3] = [7, 6, 7];

/// The address of a star system: the number that the game gives it.
///
/// The journal calls it `SystemAddress`, and Spansh `id64`. Not every value belongs to a
/// system that exists. It always fits a signed 64-bit column without changing its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SystemAddress(u64);

/// A cube of the galaxy that systems of one size class share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cube {
	/// Size class from 0 (10 light-years) to 7 (1,280 light-years).
	size: u8,
	/// Cubes between the lowest corner of the grid and this one, along x, y
	/// and z.
	position: [u16; 3],
}

impl Cube {
	/// Cubes of this size along one edge of a sector.
	fn per_sector(size: u8) -> u16 {
		1 << (7 - size)
	}

	/// The cube with this size class and these numbers: see [`Cube::size`] and
	/// [`Cube::position`].
	///
	/// `None` if it is outside the grid that addresses can name.
	#[must_use]
	pub fn new(size: u8, position: [u16; 3]) -> Option<Self> {
		(size <= 7
			&& position
				.iter()
				.zip(SECTOR_BITS)
				.all(|(&at, bits)| at / Self::per_sector(size) < 1 << bits))
		.then_some(Self { size, position })
	}

	/// The cube of a size class that a position lies in. A position on the surface
	/// between two cubes belongs to the one with the higher coordinates. `None`
	/// means outside the grid.
	#[must_use]
	pub fn at(size: u8, position_ly: [f64; 3]) -> Option<Self> {
		let edge = f64::from(10_u16 << Some(size).filter(|&size| size <= 7)?);
		let mut position = [0; 3];
		for (axis, at) in position.iter_mut().enumerate() {
			let steps = ((position_ly[axis] - ORIGIN[axis]) / edge).floor();
			if !(0.0..=f64::from(u16::MAX)).contains(&steps) {
				return None;
			}
			#[expect(
				clippy::cast_possible_truncation,
				clippy::cast_sign_loss,
				reason = "a whole number in the range of the type"
			)]
			let steps = steps as u16;
			*at = steps;
		}
		Self::new(size, position)
	}

	/// The size class from 0 to 7. The edge has `10 * 2^size` light-years: see
	/// [`Cube::edge_ly`].
	#[must_use]
	pub fn size(self) -> u8 {
		self.size
	}

	/// The number of the cube along x, y and z, counted in cubes of its size from the
	/// lowest corner of the grid.
	#[must_use]
	pub fn position(self) -> [u16; 3] {
		self.position
	}

	/// The sector that contains this cube, along x, y and z.
	#[must_use]
	pub fn sector(self) -> Sector {
		Sector(
			self.position
				.map(|at| u8::try_from(at / Self::per_sector(self.size)).unwrap_or(u8::MAX)),
		)
	}

	/// The edge of the cube in light-years.
	#[must_use]
	pub fn edge_ly(self) -> f64 {
		f64::from(10_u16 << self.size)
	}

	/// The corner with the lowest coordinates, in light-years.
	#[must_use]
	pub fn corner_ly(self) -> [f64; 3] {
		std::array::from_fn(|axis| ORIGIN[axis] + f64::from(self.position[axis]) * self.edge_ly())
	}

	/// The corner with the highest coordinates, in light-years.
	#[must_use]
	pub fn far_corner_ly(self) -> [f64; 3] {
		self.corner_ly().map(|low| low + self.edge_ly())
	}

	/// Whether a position lies in the cube or on its surface.
	#[must_use]
	pub fn contains(self, position_ly: [f64; 3]) -> bool {
		self.corner_ly()
			.iter()
			.zip(position_ly)
			.all(|(&low, at)| at >= low && at <= low + self.edge_ly())
	}
}

/// A cube of 1,280 light-years, by its number along x, y and z from the lowest corner of
/// the grid.
///
/// Many sectors have a known name, with which most generated names of their systems
/// start: see [`names::sectors`](crate::names::sectors).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sector(pub [u8; 3]);

impl Sector {
	/// The sector as one cube of the largest size class.
	#[must_use]
	pub fn cube(self) -> Cube {
		Cube {
			size: 7,
			position: self.0.map(u16::from),
		}
	}

	/// The number of the first cube of this sector along each axis.
	pub(crate) fn first_cube(self, size: u8) -> [u16; 3] {
		self.0.map(|at| u16::from(at) * Cube::per_sector(size))
	}
}

impl SystemAddress {
	/// Checks a number from a source. `None` if it has more bits than the address of a
	/// system.
	///
	/// That is also so for the address of a body with an ID above 0: see
	/// [`SystemAddress::split_body`].
	#[must_use]
	pub fn new(value: u64) -> Option<Self> {
		(value >> SYSTEM_BITS == 0).then_some(Self(value))
	}

	/// The address of the system with this number in a cube.
	///
	/// `None` if the number is too large for an address: the smaller a cube, the fewer
	/// systems it can have.
	#[must_use]
	pub fn from_parts(cube: Cube, number: u64) -> Option<Self> {
		let mut value = u64::from(cube.size);
		let mut shift = 3;
		for axis in [2, 1, 0] {
			// The cube's number within its sector and the sector's own number
			// are neighbors, so together they are the number along the grid.
			value |= u64::from(cube.position[axis]) << shift;
			shift += u32::from(7 - cube.size) + SECTOR_BITS[axis];
		}
		(number < 1 << (SYSTEM_BITS - shift)).then_some(Self(value | (number << shift)))
	}

	/// The address as the game writes it.
	#[must_use]
	pub fn get(self) -> u64 {
		self.0
	}

	/// The same value for a signed database column.
	#[must_use]
	pub fn to_i64(self) -> i64 {
		self.0.cast_signed()
	}

	/// Reads a database column written by [`Self::to_i64`]. `None` as for [`Self::new`].
	#[must_use]
	pub fn from_i64(value: i64) -> Option<Self> {
		Self::new(value.cast_unsigned())
	}

	/// The cube that contains the system.
	#[must_use]
	pub fn cube(self) -> Cube {
		self.parts().0
	}

	/// The number of the system among those of its cube.
	#[must_use]
	pub fn number(self) -> u64 {
		self.parts().1
	}

	/// The cube that contains the system, and the number of the system among those of its
	/// cube.
	///
	/// [`SystemAddress::from_parts`] is the reverse.
	#[must_use]
	pub fn parts(self) -> (Cube, u64) {
		let size = (self.0 & 7) as u8;
		let mut rest = self.0 >> 3;
		let mut position = [0; 3];
		for axis in [2, 1, 0] {
			let bits = u32::from(7 - size) + SECTOR_BITS[axis];
			#[expect(
				clippy::cast_possible_truncation,
				reason = "masked to 14 bits or fewer"
			)]
			let at = (rest & ((1 << bits) - 1)) as u16;
			position[axis] = at;
			rest >>= bits;
		}
		(Cube { size, position }, rest)
	}

	/// The address of one of the system's bodies, or `None` if the ID is above
	/// [`MAX_BODY_ID`].
	///
	/// Body 0 has the address of the system. From ID 256 on the result doesn't fit a
	/// signed 64-bit column.
	#[must_use]
	pub fn body(self, body_id: u16) -> Option<u64> {
		(body_id <= MAX_BODY_ID).then_some(self.0 | (u64::from(body_id) << SYSTEM_BITS))
	}

	/// Splits a body's address into its system and body ID.
	#[must_use]
	pub fn split_body(body_address: u64) -> (Self, u16) {
		let body_id = (body_address >> SYSTEM_BITS) as u16;
		(Self(body_address & ((1 << SYSTEM_BITS) - 1)), body_id)
	}
}

impl fmt::Display for SystemAddress {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.0.fmt(f)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Public systems with well-known addresses: address, size class, system
	/// number and position.
	const KNOWN: [(u64, u8, u64, [f64; 3]); 3] = [
		(10_477_373_803, 3, 0, [0.0, 0.0, 0.0]),
		(20_578_934, 6, 0, [25.218_75, -20.906_25, 25_899.968_75]),
		(164_098_653, 5, 0, [67.5, -119.468_75, 24.843_75]),
	];

	#[test]
	fn known_systems_lie_in_the_cube_of_their_address() {
		for (value, size, number, position) in &KNOWN {
			let address = SystemAddress::new(*value).unwrap();
			let (cube, found) = address.parts();
			assert_eq!((cube.size(), found), (*size, *number), "{value}");
			assert!(
				cube.contains(*position),
				"{value} {cube:?} {:?}",
				cube.corner_ly()
			);
			assert_eq!(SystemAddress::from_parts(cube, found), Some(address));
			assert_eq!(Cube::at(*size, *position), Some(cube));
		}
	}

	#[test]
	fn a_position_is_in_one_cube_of_each_size() {
		for size in 0..=7 {
			let cube = Cube::new(size, [3, 2, 1]).unwrap();
			assert_eq!(Cube::at(size, cube.corner_ly()), Some(cube));
			assert_eq!(
				Cube::at(size, cube.far_corner_ly()),
				Cube::new(size, [4, 3, 2])
			);
			assert_eq!(Cube::at(size, ORIGIN.map(|at| at - 0.1)), None);
			assert_eq!(Cube::at(size, [f64::NAN, 0.0, 0.0]), None);
			assert_eq!(Cube::at(size, [1.0e9, 0.0, 0.0]), None);
		}
		assert_eq!(Cube::at(8, [0.0; 3]), None);
	}

	#[test]
	fn a_body_address_keeps_its_system_and_body_id() {
		let sol = SystemAddress::new(10_477_373_803).unwrap();
		let earth = sol.body(4).unwrap();
		assert_eq!(earth, 10_477_373_803 + (4 << 55));
		assert_eq!(SystemAddress::split_body(earth), (sol, 4));
		assert_eq!(SystemAddress::new(earth), None);
		assert_eq!(sol.body(MAX_BODY_ID + 1), None);
		assert_eq!(SystemAddress::from_i64(sol.to_i64()), Some(sol));
		assert_eq!(SystemAddress::from_i64(-1), None);
	}

	#[test]
	fn every_size_class_round_trips_at_its_limits() {
		for size in 0..=7 {
			let last = SECTOR_BITS.map(|bits| (1 << (u32::from(7 - size) + bits)) - 1);
			for position in [[0; 3], last, [last[0], 0, 1.min(last[2])]] {
				let cube = Cube::new(size, position).unwrap();
				let numbers = 1 << (3 * u32::from(size) + 11);
				for number in [0, 1, numbers - 1] {
					let address = SystemAddress::from_parts(cube, number).unwrap();
					assert_eq!(address.parts(), (cube, number));
				}
				assert_eq!(SystemAddress::from_parts(cube, numbers), None);
			}
			assert_eq!(Cube::new(size, [last[0] + 1, 0, 0]), None);
		}
		assert_eq!(Cube::new(8, [0; 3]), None);
	}
}
