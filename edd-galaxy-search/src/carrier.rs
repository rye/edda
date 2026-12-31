//! Where fleet carriers sell or buy what commanders collect on foot.
use crate::{
	MarketOrder, Near, SearchError, Side,
	near::{Best, Otherwise, Shell, walk_or_with_execution},
	station,
	terms::goods,
};
use anyhow::Result;
use edd_galaxy_model::vocabulary::ONFOOT_MATERIAL;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, QueryBuilder};
use std::time::Duration;
mod row;
pub use row::{CarrierMaterialFound, CarrierMaterialRow};

/// What fleet carriers must sell or buy at their bar, where commanders trade what they
/// collect on foot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct CarrierMaterialSearch {
	/// A name or the game's symbol, for example aerogel.
	pub material: String,
	/// Whether the player wants to buy or sell the material. Buy if left out.
	pub side: Side,
	/// Least number for sale when buying, or still wanted when selling. 1 if left
	/// out.
	pub min_quantity: Option<i32>,
	/// Most credits to pay, or least to get, for one.
	pub price_limit: Option<i32>,
	/// The carrier's list was reported within so many hours.
	pub max_age_hours: Option<i32>,
	/// Which offers come first. The best price if left out.
	pub order: MarketOrder,
}

/// Finds fleet carriers whose bar sells or buys a material.
///
/// [`CarrierMaterialRow`] says what a row has. A report about a bar does not say where the
/// carrier is, so it can have jumped since it was last seen in the system of the row, at
/// [`CarrierMaterialRow::placed_at`].
///
/// ```
/// use edd_galaxy_search::CarrierMaterialFound;
/// fn offers(found: &CarrierMaterialFound) -> Vec<(i64, &str, i32, i32)> {
///     found.rows.iter().map(|row| (row.station.id.get(), row.material.as_str(),
///         row.price, row.quantity)).collect()
/// }
/// ```
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example for a
/// missing or unknown material, and [`SearchError::Execution`] if the database fails or a
/// row does not have the expected fields.
pub async fn find_carrier_materials(
	db: &mut PgConnection,
	search: &CarrierMaterialSearch,
	near: &Near,
	time: Duration,
) -> Result<CarrierMaterialFound, SearchError> {
	find_carrier_materials_with_execution(db, search, near, time, &mut crate::Execution::ordinary())
		.await
}

/// Like [`find_carrier_materials`], and it can go on where an earlier search ended.
///
/// [`Checkpoint`](crate::Checkpoint) explains how. The filter and the area must be those
/// of the search that the checkpoint is from.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the checkpoint is from another area, if the database
/// fails, or if a row does not have the expected fields.
pub async fn find_carrier_materials_with_execution(
	db: &mut PgConnection,
	search: &CarrierMaterialSearch,
	near: &Near,
	time: Duration,
	execution: &mut crate::Execution,
) -> Result<CarrierMaterialFound, SearchError> {
	let name = std::slice::from_ref(&search.material);
	let material = goods(db, &ONFOOT_MATERIAL, name).await?[0];
	let limit = near.sql_limit()?;
	let is_sale = search.side == Side::Buy;
	let limited = if is_sale { "<=" } else { ">=" };
	let (best, rank, first) = match (search.order, search.side) {
		(MarketOrder::Distance, _) => (Best::Nearest, "0::float8", ""),
		(MarketOrder::Price, Side::Buy) => (Best::Ranked, "-price::float8", "price, "),
		(MarketOrder::Price, Side::Sell) => (Best::Ranked, "price::float8", "price DESC, "),
	};
	let statement = |shell: &Shell| {
		let mut query = QueryBuilder::new("SELECT f.distance, f.rank, ");
		query.push(station::answer("f"));
		query.push(
			" || jsonb_build_object('material', (SELECT coalesce(name, symbol)
					FROM galaxy.onfoot_material WHERE id = f.material),
				'price', f.price, 'quantity', f.quantity, 'materials_at', f.materials_at,
				'placed_at', coalesce(f.placed_at, f.updated_at)) AS row
			FROM (SELECT t.*, c.material, c.price, c.quantity, c.observed_at AS materials_at, ",
		);
		query.push(rank).push(" AS rank, ");
		shell.distance(&mut query, "t");
		// No carrier has more than one list of a side, so these are read first. In
		// order of price the carriers are then looked up until there are enough.
		query.push(
			" AS distance FROM (SELECT c.*, c.prices[at] AS price, c.quantities[at] AS quantity
				FROM (SELECT c.*, array_position(c.materials, m.id) AS at, m.id AS material
					FROM (VALUES (",
		);
		query.push_bind(material);
		query.push(
			")) AS m (id) JOIN galaxy.carrier_material AS c ON c.materials @> ARRAY[m.id]
					WHERE c.is_sale = ",
		);
		query.push_bind(is_sale);
		if let Some(hours) = search.max_age_hours {
			query.push(" AND c.observed_at >= now() - make_interval(hours => ");
			query.push_bind(hours.clamp(0, 1_000_000)).push(")");
		}
		query.push(format!(" OFFSET 0) AS c ORDER BY {first}station_id"));
		query.push(") AS c JOIN galaxy.station AS t ON t.id = c.station_id WHERE ");
		shell.bound(&mut query, "t");
		query.push(" AND c.quantity >= ");
		query.push_bind(search.min_quantity.unwrap_or(1));
		if let Some(most) = search.price_limit {
			query
				.push(format!(" AND c.price {limited} "))
				.push_bind(most);
		}
		query.push(format!(
			" ORDER BY {first}distance, t.system_address, t.id LIMIT "
		));
		query.push_bind(limit);
		query.push(") AS f ORDER BY f.rank DESC, f.distance, f.system_address, f.id");
		query
	};
	let otherwise = match best {
		Best::Nearest => {
			let mut few = QueryBuilder::new(
				"SELECT station_id FROM galaxy.carrier_material WHERE materials @> ",
			);
			few.push_bind(vec![material]);
			few.push(" AND is_sale = ").push_bind(is_sale);
			Otherwise::Few(few)
		}
		Best::Ranked => Otherwise::Whole(statement(&Shell::whole(near))),
	};
	let found =
		walk_or_with_execution(db, near, best, time, execution, Some(otherwise), statement).await?;
	Ok(found.try_into()?)
}
