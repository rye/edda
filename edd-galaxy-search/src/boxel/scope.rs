//! Which boxels a search is about, and the parts that it reads them in.
use super::{Bounds, MOST_EDGE, SizeClass, Unread};
use crate::refuse;
use anyhow::{Result, ensure};
use edd_galaxy_model::address::{Cube, SystemAddress};

/// The largest size class whose boxels are read from the map. Its cubes are 320
/// light-years wide, and one of them contains all the smaller ones in its place.
const BLOCK: u8 = 5;

/// Whether a boxel takes up too much of the map to read it. Then its lowest
/// numbers are looked up instead.
pub(super) fn is_large(size: u8) -> bool {
	size > BLOCK
}

/// Neighboring cubes of one size class, from the lowest to the highest number along
/// each axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cubes {
	low: Cube,
	high: Cube,
}

impl Cubes {
	fn contains(&self, cube: Cube) -> bool {
		cube.size() == self.low.size()
			&& (0..3).all(|axis| {
				(self.low.position()[axis]..=self.high.position()[axis])
					.contains(&cube.position()[axis])
			})
	}

	fn bounds(&self) -> Bounds {
		Bounds {
			low_ly: self.low.corner_ly(),
			high_ly: self.high.far_corner_ly(),
		}
	}

	/// The cubes `size` classes up that contain these, one by one.
	fn blocks(&self, up: u8) -> Vec<[u16; 3]> {
		let (low, high) = (self.low.position(), self.high.position());
		let axis = |axis: usize| low[axis] >> up..=high[axis] >> up;
		axis(0)
			.flat_map(|x| axis(1).flat_map(move |y| axis(2).map(move |z| [x, y, z])))
			.collect()
	}

	/// Those of the cubes that are in a block `up` size classes larger.
	fn in_block(&self, block: [u16; 3], up: u8) -> Option<Self> {
		let size = self.low.size();
		let edge = 1_u16 << up;
		let low = std::array::from_fn(|axis| self.low.position()[axis].max(block[axis] * edge));
		let high = std::array::from_fn(|axis| {
			self.high.position()[axis].min(block[axis] * edge + (edge - 1))
		});
		(0..3).all(|axis| low[axis] <= high[axis]).then_some(())?;
		Some(Self {
			low: Cube::new(size, low)?,
			high: Cube::new(size, high)?,
		})
	}
}

/// Every boxel that a search is about.
pub(super) struct Scope {
	/// One for each size class, the smallest first.
	cubes: Vec<Cubes>,
	/// Whether the request names the only boxel.
	pub is_named: bool,
}

impl Scope {
	pub(super) fn limited_size_classes(&self) -> Vec<SizeClass> {
		self.cubes
			.iter()
			.map(|cubes| cubes.low.size())
			.filter(|&size| is_large(size))
			.map(SizeClass::of)
			.collect()
	}

	pub(super) fn named(cube: Cube) -> Self {
		Self {
			cubes: vec![Cubes {
				low: cube,
				high: cube,
			}],
			is_named: true,
		}
	}

	pub(super) fn within(bounds: &Bounds, classes: &[SizeClass]) -> Result<Self> {
		let Bounds { low_ly, high_ly } = *bounds;
		ensure!(
			(0..3).all(|axis| {
				let edge = high_ly[axis] - low_ly[axis];
				edge > 0.0 && edge <= MOST_EDGE
			}),
			refuse("each edge of the bounds must be longer than 0 and at most 1280 light-years")
		);
		let cubes = SizeClass::ALL
			.into_iter()
			.filter(|class| classes.is_empty() || classes.contains(class))
			.map(|class| {
				let at = |position| Cube::at(class as u8, position);
				let (low, high) = (at(low_ly)?, at(high_ly)?);
				// The bounds of a boxel touch its neighbors without having any space
				// in common with them.
				let last = std::array::from_fn(|axis| {
					let at = high.position()[axis];
					let is_edge = high.corner_ly()[axis] >= high_ly[axis];
					at - u16::from(is_edge && at > low.position()[axis])
				});
				let high = Cube::new(class as u8, last)?;
				Some(Cubes { low, high })
			})
			.collect::<Option<Vec<_>>>()
			.ok_or_else(|| refuse("the bounds are not in the galaxy"))?;
		Ok(Self {
			cubes,
			is_named: false,
		})
	}

	/// The parts to read, in the order of the answers: blocks of the map with every
	/// smaller boxel in them, then each large boxel.
	pub(super) fn steps(&self) -> Vec<Step> {
		let (large, small): (Vec<&Cubes>, Vec<&Cubes>) = self
			.cubes
			.iter()
			.partition(|cubes| is_large(cubes.low.size()));
		// Larger cubes reach farther over the edge of the bounds.
		let blocks = small.last().map_or_else(Vec::new, |largest| {
			largest.blocks(BLOCK - largest.low.size())
		});
		let blocks = blocks.into_iter().map(|block| {
			small
				.iter()
				.filter_map(|cubes| cubes.in_block(block, BLOCK - cubes.low.size()))
				.collect()
		});
		let large = large.into_iter().flat_map(|cubes| {
			let one = |position| cubes.in_block(position, 0).into_iter().collect();
			cubes.blocks(0).into_iter().map(one).collect::<Vec<_>>()
		});
		blocks.chain(large).filter_map(Step::new).collect()
	}
}

/// Boxels that are read at once.
pub(super) struct Step {
	/// One for each size class, the smallest first. Never empty.
	cubes: Vec<Cubes>,
	first: SystemAddress,
	bounds: Bounds,
}

impl Step {
	fn new(cubes: Vec<Cubes>) -> Option<Self> {
		let first = SystemAddress::from_parts(cubes.first()?.low, 0)?;
		let bounds = cubes.last()?.bounds();
		Some(Self {
			cubes,
			first,
			bounds,
		})
	}

	pub(super) fn contains(&self, cube: Cube) -> bool {
		self.cubes.iter().any(|cubes| cubes.contains(cube))
	}

	/// Number zero of the first boxel.
	pub(super) fn first(&self) -> SystemAddress {
		self.first
	}

	/// The only boxel, if it is a large one.
	pub(super) fn large(&self) -> Option<Cube> {
		Some(self.first.cube()).filter(|cube| is_large(cube.size()))
	}

	pub(super) fn sizes(&self) -> impl Iterator<Item = u8> {
		self.cubes.iter().map(|cubes| cubes.low.size())
	}

	/// The space that the largest boxels take up, which has the others in it.
	pub(super) fn bounds(&self) -> Bounds {
		self.bounds
	}

	pub(super) fn unread(&self) -> Unread {
		Unread {
			bounds: self.bounds,
			size_classes: self.sizes().map(SizeClass::of).collect(),
		}
	}
}
