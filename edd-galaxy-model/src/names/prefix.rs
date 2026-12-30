//! Where the systems are whose generated names start with some text.
//!
//! A generated name is not stored, so no index has it. But the start of one says
//! which sectors or regions it can be in, and when it goes on, in which of their
//! cubes: `Wregoe AA-A d1` is cube 0 with any number that starts with 1, or the
//! cube that counts 17,576 more.
use super::{NAMES, Place, RegionId};
use crate::address::{Cube, Sector, SystemAddress};

/// The cells that letters tell apart. The number before the dash counts these.
const LETTERED: u32 = 26 * 26 * 26;
/// A cell has seven bits for each axis.
const CELLS: u32 = 1 << 21;

/// The systems of one sector or region that a [`starting_with`] text can mean.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidates {
	/// The name of the sector or region.
	pub name: &'static str,
	/// Whether the name is that of a sector or of a region, and which one.
	pub place: NamedPlace,
	/// The cubes that the text allows. `None` if it doesn't have both of the letters that
	/// follow the place's name, such as the `AA` of `Wregoe AA-Z d13-12`. Then there would
	/// be too many to list.
	pub cubes: Option<Vec<Numbered>>,
}

/// A part of the galaxy whose name starts the names of its systems.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedPlace {
	/// A sector of the grid.
	Sector(Sector),
	/// A hand-placed region: see [`names::regions`](super::regions).
	Region(RegionId),
}

/// A cube, and the first digits of the numbers of the systems in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Numbered {
	/// The cube that contains the systems.
	pub cube: Cube,
	digits: Box<str>,
}

impl Numbered {
	/// The addresses in the cube that fit the text, the lowest numbers first.
	///
	/// There can be very many, so take only as many as you need. The names were not
	/// looked up anywhere: no system has to exist at such an address, and one that does
	/// can have a name of its own.
	pub fn addresses(&self) -> impl Iterator<Item = SystemAddress> {
		let cube = self.cube;
		let first: Option<u64> =
			(!self.digits.is_empty()).then(|| self.digits.parse().unwrap_or(u64::MAX));
		// 12 stands for 12, then 120 to 129, then 1,200 to 1,299.
		let numbers = (0_u32..=19).flat_map(move |more| {
			let ten = 10_u64.pow(more);
			match first {
				Some(0) | None if more > 0 => 0..0,
				None => 0..u64::MAX,
				Some(first) => {
					let from = first.saturating_mul(ten);
					from..from.saturating_add(ten)
				}
			}
		});
		numbers.map_while(move |number| SystemAddress::from_parts(cube, number))
	}
}

/// The end of a generated name as far as it is there: `AA-A d1-`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Partial<'a> {
	letters: [Option<u32>; 3],
	size: Option<u8>,
	/// Everything after the size.
	digits: &'a str,
}

impl<'a> Partial<'a> {
	/// Reads lowercase text. `None` means that no generated name goes on like it.
	fn parse(text: &'a str) -> Option<Self> {
		let mut partial = Self::default();
		let mut rest = text.chars();
		for (index, expected) in "aa-a ".chars().enumerate() {
			let Some(found) = rest.next() else {
				return Some(partial);
			};
			if expected != 'a' {
				(found == expected).then_some(())?;
				continue;
			}
			let letter = found.is_ascii_lowercase().then(|| u32::from(found) - 97)?;
			partial.letters[index.min(2)] = Some(letter);
		}
		if let Some(size) = rest.next() {
			let size = u8::try_from(u32::from(size).checked_sub(97)?).ok()?;
			partial.size = (size <= 7).then_some(size);
			partial.size?;
		}
		partial.digits = rest.as_str();
		let (hundreds, number) = partial
			.digits
			.split_once('-')
			.unwrap_or(("", partial.digits));
		let is_number = |text: &str| {
			text.bytes().all(|byte| byte.is_ascii_digit())
				&& (text.len() < 2 || !text.starts_with('0'))
		};
		let dashed = partial.digits.contains('-');
		(is_number(hundreds) && is_number(number) && (!dashed || !matches!(hundreds, "" | "0")))
			.then_some(partial)
	}

	/// The numbers before the dash that the text allows, each with the digits that
	/// must follow.
	fn hundreds(self) -> Vec<(u32, Box<str>)> {
		let last = CELLS / LETTERED;
		if let Some((hundreds, number)) = self.digits.split_once('-') {
			return hundreds
				.parse()
				.ok()
				.filter(|&hundreds| hundreds <= last)
				.map(|hundreds| (hundreds, number.into()))
				.into_iter()
				.collect();
		}
		// Digits without a dash can be the number itself, or the start of what
		// comes before a dash.
		std::iter::once((0, self.digits.into()))
			.chain(
				(1..=last)
					.filter(|hundreds| hundreds.to_string().starts_with(self.digits))
					.map(|hundreds| (hundreds, "".into())),
			)
			.collect()
	}

	/// The cubes of a place that the text allows, if there are few enough to list.
	fn cubes(
		self,
		first_cube: impl Fn(u8) -> Option<[u16; 3]>,
		whole: bool,
	) -> Option<Vec<Numbered>> {
		let [Some(one), Some(two), three] = self.letters else {
			return None;
		};
		let mut cubes = Vec::new();
		for (hundreds, digits) in self.hundreds() {
			for three in three.map_or(0..26, |three| three..three + 1) {
				let cell = hundreds * LETTERED + three * 676 + two * 26 + one;
				if cell >= CELLS {
					continue;
				}
				let cell = [cell, cell >> 7, cell >> 14].map(|at| (at & 127) as u16);
				for size in self.size.map_or(0..=7, |size| size..=size) {
					// A sector has fewer large cubes than small ones. How far a region
					// reaches isn't known.
					if whole && cell.iter().any(|&at| at >> (7 - size) > 0) {
						continue;
					}
					let Some(first) = first_cube(size) else {
						continue;
					};
					let position =
						std::array::from_fn(|axis| first[axis].saturating_add(cell[axis]));
					if let Some(cube) = Cube::new(size, position) {
						let digits = digits.clone();
						cubes.push(Numbered { cube, digits });
					}
				}
			}
		}
		Some(cubes)
	}
}

/// The sectors and regions with systems whose generated names can start with a
/// text in any letter case, in the order of their names.
///
/// An empty text gives all of them. This doesn't find a system with a name of its own,
/// such as `Sol`: look among the stored names for that.
#[must_use]
pub fn starting_with(text: &str) -> Vec<Candidates> {
	let text = text.to_ascii_lowercase();
	let mut found: Vec<_> = NAMES
		.places
		.iter()
		.filter_map(|(name, place)| {
			// What the name of the place leaves of the text.
			let rest = match text.strip_prefix(&**name) {
				Some("") => "",
				Some(rest) => rest.strip_prefix(' ')?,
				None => name.starts_with(&text).then_some("")?,
			};
			let partial = Partial::parse(rest)?;
			let (name, place, cubes) = match place {
				Place::Sector(sector) => (
					*NAMES.sectors.get(sector)?,
					NamedPlace::Sector(*sector),
					partial.cubes(|size| Some(sector.first_cube(size)), true),
				),
				Place::Region(index) => {
					let region = &NAMES.regions[*index];
					let cubes = partial.cubes(|size| region.first_cube(size), false);
					(region.name, NamedPlace::Region(region.id), cubes)
				}
			};
			let possible = cubes.as_ref().is_none_or(|cubes| !cubes.is_empty());
			possible.then_some(Candidates { name, place, cubes })
		})
		.collect();
	found.sort_unstable_by_key(|candidates| candidates.name);
	found
}
