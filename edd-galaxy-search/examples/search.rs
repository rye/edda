//! Runs one search from the command line: `search body '{"landable": true}' 0 0 0 100`.
use anyhow::{Context, Result, bail};
use edd_galaxy_search::{
	BodySearch, DEFAULT_TIME, Near, ResolvedBodySearch, RouteSearch, TOUR_TIME, TourSearch,
	Traveler, find_bodies, find_carrier_materials, find_changes, find_colonies, find_gaps,
	find_markets, find_materials, find_opportunities, find_stations, find_systems, find_trades,
	list_terms, locate, plan_tour, plot_route, read_history, read_station, read_systems,
	search_hotspots,
};
use sqlx::{Connection, PgConnection};
use std::time::Instant;

#[tokio::main]
async fn main() -> Result<()> {
	let arguments: Vec<_> = std::env::args().skip(1).collect();
	let [kind, search, x, y, z, radius] = &arguments[..] else {
		bail!("usage: search KIND JSON X Y Z RADIUS");
	};
	let near = Near::new([x.parse()?, y.parse()?, z.parse()?], radius.parse()?, 5)?;
	let mut db = PgConnection::connect(&std::env::var("DATABASE_URL")?).await?;
	let start = Instant::now();
	macro_rules! run {
		($find:ident) => {
			serde_json::to_value(
				$find(&mut db, &serde_json::from_str(search)?, &near, DEFAULT_TIME).await?,
			)?
		};
		($read:ident, $with:tt) => {
			serde_json::to_value($read(&mut db, &serde_json::from_str(search)?).await?)?
		};
	}
	let found = match &**kind {
		"body" => {
			let request: BodySearch = serde_json::from_str(search)?;
			let resolved = ResolvedBodySearch::include_all(&request)?;
			serde_json::to_value(find_bodies(&mut db, &resolved, &near, DEFAULT_TIME).await?)?
		}
		"system" => run!(find_systems),
		"station" => run!(find_stations),
		"market" => run!(find_markets),
		"trade" => run!(find_trades),
		"hotspot" => run!(search_hotspots),
		"material" => run!(find_materials),
		"carrier-material" => run!(find_carrier_materials),
		"change" => run!(find_changes),
		"colony" => run!(find_colonies),
		"opportunity" => run!(find_opportunities),
		"boxel-gap" => serde_json::to_value(
			find_gaps(&mut db, &serde_json::from_str(search)?, DEFAULT_TIME).await?,
		)?,
		"route" => {
			// It has its own start and end, and does not need a place.
			let search: RouteSearch = serde_json::from_str(search)?;
			let from = search.from_system.as_deref().unwrap_or_default();
			let (from, to) = (
				locate(&mut db, from).await?.context("unknown start")?,
				locate(&mut db, &search.to_system)
					.await?
					.context("unknown end")?,
			);
			serde_json::to_value(plot_route(&mut db, from, to, &search.rules, DEFAULT_TIME).await?)?
		}
		"tour" => {
			// For a commander without a journal.
			let search: TourSearch = serde_json::from_str(search)?;
			let from = search.from_system.as_deref().unwrap_or_default();
			let from = locate(&mut db, from).await?.context("unknown start")?;
			let to = match &search.to_system {
				Some(name) => Some(locate(&mut db, name).await?.context("unknown end")?),
				None => None,
			};
			let traveler = Traveler::default();
			serde_json::to_value(plan_tour(&mut db, &search, from, to, traveler, TOUR_TIME).await?)?
		}
		"history" => run!(read_history, ()),
		"read-system" => run!(read_systems, ()),
		"read-station" => run!(read_station, ()),
		"terms" => serde_json::to_value(list_terms(&mut db, search).await?)?,
		_ => bail!("no such search"),
	};
	println!("{}", serde_json::to_string_pretty(&found)?);
	eprintln!("{} ms", start.elapsed().as_millis());
	Ok(())
}
