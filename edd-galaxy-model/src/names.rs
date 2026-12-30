//! Names that follow from a system address, and addresses that follow from a name.
//!
//! The game generates most system names. `Wregoe AA-Z d13-12` is a region
//! name, the cube's number within that region in letters, the cube size as a
//! letter, and the number of the system in its cube. For most systems the
//! region is the sector of the address. A few hundred hand-placed regions, such
//! as `Col 285 Sector`, count their cubes from a corner of their own.
//!
//! So a store can leave out most names. [`naming`] tells what it has to keep:
//!
//! | [`Naming`] | To keep | To get the name back |
//! | --- | --- | --- |
//! | [`Sector`](Naming::Sector) | nothing | `generated_name(address, None)` |
//! | [`Region`](Naming::Region) | the [`RegionId`] | `generated_name(address, Some(id))` |
//! | [`Own`](Naming::Own) | the name | |
use crate::address::{Cube, Sector, SystemAddress};
use std::{collections::HashMap, fmt, sync::LazyLock};

mod prefix;
pub use prefix::{Candidates, NamedPlace, Numbered, starting_with};

/// The name of each known sector, by its number along x, y and z.
const SECTORS: &str = include_str!("../data/sectors.tsv");
/// Hand-placed regions. An ID is stored in databases, so a line is only ever
/// added. The corner is a cube number at the given size class.
const REGIONS: &str = include_str!("../data/regions.tsv");

static NAMES: LazyLock<Names> = LazyLock::new(Names::parse);

/// The number of a hand-placed region, as [`regions`] lists them. Databases store it.
///
/// A hand-placed region is a part of the galaxy whose systems have names that start with
/// the region's own name instead of the sector's. [`Region`] says from where it counts
/// its cubes. How far it reaches is not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegionId(pub i16);

/// How a system's name relates to its address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Naming {
	/// The address alone gives the name.
	Sector,
	/// The address and this region give the name.
	Region(RegionId),
	/// The name is not generated and has to be stored.
	Own,
}

/// The name and the place of a hand-placed region, such as `Col 285 Sector`.
///
/// It counts cubes from a corner of its own, which can be in the middle of a sector.
#[derive(Debug)]
pub struct Region {
	/// The number by which [`Naming::Region`] refers to it.
	pub id: RegionId,
	/// The name with which the names of its systems start.
	pub name: &'static str,
	/// The size class in which `corner` is given, that of its smallest cubes with a named
	/// system. Names in smaller cubes can't be computed.
	pub size: u8,
	/// The number of the first cube of that size, from which the region counts its cubes.
	pub corner: [u16; 3],
}

impl Region {
	/// The number of the region's first cube of this size, if it is known: the
	/// corner is recorded for the smallest cubes that have a named system.
	fn first_cube(&self, size: u8) -> Option<[u16; 3]> {
		let larger = size.checked_sub(self.size)?;
		Some(self.corner.map(|at| at >> larger))
	}
}

enum Place {
	Sector(Sector),
	/// An index into [`Names::regions`].
	Region(usize),
}

struct Names {
	sectors: HashMap<Sector, &'static str>,
	regions: Vec<Region>,
	/// By lowercase name.
	places: HashMap<String, Place>,
}

impl Names {
	fn parse() -> Self {
		fn fields<const N: usize>(table: &'static str) -> impl Iterator<Item = [&'static str; N]> {
			table
				.lines()
				.filter(|line| !line.starts_with('#'))
				.filter_map(|line| line.split('\t').collect::<Vec<_>>().try_into().ok())
		}
		let mut sectors = HashMap::new();
		let mut places = HashMap::new();
		for [x, y, z, name] in fields::<4>(SECTORS) {
			let sector = Sector([x, y, z].map(|at| at.parse().unwrap_or_default()));
			sectors.insert(sector, name);
			places.insert(name.to_ascii_lowercase(), Place::Sector(sector));
		}
		let regions: Vec<_> = fields::<6>(REGIONS)
			.map(|[id, name, size, x, y, z]| Region {
				id: RegionId(id.parse().unwrap_or_default()),
				name,
				size: size.parse().unwrap_or_default(),
				corner: [x, y, z].map(|at| at.parse().unwrap_or_default()),
			})
			.collect();
		for (index, region) in regions.iter().enumerate() {
			places.insert(region.name.to_ascii_lowercase(), Place::Region(index));
		}
		Self {
			sectors,
			regions,
			places,
		}
	}

	fn region(&self, id: RegionId) -> Option<&Region> {
		let index = usize::try_from(id.0).ok()?.checked_sub(1)?;
		self.regions.get(index).filter(|region| region.id == id)
	}
}

/// The generated end of a name: `AA-Z d13-12`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Designation {
	/// The cube within its region, along x, y and z. Each is below 128.
	cell: [u16; 3],
	size: u8,
	number: u64,
}

impl Designation {
	fn new(cube: Cube, number: u64, first_cube: [u16; 3]) -> Option<Self> {
		let mut cell = [0; 3];
		for (axis, at) in cell.iter_mut().enumerate() {
			*at = cube.position()[axis]
				.checked_sub(first_cube[axis])
				.filter(|&at| at < 128)?;
		}
		Some(Self {
			cell,
			size: cube.size(),
			number,
		})
	}

	/// Splits a generated name into its region and the rest.
	fn parse(name: &str) -> Option<(&str, Self)> {
		let (rest, last) = name.trim().rsplit_once(' ')?;
		let (region, letters) = rest.rsplit_once(' ')?;
		let &[one, two, b'-', three] = letters.as_bytes() else {
			return None;
		};
		let letter = |byte: u8| {
			byte.is_ascii_alphabetic()
				.then(|| u32::from(byte.to_ascii_uppercase() - b'A'))
		};
		let size = last
			.bytes()
			.next()?
			.to_ascii_lowercase()
			.checked_sub(b'a')?;
		let digits = last.get(1..)?;
		let (hundreds, number) = digits.split_once('-').unwrap_or(("0", digits));
		// `parse` would also take a sign.
		if size > 7 || [hundreds, number].iter().any(|text| text.starts_with('+')) {
			return None;
		}
		let cell = hundreds
			.parse::<u32>()
			.ok()
			.filter(|&hundreds| hundreds < 128)?
			* 26_u32.pow(3)
			+ letter(three)? * 26_u32.pow(2)
			+ letter(two)? * 26
			+ letter(one)?;
		let at = |shift: u32| u16::try_from((cell >> shift) & 127).ok();
		(cell < 1 << 21).then_some(())?;
		Some((
			region,
			Self {
				cell: [at(0)?, at(7)?, at(14)?],
				size,
				number: number.parse().ok()?,
			},
		))
	}

	fn address(self, first_cube: [u16; 3]) -> Option<SystemAddress> {
		let mut position = first_cube;
		for (at, cell) in position.iter_mut().zip(self.cell) {
			*at = at.checked_add(cell)?;
		}
		SystemAddress::from_parts(Cube::new(self.size, position)?, self.number)
	}
}

impl fmt::Display for Designation {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let [x, y, z] = self.cell.map(u32::from);
		let cell = x | (y << 7) | (z << 14);
		let letter = |power: u32| {
			char::from(b'A' + u8::try_from(cell / 26_u32.pow(power) % 26).unwrap_or_default())
		};
		write!(
			f,
			"{}{}-{} {}",
			letter(0),
			letter(1),
			letter(2),
			char::from(b'a' + self.size)
		)?;
		match cell / 26_u32.pow(3) {
			0 => write!(f, "{}", self.number),
			hundreds => write!(f, "{hundreds}-{}", self.number),
		}
	}
}

/// The generated name of a system in its sector, or in this hand-placed region.
///
/// This is the system's actual name only where [`naming`] says so. `None` if there is no
/// such name:
///
/// - the sector has no known name, or no region has this ID
/// - the system's cube is smaller than [`Region::size`], or is not within 128 cubes from
///   the corner of the region
#[must_use]
pub fn generated_name(address: SystemAddress, region: Option<RegionId>) -> Option<String> {
	let (cube, number) = address.parts();
	let (region, first_cube) = match region {
		Some(id) => {
			let region = NAMES.region(id)?;
			(region.name, region.first_cube(cube.size())?)
		}
		None => (
			*NAMES.sectors.get(&cube.sector())?,
			cube.sector().first_cube(cube.size()),
		),
	};
	let designation = Designation::new(cube, number, first_cube)?;
	Some(format!("{region} {designation}"))
}

/// How a reported name relates to the system's address.
///
/// A generated name in another letter case or spacing is [`Naming::Own`], because the
/// address wouldn't give it back as it is.
#[must_use]
pub fn naming(address: SystemAddress, name: &str) -> Naming {
	let naming = match Designation::parse(name)
		.and_then(|(region, _)| NAMES.places.get(&region.to_ascii_lowercase()))
	{
		Some(Place::Sector(_)) => Naming::Sector,
		Some(Place::Region(index)) => Naming::Region(NAMES.regions[*index].id),
		None => return Naming::Own,
	};
	let region = match naming {
		Naming::Region(id) => Some(id),
		_ => None,
	};
	if generated_name(address, region).as_deref() == Some(name) {
		naming
	} else {
		Naming::Own
	}
}

/// The address that a generated name spells, in any letter case. `None` means
/// that the name is not generated or its region is unknown. No system has to
/// exist at the address.
#[must_use]
pub fn address_of(name: &str) -> Option<SystemAddress> {
	let (region, designation) = Designation::parse(name)?;
	let first_cube = match NAMES.places.get(&region.to_ascii_lowercase())? {
		Place::Sector(sector) => sector.first_cube(designation.size),
		Place::Region(index) => NAMES.regions[*index].first_cube(designation.size)?,
	};
	designation.address(first_cube)
}

/// What the generated names in a cube have in common, for example `Wregoe AA-A h`
/// or `Wregoe AA-Z d13-`. The number of a system follows it. `None` means what it
/// does for [`generated_name`].
#[must_use]
pub fn cube_name(cube: Cube, region: Option<RegionId>) -> Option<String> {
	let mut name = generated_name(SystemAddress::from_parts(cube, 0)?, region)?;
	name.pop();
	Some(name)
}

/// The cube that a [`cube_name`] spells, in any letter case. `Wregoe AA-Z d13`
/// is no such name but system 13 of the cube `Wregoe AA-Z d`.
#[must_use]
pub fn cube_of(name: &str) -> Option<Cube> {
	let name = name.trim();
	let (_, last) = name.rsplit_once(' ')?;
	(last.len() == 1 || last.ends_with('-')).then_some(())?;
	address_of(&format!("{name}0")).map(SystemAddress::cube)
}

/// Every known sector with its name, in no particular order.
pub fn sectors() -> impl Iterator<Item = (Sector, &'static str)> {
	NAMES.sectors.iter().map(|(&sector, &name)| (sector, name))
}

/// Every hand-placed region, in the order of the IDs.
#[must_use]
pub fn regions() -> &'static [Region] {
	&NAMES.regions
}

#[cfg(test)]
mod tests;
