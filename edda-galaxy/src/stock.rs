//! Modules and ships for sale, from EDDN `outfitting/2`, `outfitting/3` and
//! `shipyard/2` messages, and the materials that fleet carriers trade, from
//! `fcmaterials_journal/1` and `fcmaterials_capi/1`.
use crate::{
	IngestReport, Patch,
	eddn_identity::{self, Identity},
	plausible,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use sqlx::{Connection, PgConnection};
use std::sync::Once;

mod materials;

/// `source` of every row, numbered as in the body projections.
const EDDN: i16 = 3;
/// Stations that list a symbol, up to which a search starts from them instead of
/// from the nearby systems. Both find the same stations. The first costs a few
/// lookups per station at any distance.
const SPARSE: i64 = 4_096;
/// Bounds a search that starts from the nearby systems. The index holds only two
/// axes, so near Sol 100 Ly already means reading about 90,000 systems.
const MAX_RADIUS_LY: f64 = 100.0;
/// Outcome of a message that cannot be stored because the table is missing.
pub const UNSUPPORTED: &str = "unsupported_schema";
pub const MISSING: &str = "the station stock table is missing; run migrate (migration 0063)";

/// What a list holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
	Module,
	Ship,
	/// On-foot materials that the bartender of a fleet carrier sells.
	MaterialSale,
	/// On-foot materials that the bartender of a fleet carrier buys.
	MaterialPurchase,
}

/// One complete list in its stored form.
#[derive(Debug, PartialEq)]
pub(crate) struct List {
	kind: Kind,
	/// Sorted and without repeats.
	symbols: Vec<String>,
	/// Price and quantity by symbol, for materials.
	items: Option<Value>,
}

impl Kind {
	/// What messages of a schema such as `outfitting/2` list. A message about
	/// materials has two lists, so its schema has no single kind.
	pub(crate) fn of_schema(schema: &str) -> Option<Self> {
		match schema {
			"outfitting/2" | "outfitting/3" => Some(Self::Module),
			"shipyard/2" => Some(Self::Ship),
			_ => None,
		}
	}

	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Module => "module",
			Self::Ship => "ship",
			Self::MaterialSale => "material_sale",
			Self::MaterialPurchase => "material_purchase",
		}
	}

	/// The list of this kind in a message. A missing or null list is unknown. An
	/// empty list says that nothing is offered.
	fn list(self, message: &Value) -> Result<Option<List>> {
		let (symbols, items) = match self {
			Self::Module | Self::Ship => {
				let field = if self == Self::Module {
					"modules"
				} else {
					"ships"
				};
				let Some(symbols) = names(message, field)? else {
					return Ok(None);
				};
				(symbols, None)
			}
			Self::MaterialSale | Self::MaterialPurchase => {
				let sale = self == Self::MaterialSale;
				let Some(offers) = materials::offers(&message["Items"], sale)? else {
					return Ok(None);
				};
				(offers.keys().cloned().collect(), Some(json!(offers)))
			}
		};
		Ok(Some(List {
			kind: self,
			symbols,
			items,
		}))
	}
}

/// The lists in a message, or `None` if such messages have none.
pub(crate) fn lists(identity: Identity, message: &Value) -> Result<Option<Vec<List>>> {
	let kinds = match identity {
		Identity::Stock(kind) => vec![kind],
		Identity::Materials => vec![Kind::MaterialSale, Kind::MaterialPurchase],
		Identity::Route | Identity::Docking => return Ok(None),
	};
	let lists = kinds.into_iter().map(|kind| kind.list(message));
	Ok(Some(
		lists.filter_map(Result::transpose).collect::<Result<_>>()?,
	))
}

/// Whether messages of a schema such as `outfitting/2` fill the table.
#[must_use]
pub fn stores_schema(schema: &str) -> bool {
	matches!(
		Identity::of_schema(schema),
		Some(Identity::Stock(_) | Identity::Materials)
	)
}

/// Whether messages of an archive family fill the table.
#[must_use]
pub fn stores_archive_family(family: &str) -> bool {
	crate::PROJECTED_EDDN
		.iter()
		.any(|(schema, _, value)| *value == family && stores_schema(schema))
}

/// The symbols in a field that lists modules or ships.
fn names(message: &Value, field: &str) -> Result<Option<Vec<String>>> {
	let Some(list) = message.get(field).filter(|list| !list.is_null()) else {
		return Ok(None);
	};
	let list = list
		.as_array()
		.with_context(|| format!("{field} must be an array"))?;
	plausible::check_list_length(list.len())?;
	let mut symbols = list
		.iter()
		.map(|entry| {
			// `outfitting/3` adds the price and ID of each module.
			let name = entry.as_str().or_else(|| entry["Name"].as_str());
			let symbol = symbol(name.with_context(|| format!("missing name in {field}"))?);
			ensure!(!symbol.is_empty(), "empty symbol in {field}");
			plausible::check_symbol(&symbol)?;
			Ok(symbol)
		})
		.collect::<Result<Vec<_>>>()?;
	symbols.sort_unstable();
	symbols.dedup();
	Ok(Some(symbols))
}

/// `$Name_name;` and `Name` are the same symbol. Unlike commodity symbols these
/// keep their underscores, as the game's data files and other tools write them.
fn symbol(name: &str) -> String {
	let mut symbol: String = name
		.chars()
		.filter(|c| c.is_ascii_alphanumeric() || "_$;".contains(*c))
		.collect();
	symbol.make_ascii_lowercase();
	let symbol = symbol.trim_start_matches('$');
	symbol
		.strip_suffix("_name;")
		.unwrap_or(symbol)
		.replace(['$', ';'], "")
}

/// Merge the station's name and position, if the message has them, and its lists
/// when the message is Live, in one transaction. Without the table nothing is
/// merged, and the message has the outcome of an unsupported schema, so that it
/// stays held. A list of materials for an unknown carrier is deferred.
pub(crate) async fn ingest(
	db: &mut PgConnection,
	identity: Identity,
	world: &str,
	lists: Vec<List>,
	patches: Vec<Patch>,
	source: &str,
	latest: &str,
) -> Result<IngestReport> {
	if !installed(db).await? {
		static WARNED: Once = Once::new();
		WARNED.call_once(|| eprintln!("warning: {MISSING}. Its messages stay held"));
		return Ok(IngestReport {
			classification: UNSUPPORTED,
			..crate::ignored()
		});
	}
	let station = patches.first().context("station identity missing")?;
	let (market, time) = (station.key.clone(), station.time.clone());
	let mut tx = db.begin().await?;
	let mut report =
		eddn_identity::ingest(&mut tx, identity, world, patches, source, latest).await?;
	if report.classification == eddn_identity::DEFERRED {
		return Ok(report);
	}
	if crate::beyond_tolerance(&time, latest) {
		// Materials change no station field, so nothing has counted them yet.
		report.skipped_future_patches = report.skipped_future_patches.max(1);
		if report.ignored {
			report.reason = Some(crate::ignored_reason(
				report.dropped_older_fields,
				report.skipped_future_patches,
			));
		}
	} else if world == "live" {
		for list in &lists {
			let (written, older) = write(&mut tx, &market, &time, list).await?;
			if written {
				report.classification = "applied";
				report.reason = None;
				report.applied += 1;
				report.duplicate = false;
				report.ignored = false;
			} else if older {
				report.dropped_older_fields += 1;
				if report.ignored {
					report.reason = Some(crate::ignored_reason(report.dropped_older_fields, 0));
				}
			}
		}
	}
	tx.commit().await?;
	Ok(report)
}

/// Returns whether the row was written, and whether the stored one is newer.
async fn write(
	db: &mut PgConnection,
	market: &str,
	time: &str,
	list: &List,
) -> Result<(bool, bool)> {
	Ok(sqlx::query_as(include_str!("station_stock.sql"))
		.bind(market)
		.bind(list.kind.as_str())
		.bind(time)
		.bind(EDDN)
		.bind(&list.symbols)
		.bind(&list.items)
		.fetch_one(db)
		.await?)
}

/// Whether the table exists, which migration 0063 creates.
///
/// # Errors
/// Returns an error if the database read fails.
pub async fn installed(db: &mut PgConnection) -> Result<bool> {
	Ok(
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.station_stock') IS NOT NULL")
			.fetch_one(db)
			.await?,
	)
}

/// What a station sells, and the materials a fleet carrier buys. Each list has
/// the time it was last seen, and lists of materials have `items` with the price
/// and quantity of each symbol. A kind without a report is absent, and an empty
/// list means that nothing was offered. The result is `None` for an unknown
/// station.
///
/// # Errors
/// Returns an error if the database read fails.
pub async fn read_station_stock(db: &mut PgConnection, market_id: u64) -> Result<Option<Value>> {
	let rows: Vec<(Value, Option<String>, Option<Value>)> = sqlx::query_as(
		"SELECT jsonb_build_object('market_id',e.key,'station_name',e.data->'name',
				'station_type',e.data->'type','system_name',e.data->'position'->'system',
				'system_address',e.data->'position'->'systemAddress'),
			k.kind,jsonb_build_object('symbols',k.symbols,
				'observed_at',to_char(k.observed_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'))
				|| CASE WHEN k.items IS NULL THEN '{}' ELSE jsonb_build_object('items',k.items) END
		 FROM edda_galaxy.entity e LEFT JOIN edda_galaxy.station_stock k ON k.market_id=e.key
		 WHERE e.world='live' AND e.kind='station' AND e.key=$1",
	)
	.bind(market_id.to_string())
	.fetch_all(db)
	.await?;
	let Some((mut station, ..)) = rows.first().cloned() else {
		return Ok(None);
	};
	let stock: Map<_, _> = rows
		.into_iter()
		.filter_map(|(_, kind, list)| Some((kind?, list?)))
		.collect();
	station["stock"] = stock.into();
	Ok(Some(station))
}

/// The nearest stations whose newest list has `name`, with the time it was last
/// seen. Materials also have `price` and `quantity`: the stock of a sale, or the
/// demand of a purchase. Carriers are included at their last reported position,
/// which can be older or newer than the list. Reports cover only a part of all
/// stations.
///
/// # Errors
/// Returns an error if an argument is out of bounds or the database read fails.
pub async fn find_stock(
	db: &mut PgConnection,
	kind: Kind,
	name: &str,
	center: [f64; 3],
	radius_ly: f64,
	limit: u32,
) -> Result<Vec<Value>> {
	ensure!(
		center
			.iter()
			.all(|axis| axis.abs() <= plausible::MAX_COORDINATE_LY),
		"invalid center"
	);
	ensure!(
		(0.0..=MAX_RADIUS_LY).contains(&radius_ly),
		"radius must be 0..{MAX_RADIUS_LY}"
	);
	ensure!((1..=100).contains(&limit), "limit must be 1..100");
	let symbol = symbol(name);
	ensure!(!symbol.is_empty(), "empty symbol");
	let listed: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM (
			SELECT FROM edda_galaxy.station_stock WHERE kind=$1 AND symbols @> ARRAY[$2] LIMIT $3
		 ) listed",
	)
	.bind(kind.as_str())
	.bind(&symbol)
	.bind(SPARSE + 1)
	.fetch_one(&mut *db)
	.await?;
	let sparse = listed <= SPARSE;
	// A sphere that fills the limit has no nearer station outside it.
	let mut radius = if sparse {
		radius_ly
	} else {
		radius_ly.min(16.0)
	};
	loop {
		let rows: Vec<Value> = sqlx::query_scalar(include_str!("stock_search.sql"))
			.bind(kind.as_str())
			.bind(&symbol)
			.bind(center[0])
			.bind(center[1])
			.bind(center[2])
			.bind(radius)
			.bind(i64::from(limit))
			.bind(sparse)
			.fetch_all(&mut *db)
			.await?;
		if rows.len() >= limit as usize || radius >= radius_ly {
			return Ok(rows);
		}
		radius = (radius * 2.0).min(radius_ly);
	}
}

#[cfg(test)]
mod materials_tests;
#[cfg(test)]
mod tests;
