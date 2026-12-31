//! Where to buy or sell, and what to trade between two stations.
use crate::{
	Found, Near, SearchError, StationSearch, measure,
	near::{Best, Otherwise, Shell, walk_or_with_execution},
	refuse, refuse_unless,
	station::{self, push_age},
	terms::{goods, name_of},
};
use anyhow::{Context, Result};
use edd_galaxy_model::vocabulary::{COMMODITY, STATION_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use std::{collections::HashMap, time::Duration};
pub(crate) mod row;
pub use row::{MarketFound, MarketRow};

/// What the player wants to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Side {
	/// Buy, so find who sells.
	#[default]
	Buy,
	/// Sell, so find who buys.
	Sell,
}

/// Which offers come first in the answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Order {
	/// The best price first.
	#[default]
	Price,
	/// Nearest first.
	Distance,
}

/// What to buy or sell, and at what kind of station. Give either `commodity` or `rare`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct MarketSearch {
	/// A name or the game's symbol, for example platinum. Leave it out with `rare`.
	pub commodity: Option<String>,
	/// Any of the rare goods that only a few stations sell, instead of one `commodity`.
	pub rare: bool,
	/// What the player does. `buy`, if left out, finds stations that sell the
	/// commodity, and `sell` finds stations that want it.
	pub side: Side,
	/// Least supply when buying, or demand when selling, in tons. 1 if left out, and
	/// with 0 stations count that trade it but have nothing left or need no more.
	pub min_quantity: Option<i32>,
	/// Most credits to pay when buying, or least to get when selling, for a ton.
	pub price_limit: Option<i32>,
	/// The market was reported within so many hours.
	pub max_market_age_hours: Option<i32>,
	/// The best price first if left out: the lowest when buying, the highest when
	/// selling.
	pub order: Order,
	/// What the station must be like.
	pub station: StationSearch,
}

/// A market counts only in the system where it was reported. A station that has
/// moved since may trade something else by now.
const IN_PLACE: &str = " AND coalesce(t.market_system = t.system_address, true)";

/// Finds stations that sell or buy a commodity. [`MarketRow`] says what a row has.
///
/// A market counts only in the system where it was reported. A carrier that has moved
/// since is left out until somebody reports its market again.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example for an
/// unknown commodity, and [`SearchError::Execution`] if the database fails or a row does
/// not have the expected fields.
pub async fn find_markets(
	db: &mut PgConnection,
	search: &MarketSearch,
	near: &Near,
	time: Duration,
) -> Result<MarketFound, SearchError> {
	find_markets_with_execution(db, search, near, time, &mut crate::Execution::ordinary()).await
}

/// Like [`find_markets`], and it can go on where an earlier search ended.
///
/// [`Checkpoint`](crate::Checkpoint) explains how. The filter and the area must be those
/// of the search that the checkpoint is from.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the checkpoint is from another area, if the database
/// fails, or if a row does not have the expected fields.
pub async fn find_markets_with_execution(
	db: &mut PgConnection,
	search: &MarketSearch,
	near: &Near,
	time: Duration,
	execution: &mut crate::Execution,
) -> Result<MarketFound, SearchError> {
	let (found, filter) = select(db, search, near, time, execution).await?;
	let mut found = MarketFound::try_from(found)?;
	for row in &mut found.rows {
		row.technology_broker = filter.broker(Some(row.station.id.get()));
	}
	Ok(found)
}

/// The rows as the database builds them, and the station filter that chose them.
async fn select(
	db: &mut PgConnection,
	search: &MarketSearch,
	near: &Near,
	time: Duration,
	execution: &mut crate::Execution,
) -> Result<(Found, station::Filter)> {
	let commodities = match (&search.commodity, search.rare) {
		(Some(name), false) => goods(db, &COMMODITY, std::slice::from_ref(name)).await?,
		(None, true) => {
			let _measured = measure::statement();
			sqlx::query_scalar("SELECT id FROM galaxy.commodity WHERE rare")
				.fetch_all(&mut *db)
				.await?
		}
		_ => return Err(refuse("name a commodity, or ask for rare goods").into()),
	};
	let filter = station::Filter::new(db, &search.station).await?;
	let limit = near.sql_limit()?;
	let least = search.min_quantity.unwrap_or(1);
	let (price, quantity, limited) = match search.side {
		Side::Buy => ("m.buy_price", "m.supply", "<="),
		Side::Sell => ("m.sell_price", "m.demand", ">="),
	};
	// The first part of the order is one that an index of the prices has.
	let (best, rank, first) = match (search.order, search.side) {
		(Order::Distance, _) => (Best::Nearest, "0::float8", "distance"),
		(Order::Price, Side::Buy) => (Best::Ranked, "-m.buy_price::float8", "m.buy_price"),
		(Order::Price, Side::Sell) => (Best::Ranked, "m.sell_price::float8", "m.sell_price DESC"),
	};
	let columns =
		format!("m.commodity_id, m.buy_price, m.sell_price, m.supply, m.demand, {rank} AS rank");
	let stations = |query: &mut QueryBuilder<Postgres>, shell: &Shell| {
		shell.bound(query, "t");
		query.push(" AND t.market_at IS NOT NULL").push(IN_PLACE);
		push_age(query, "market_at", search.max_market_age_hours);
		filter.push(query);
	};
	let offers = |query: &mut QueryBuilder<Postgres>| {
		query.push(format!(" AND {price} > 0 AND {quantity} >= "));
		query.push_bind(least);
		if least > 0 {
			// Says that the index has all of them.
			query.push(format!(" AND {quantity} > 0"));
		}
		if let Some(most) = search.price_limit {
			query
				.push(format!(" AND {price} {limited} "))
				.push_bind(most);
		}
		query.push(format!(
			" ORDER BY {first}, distance, t.system_address, t.id, m.commodity_id LIMIT "
		));
		query.push_bind(limit);
	};
	let answer = || {
		let mut query = QueryBuilder::new("SELECT f.distance, f.rank, ");
		query.push(station::answer("f"));
		query.push(
			" || jsonb_build_object('commodity', (SELECT coalesce(name, symbol)
					FROM galaxy.commodity WHERE id = f.commodity_id),
				'buy_price', f.buy_price, 'sell_price', f.sell_price,
				'supply', f.supply, 'demand', f.demand) AS row FROM (",
		);
		query
	};
	let order = ") AS f ORDER BY f.rank DESC, f.distance, f.system_address, f.id, f.commodity_id";
	// Goes down the index of the prices of each commodity. All that this reads of
	// an offer is in the index until it is clear which ones are the answer. Offers
	// of nothing are not in it.
	let whole = (least > 0).then(|| {
		let whole = Shell::whole(near);
		let mut query = answer();
		query.push(format!("SELECT t.*, b.distance, {columns} FROM unnest("));
		query.push_bind(commodities.clone());
		query.push(") AS c (id) CROSS JOIN LATERAL (SELECT t.id, ");
		whole.distance(&mut query, "t");
		query.push(
			" AS distance FROM galaxy.market AS m
			JOIN galaxy.station AS t ON t.id = m.station_id WHERE ",
		);
		stations(&mut query, &whole);
		query.push(" AND m.commodity_id = c.id");
		offers(&mut query);
		query.push(
			") AS b JOIN galaxy.station AS t ON t.id = b.id
			JOIN galaxy.market AS m ON m.station_id = b.id AND m.commodity_id = c.id",
		);
		query.push(order).push(" LIMIT ");
		query.push_bind(limit);
		Otherwise::Whole(query)
	});
	// Looks at the markets of one station after the other, the nearest first. If
	// that is also the order of the answer, it ends when there are enough.
	let found = walk_or_with_execution(db, near, best, time, execution, whole, |shell| {
		let mut query = answer();
		query.push(format!("SELECT t.*, {columns} FROM (SELECT t.*, "));
		shell.distance(&mut query, "t");
		query.push(" AS distance FROM galaxy.station AS t WHERE ");
		stations(&mut query, shell);
		query.push(
			" ORDER BY distance, t.system_address, t.id OFFSET 0) AS t
			JOIN galaxy.market AS m ON m.station_id = t.id WHERE m.commodity_id = ANY(",
		);
		query.push_bind(commodities.clone()).push(")");
		offers(&mut query);
		query.push(order);
		query
	})
	.await?;
	Ok((found, filter))
}

/// What a pilot wants from a trade route between two stations and back.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct TradeSearch {
	/// Farthest distance between the two stations in light-years, 0 to 500, 40 if left
	/// out.
	pub max_hop_ly: f32,
	/// Tons that the ship carries, 100 if left out. A station must supply and demand as
	/// much.
	pub cargo: i32,
	/// The markets of both stations were reported within so many hours, 48 if left out.
	pub max_market_age_hours: i32,
	/// What both stations must be like.
	pub station: StationSearch,
}

impl Default for TradeSearch {
	fn default() -> Self {
		Self {
			max_hop_ly: 40.0,
			cargo: 100,
			max_market_age_hours: 48,
			station: StationSearch::default(),
		}
	}
}

/// Stations that one search for trade routes compares.
const MOST_STATIONS: i64 = 1_500;

struct Market {
	row: Value,
	position: [f32; 3],
	/// By commodity: price to buy at, or price to sell at.
	sells: HashMap<i16, i32>,
	buys: HashMap<i16, i32>,
}

/// Finds the pairs of stations with the highest profit for a ton there and back.
///
/// It compares only the nearest stations to the point, at most 1,500. The answer is
/// complete when these were compared, also if the radius has more.
/// [`Found::searched_radius_ly`] says how far they reach.
///
/// Each row of the answer is one pair of stations, the highest `profit_per_ton` first:
///
/// - `first` and `second`: the station nearer to the point and the other one. Each has
///   `station` (its name), `type`, `id`, `system` (only the name), `arrival_ls`,
///   `market_at` and `distance_ly` from the point. If the request asks for a kind of
///   technology broker, it also has `technology_broker`.
/// - `hop_ly`: how far they are apart
/// - `there`: what to bring from the first to the second station, with `commodity`,
///   `buy_price`, `sell_price` and `profit_per_ton`. Null if nothing makes a profit.
/// - `back`: the same from the second to the first
/// - `profit_per_ton`: the profits of both ways together
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example if
/// [`TradeSearch::max_hop_ly`] is not 0 to 500, and [`SearchError::Execution`] if the
/// database fails.
pub async fn find_trades(
	db: &mut PgConnection,
	search: &TradeSearch,
	near: &Near,
	time: Duration,
) -> Result<Found, SearchError> {
	near.check()?;
	refuse_unless!(
		(0.0..=500.0).contains(&search.max_hop_ly),
		"the hop must be 0 to 500 light-years"
	);
	let filter = station::Filter::new(db, &search.station).await?;
	// The candidate walk has its own work limit; the request stays unchanged.
	let candidate_limit = usize::try_from(MOST_STATIONS).context("the candidate limit")?;
	let cargo = search.cargo.max(1);
	let mut found =
		crate::near::walk_candidates(db, near, candidate_limit, time, &|shell: &Shell| {
			let mut query = QueryBuilder::new(format!(
			"SELECT f.distance, jsonb_build_object('station', f.name, 'type', {kind}, 'id', f.id::text,
				'system', (SELECT galaxy.system_name(s.address, s.region, s.name) FROM galaxy.system AS s
					WHERE s.address = f.system_address),
				'arrival_ls', f.arrival_ls, 'market_at', f.market_at, 'distance_ly', f.distance,
				'x', f.x, 'y', f.y, 'z', f.z,
				'goods', (SELECT jsonb_agg(jsonb_build_array(m.commodity_id,
						CASE WHEN m.supply >= ",
			kind = name_of(&STATION_TYPE, "f.kind"),
		));
			query.push_bind(cargo);
			query.push(" THEN m.buy_price ELSE 0 END, CASE WHEN m.demand >= ");
			query.push_bind(cargo);
			query.push(
			" THEN m.sell_price ELSE 0 END)) FROM galaxy.market AS m WHERE m.station_id = f.id)) AS row
			FROM (SELECT t.*, ",
		);
			shell.distance(&mut query, "t");
			query.push(" AS distance FROM galaxy.station AS t WHERE ");
			shell.bound(&mut query, "t");
			query.push(IN_PLACE);
			push_age(&mut query, "market_at", Some(search.max_market_age_hours));
			filter.push(&mut query);
			query.push(" ORDER BY distance, t.system_address, t.id LIMIT ");
			query.push_bind(MOST_STATIONS);
			query.push(") AS f ORDER BY f.distance, f.system_address, f.id");
			query
		})
		.await?;
	measure::finished(found.search_complete);
	filter.describe_brokers(&mut found.rows);
	let measured = measure::statement();
	let names: HashMap<i16, String> =
		sqlx::query_as("SELECT id, coalesce(name, symbol) FROM galaxy.commodity")
			.fetch_all(db)
			.await?
			.into_iter()
			.collect();
	drop(measured);
	let markets: Vec<Market> = found.rows.into_iter().map(Market::new).collect();
	Ok(Found {
		rows: best_pairs(&markets, search.max_hop_ly, near.limit, &names),
		..found
	})
}

impl Market {
	fn new(mut row: Value) -> Self {
		// Every stored station has a position, so none is ever set to 0 here.
		#[expect(
			clippy::cast_possible_truncation,
			reason = "it was an f32 in the table"
		)]
		let position = ["x", "y", "z"].map(|axis| row[axis].as_f64().unwrap_or_default() as f32);
		let mut market = Self {
			row: Value::Null,
			position,
			sells: HashMap::new(),
			buys: HashMap::new(),
		};
		for good in row["goods"].as_array().into_iter().flatten() {
			let number = |at: usize| good[at].as_i64().unwrap_or_default();
			let Ok(id) = i16::try_from(number(0)) else {
				continue;
			};
			for (prices, at) in [(&mut market.sells, 1), (&mut market.buys, 2)] {
				if let Some(price) = i32::try_from(number(at)).ok().filter(|price| *price > 0) {
					prices.insert(id, price);
				}
			}
		}
		if let Some(fields) = row.as_object_mut() {
			for field in ["x", "y", "z", "goods"] {
				fields.remove(field);
			}
		}
		market.row = row;
		market
	}

	/// The best cargo from here to there: its profit for a ton, and what it is.
	fn cargo_to(&self, other: &Self) -> Option<(i32, i16)> {
		self.sells
			.iter()
			.filter_map(|(id, price)| Some((other.buys.get(id)? - price, *id)))
			.filter(|(profit, _)| *profit > 0)
			.max()
	}
}

fn best_pairs(
	markets: &[Market],
	max_hop: f32,
	limit: usize,
	names: &HashMap<i16, String>,
) -> Vec<Value> {
	let mut pairs = Vec::new();
	for (at, first) in markets.iter().enumerate() {
		for second in &markets[at + 1..] {
			let hop = first
				.position
				.iter()
				.zip(second.position)
				.map(|(a, b)| (a - b).powi(2))
				.sum::<f32>()
				.sqrt();
			if hop > max_hop {
				continue;
			}
			let (there, back) = (first.cargo_to(second), second.cargo_to(first));
			let profit =
				there.map_or(0, |(profit, _)| profit) + back.map_or(0, |(profit, _)| profit);
			if profit > 0 {
				pairs.push((profit, hop, first, second, there, back));
			}
		}
		// Enough to choose from, and not a list that grows with the square.
		if pairs.len() > 50_000 {
			pairs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1)));
			pairs.truncate(limit);
		}
	}
	pairs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1)));
	pairs.truncate(limit);
	let cargo = |cargo: Option<(i32, i16)>, from: &Market, to: &Market| {
		cargo.map(|(profit, id)| {
			json!({
				"commodity": names.get(&id),
				"buy_price": from.sells.get(&id),
				"sell_price": to.buys.get(&id),
				"profit_per_ton": profit,
			})
		})
	};
	pairs
		.into_iter()
		.map(|(profit, hop, first, second, there, back)| {
			json!({
				"first": first.row,
				"second": second.row,
				"hop_ly": hop,
				"there": cargo(there, first, second),
				"back": cargo(back, second, first),
				"profit_per_ton": profit,
			})
		})
		.collect()
}
