//! How a sample of the systems spreads over the tiles, as a build of all of them would see it.
use edd_galaxy::explorer::{Fine, GRID, MAX_LEVEL, PARTITION_LEVEL, System};

const LEVELS: usize = MAX_LEVEL as usize;
const UPPER: usize = PARTITION_LEVEL as usize;
/// Bits of a tile's grid, for both axes.
const GRID_BITS: u32 = 2 * GRID.ilog2();

/// Expected numbers of systems and of cells with systems in aggregate tiles.
pub(super) struct Density {
	/// Of each level above the last, which has only leaves.
	pub(super) cells: [f64; LEVELS],
	/// Of all levels above the partitions.
	pub(super) upper_cells: f64,
	pub(super) partitions: Vec<Partition>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Partition {
	pub(super) systems: f64,
	pub(super) cells: f64,
	/// Systems of the partition and of the tiles below it, down to the leaf where that is
	/// most. Each of these tiles has them in lists while the next one is built.
	pub(super) path: f64,
}

/// The bits of both axes in turn, so that sorting puts the systems of each tile and of each
/// cell next to each other, at every level.
fn interleaved(fine: Fine) -> u64 {
	(0..u32::BITS).fold(0, |key, bit| {
		key | (u64::from((fine.x >> bit) & 1) << (2 * bit))
			| (u64::from((fine.z >> bit) & 1) << (2 * bit + 1))
	})
}

impl Density {
	/// `scale` is how many systems each one of the sample stands for.
	#[expect(clippy::cast_precision_loss, reason = "expected counts")]
	pub(super) fn new(systems: &[System], scale: f64, leaf_cap: usize) -> Self {
		let mut keys: Vec<u64> = systems
			.iter()
			.filter_map(System::fine)
			.map(interleaved)
			.collect();
		keys.sort_unstable();
		let mut density = Self {
			cells: [0.; LEVELS],
			upper_cells: 0.,
			partitions: Vec::new(),
		};
		// The bits of a key below the cells of the level.
		let below = |level: u8| 2 * u32::from(MAX_LEVEL - level);
		let cells_of = |level: u8, tile: &[u64]| {
			let systems = tile.len() as f64 * scale;
			if systems <= leaf_cap as f64 {
				return 0.;
			}
			let cells = tile.chunk_by(|a, b| a >> below(level) == b >> below(level));
			(cells.count() as f64 * scale)
				.min(systems)
				.min(f64::from(GRID * GRID))
		};
		let same_tile = |level: u8| {
			let shift = below(level) + GRID_BITS;
			move |a: &u64, b: &u64| a >> shift == b >> shift
		};
		for (level, cells) in (0..PARTITION_LEVEL).zip(&mut density.cells) {
			for tile in keys.chunk_by(same_tile(level)) {
				*cells += cells_of(level, tile);
			}
		}
		density.upper_cells = density.cells.iter().sum();
		for partition in keys.chunk_by(same_tile(PARTITION_LEVEL)) {
			let mut found = Partition {
				systems: partition.len() as f64 * scale,
				..Partition::default()
			};
			let mut paths = vec![0.; partition.len()];
			for (level, all_cells) in (PARTITION_LEVEL..).zip(&mut density.cells[UPPER..]) {
				let mut from = 0;
				for tile in partition.chunk_by(same_tile(level)) {
					let cells = cells_of(level, tile);
					if cells > 0. {
						*all_cells += cells;
						found.cells += cells;
						for path in &mut paths[from..from + tile.len()] {
							*path += tile.len() as f64 * scale;
						}
					}
					from += tile.len();
				}
			}
			found.path = paths.into_iter().fold(0., f64::max);
			density.partitions.push(found);
		}
		density
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn system(address: u32, x: f32, z: f32) -> System {
		System {
			address: address.into(),
			x,
			y: 0.,
			z,
			day: 0,
			flags: 0,
		}
	}

	#[test]
	fn upper_tiles_are_not_scaled_beyond_their_cells() {
		// Spread over 2,000 ly, most of it in one partition.
		let systems: Vec<_> = (0..40_000)
			.map(|i| {
				let along = |part: u32| f32::from(u16::try_from(part).expect("small")) * 10.;
				system(i, along(i % 200), along(i / 200))
			})
			.collect();
		let exact = Density::new(&systems, 1., 4096);
		let scaled = Density::new(&systems, 1000., 4096);
		// All of it is in few tiles of each upper level, with 4,096 cells each at most.
		for level in 0..UPPER {
			assert!(exact.cells[level] >= 1.);
			assert!(scaled.cells[level] <= 4. * 4096., "{level}");
			assert!(scaled.cells[level] >= exact.cells[level]);
		}
		let systems: f64 = scaled.partitions.iter().map(|found| found.systems).sum();
		assert!((systems - 4e7).abs() < 1.);
		for found in &scaled.partitions {
			// A quarter goes to each child, so the lists add up to a third more.
			assert!(found.path >= found.systems && found.path < 2. * found.systems);
		}
	}

	#[test]
	fn a_dense_column_is_on_every_level() {
		let systems: Vec<_> = (0..5000).map(|i| system(i, 1., 1.)).collect();
		let density = Density::new(&systems, 1., 4096);
		assert_eq!(density.cells, [1.; LEVELS]);
		let [found] = density.partitions[..] else {
			panic!("one partition")
		};
		assert_eq!(found.path, 5000. * f64::from(MAX_LEVEL - PARTITION_LEVEL));
	}
}
