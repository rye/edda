//! Commodities, ship modules, ships and on-foot materials. A line's ID is stored in databases, so
//! lines are only ever added to the end of the tables.
use crate::vocabulary::Term;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Commodity {
	pub symbol: &'static str,
	pub game_id: Option<i64>,
	/// The name that players see.
	pub name: Option<&'static str>,
	pub category: Option<&'static str>,
	/// Sold in limited amounts by a few stations.
	pub rare: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Module {
	pub symbol: &'static str,
	pub game_id: Option<i64>,
	pub name: Option<&'static str>,
	pub category: Option<&'static str>,
	pub class: Option<i16>,
	pub rating: Option<&'static str>,
	/// The only ship that the module fits, by the name that players see.
	pub ship: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ship {
	pub symbol: &'static str,
	pub game_id: Option<i64>,
	pub name: Option<&'static str>,
}

/// Something that a commander on foot collects, which fleet carriers trade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnfootMaterial {
	pub symbol: &'static str,
	pub game_id: Option<i64>,
	pub name: Option<&'static str>,
	pub category: Option<&'static str>,
}

/// The items in the order of their IDs, which count from 1.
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

/// The items in the order of their IDs, which count from 1.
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

/// The items in the order of their IDs, which count from 1.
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

/// The items in the order of their IDs, which count from 1.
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
