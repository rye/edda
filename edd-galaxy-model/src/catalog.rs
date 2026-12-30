//! Commodities, ship modules, ships and on-foot materials that the model knows.
//!
//! The tables are part of the program. The place of an item in its table, counted from 1,
//! is its code in the [`vocabulary`](crate::vocabulary) of the same kind, and databases
//! store it. So lines are only ever added to the end of the tables. An item that a game
//! update brings is a [`Code::New`](crate::vocabulary::Code::New) until somebody adds it
//! here. The code that a store gives it, from
//! [`FIRST_NEW_CODE`](crate::vocabulary::FIRST_NEW_CODE) on, has no place in the tables.
//!
//! ```
//! use edd_galaxy_model::{catalog::COMMODITIES, vocabulary::COMMODITY};
//!
//! let code = COMMODITY.code("Gold").expect("a known commodity");
//! let gold = COMMODITIES.get(usize::try_from(code - 1)?).expect("a code of the model");
//! assert_eq!((gold.symbol, gold.name), ("gold", Some("Gold")));
//! # Ok::<_, std::num::TryFromIntError>(())
//! ```
use crate::vocabulary::Term;
use std::sync::LazyLock;

/// A good that stations trade by the ton.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Commodity {
	/// The game's own name for it, in lower case. It is also the name of its term in
	/// [`COMMODITY`](crate::vocabulary::COMMODITY).
	pub symbol: &'static str,
	/// The game's number for it, which is not its code. `None` if it is not known.
	pub game_id: Option<i64>,
	/// The name that players see. `None` if it is not known.
	pub name: Option<&'static str>,
	/// The group in which the game lists it, for example `Metals`. `None` if it is not
	/// known.
	pub category: Option<&'static str>,
	/// Sold in limited amounts by a few stations.
	pub rare: bool,
}

/// A part of a ship that stations sell, such as a power plant, a weapon or armor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Module {
	/// The game's own name for it, in lower case. It tells apart sizes and qualities that
	/// share a [`name`](Self::name), and is also the name of its term in
	/// [`MODULE`](crate::vocabulary::MODULE).
	pub symbol: &'static str,
	/// The game's number for it, which is not its code. `None` if it is not known.
	pub game_id: Option<i64>,
	/// The name that players see, for example `Power Plant`. `None` if it is not known.
	pub name: Option<&'static str>,
	/// Where in a ship it goes, for example `standard` for the core parts, `internal`,
	/// `hardpoint` or `utility`. `None` if it is not known.
	pub category: Option<&'static str>,
	/// The size as the game shows it, such as the 5 of a 5A power plant. `None` if it is
	/// not known.
	pub class: Option<i16>,
	/// The quality as the game shows it, such as the `A` of a 5A power plant. `None` if
	/// it is not known.
	pub rating: Option<&'static str>,
	/// The only ship that the module fits, by the name that players see. Armor is made
	/// for one ship. `None` for other modules, and if the ship is not known.
	pub ship: Option<&'static str>,
}

/// A ship that stations sell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ship {
	/// The game's own name for it, in lower case. It is also the name of its term in
	/// [`SHIP`](crate::vocabulary::SHIP).
	pub symbol: &'static str,
	/// The game's number for it, which is not its code. `None` if it is not known.
	pub game_id: Option<i64>,
	/// The name that players see. `None` if it is not known.
	pub name: Option<&'static str>,
}

/// Something that a commander on foot collects. Carriers trade it at their bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnfootMaterial {
	/// The game's own name for it, in lower case. It is also the name of its term in
	/// [`ONFOOT_MATERIAL`](crate::vocabulary::ONFOOT_MATERIAL).
	pub symbol: &'static str,
	/// The game's number for it, which is not its code. `None` if it is not known.
	pub game_id: Option<i64>,
	/// The name that players see. `None` if it is not known.
	pub name: Option<&'static str>,
	/// The group in which the game lists it, for example `Component` or `Data`. `None` if
	/// it is not known.
	pub category: Option<&'static str>,
}

/// Every commodity that the model knows, in the order of the codes, which count from 1.
pub static COMMODITIES: LazyLock<Vec<Commodity>> = LazyLock::new(|| {
	rows(
		include_str!("../data/commodities.tsv"),
		|[symbol, game_id, name, category, rare]| Commodity {
			symbol,
			game_id: game_id.parse().ok(),
			name: text(name),
			category: text(category),
			rare: rare == "yes",
		},
	)
});

/// Every module that the model knows, in the order of the codes, which count from 1.
pub static MODULES: LazyLock<Vec<Module>> = LazyLock::new(|| {
	rows(
		include_str!("../data/modules.tsv"),
		|[symbol, game_id, name, category, class, rating, ship]| Module {
			symbol,
			game_id: game_id.parse().ok(),
			name: text(name),
			category: text(category),
			class: class.parse().ok(),
			rating: text(rating),
			ship: text(ship),
		},
	)
});

/// Every ship that the model knows, in the order of the codes, which count from 1.
pub static SHIPS: LazyLock<Vec<Ship>> = LazyLock::new(|| {
	rows(
		include_str!("../data/ships.tsv"),
		|[symbol, game_id, name]| Ship {
			symbol,
			game_id: game_id.parse().ok(),
			name: text(name),
		},
	)
});

/// Every on-foot material that the model knows, in the order of the codes, which count
/// from 1.
pub static ONFOOT_MATERIALS: LazyLock<Vec<OnfootMaterial>> = LazyLock::new(|| {
	rows(
		include_str!("../data/onfoot_materials.tsv"),
		|[symbol, game_id, name, category]| OnfootMaterial {
			symbol,
			game_id: game_id.parse().ok(),
			name: text(name),
			category: text(category),
		},
	)
});

fn text(field: &'static str) -> Option<&'static str> {
	(!field.is_empty()).then_some(field)
}

/// The rows of a table without their ID, which has to be the row's place.
fn rows<T, const N: usize>(table: &'static str, read: impl Fn([&'static str; N]) -> T) -> Vec<T> {
	table
		.lines()
		.filter(|line| !line.starts_with('#'))
		.zip(1_u32..)
		.map(|(line, place)| {
			let (id, rest) = line.split_once('\t').unwrap_or_default();
			let fields = rest.split('\t').collect::<Vec<_>>().try_into();
			match fields {
				Ok(fields) if id == place.to_string() => read(fields),
				// The tables are part of the build, and a test reads them all.
				_ => panic!("malformed row {place}: {line}"),
			}
		})
		.collect()
}

pub(crate) fn terms<T>(
	items: &[T],
	names: impl Fn(&T) -> (&'static str, Option<&'static str>),
) -> Vec<Term> {
	items
		.iter()
		.zip(1..)
		.map(|(item, code)| {
			let (symbol, alias) = names(item);
			Term {
				code,
				name: symbol.into(),
				aliases: alias.into_iter().map(Into::into).collect(),
			}
		})
		.collect()
}
