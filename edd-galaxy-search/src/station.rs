//! Stations near a point.
use crate::{
	Found, Near,
	broker::{BrokerType, NO_BROKER_TYPES, judge},
	near::{Best, Otherwise, Shell, walk_or},
	refuse,
	terms::{codes, faction, goods, name_of, names_of},
};
use anyhow::{Result, ensure};
use edd_galaxy_model::vocabulary::{
	ALLEGIANCE, DOCKING_ACCESS, ECONOMY, GOVERNMENT, SHIP, STATION_SERVICE, STATION_STATE,
	STATION_TYPE,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use std::time::Duration;

/// Codes of [`STATION_TYPE`] that are on a planet or moon.
const SURFACE: &str = "10, 11, 12, 13, 14, 16";
/// Codes of [`STATION_TYPE`] for carriers, which move.
pub(crate) const CARRIERS: &str = "8, 9";
/// The size of the largest pad of a station `t`, from 1 to 3. If nobody reported
/// the pads, it is the one that every station of the type has.
pub(crate) const LARGEST_PAD: &str = "CASE WHEN t.large_pads IS NULL
		THEN CASE WHEN t.kind IN (1, 2, 3, 4, 5, 8, 9, 10) THEN 3 WHEN t.kind = 6 THEN 2 END
	WHEN t.large_pads > 0 THEN 3 WHEN t.medium_pads > 0 THEN 2 WHEN t.small_pads > 0 THEN 1 END";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Pad {
	Small,
	Medium,
	Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Trader {
	Raw,
	Manufactured,
	Encoded,
}

impl Trader {
	/// The economies in which such a trader is. No source says what it trades.
	pub(crate) fn economies(self) -> &'static [&'static str] {
		match self {
			Self::Raw => &["extraction", "refinery"],
			Self::Manufactured => &["industrial"],
			Self::Encoded => &["high_tech", "military"],
		}
	}
}

/// A module for sale. What is left out may be anything.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ModuleFilter {
	/// Part of the name, for example frame shift drive, or a whole symbol.
	pub name: String,
	/// The size, 0 to 8.
	pub class: Option<i16>,
	/// The rating, A to I.
	pub rating: Option<String>,
}

/// What a station must be like. A filter that is left out accepts everything, and
/// an unknown value satisfies no filter.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct StationSearch {
	/// Part of the name, ignoring case.
	pub name: Option<String>,
	/// Any of these types, for example coriolis, outpost, settlement or
	/// `fleet_carrier`.
	pub types: Vec<String>,
	/// Whether fleet and squadron carriers count. They can be elsewhere by now.
	pub include_carriers: bool,
	/// Whether it must be on a planet or moon, or must not be.
	pub surface: Option<bool>,
	/// Every one of these services, for example shipyard, `black_market`,
	/// `interstellar_factors`, `technology_broker` or `vista_genomics`.
	pub services: Vec<String>,
	/// A material trader of this kind, judged by the economy of the station.
	pub material_trader: Option<Trader>,
	/// A technology broker verified to be of this kind, `guardian` or `human`.
	/// Only the broker's catalog or a journal unlock event shows the kind, and no
	/// stored source reports either yet, so such a search is refused. Search
	/// `services` for `technology_broker` to find brokers of either kind.
	pub technology_broker_type: Option<BrokerType>,
	/// Every one of these modules for sale.
	pub modules: Vec<ModuleFilter>,
	/// Every one of these ships for sale, for example anaconda.
	pub ships: Vec<String>,
	/// The smallest pad that will do. Without a report of the pads, the pads that
	/// every station of the type has count.
	pub min_pad: Option<Pad>,
	/// Any of these allegiances.
	pub allegiances: Vec<String>,
	/// Any of these governments.
	pub governments: Vec<String>,
	/// Any of these economies, main or not.
	pub economies: Vec<String>,
	/// The name of the minor faction that owns it.
	pub faction: Option<String>,
	/// Farthest from the arrival star in light-seconds.
	pub max_arrival_ls: Option<f32>,
	/// Last reported within so many hours. If services, modules or ships are asked
	/// for, the lists of those must be as new.
	pub max_age_hours: Option<i32>,
}

/// Finds the nearest stations.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if
/// the database fails.
pub async fn find_stations(
	db: &mut PgConnection,
	search: &StationSearch,
	near: &Near,
	time: Duration,
) -> Result<Found> {
	let filter = Filter::new(db, search).await?;
	let limit = i64::try_from(near.limit)?;
	let few = filter.few().map(Otherwise::Few);
	let mut found = walk_or(db, near, Best::Nearest, time, few, |shell| {
		filter.statement(limit, shell)
	})
	.await?;
	for row in &mut found.rows {
		add_broker(row);
	}
	Ok(found)
}

/// Says what is known of the kind of the technology broker of a station that
/// reports one. No stored source reports the kind, so it is unknown.
fn add_broker(row: &mut serde_json::Value) {
	let has_broker = row["services"]
		.as_array()
		.is_some_and(|services| services.iter().any(|name| name == "technology_broker"));
	if has_broker && let Some(row) = row.as_object_mut() {
		let verdict = judge(&[], chrono::Utc::now(), None);
		row.insert(
			"technology_broker".into(),
			serde_json::to_value(verdict).unwrap_or_default(),
		);
	}
}

/// Refuses what no stored source can answer, before anything is read.
fn check(search: &StationSearch) -> Result<()> {
	ensure!(
		search.technology_broker_type.is_none(),
		refuse(NO_BROKER_TYPES)
	);
	Ok(())
}

/// Filters with the names in them looked up.
pub(crate) struct Filter {
	search: StationSearch,
	types: Vec<i16>,
	services: Vec<i16>,
	trader: Vec<i16>,
	/// For each module asked for, all that fit.
	modules: Vec<Vec<i16>>,
	ships: Vec<i16>,
	allegiances: Vec<i16>,
	governments: Vec<i16>,
	economies: Vec<i16>,
	faction: Option<i32>,
}

impl Filter {
	pub async fn new(db: &mut PgConnection, search: &StationSearch) -> Result<Self> {
		check(search)?;
		let mut services = codes(db, &STATION_SERVICE, &search.services).await?;
		let trader = match search.material_trader {
			Some(trader) => {
				services.extend(STATION_SERVICE.code("material_trader"));
				trader
					.economies()
					.iter()
					.filter_map(|name| ECONOMY.code(name))
					.collect()
			}
			None => Vec::new(),
		};
		let mut modules = Vec::with_capacity(search.modules.len());
		for module in &search.modules {
			let found: Vec<i16> = sqlx::query_scalar(
				"SELECT id FROM galaxy.module WHERE (lower(symbol) = lower($1) OR strpos(lower(name), lower($1)) > 0)
					AND ($2 IS NULL OR class = $2) AND ($3 IS NULL OR rating = upper($3))",
			)
			.bind(module.name.trim())
			.bind(module.class)
			.bind(&module.rating)
			.fetch_all(&mut *db)
			.await?;
			ensure!(
				!found.is_empty(),
				refuse(format!(
					"no module is like {:?}{}{}",
					module.name,
					module
						.class
						.map_or_else(String::new, |class| format!(" of class {class}")),
					module
						.rating
						.as_ref()
						.map_or_else(String::new, |rating| format!(" with rating {rating}")),
				))
			);
			modules.push(found);
		}
		Ok(Self {
			types: codes(db, &STATION_TYPE, &search.types).await?,
			services,
			trader,
			modules,
			ships: goods(db, &SHIP, &search.ships).await?,
			allegiances: codes(db, &ALLEGIANCE, &search.allegiances).await?,
			governments: codes(db, &GOVERNMENT, &search.governments).await?,
			economies: codes(db, &ECONOMY, &search.economies).await?,
			faction: match &search.faction {
				Some(name) => Some(faction(db, name).await?),
				None => None,
			},
			search: search.clone(),
		})
	}

	/// A statement for the IDs of the stations with the modules and ships, if any
	/// are asked for.
	fn few(&self) -> Option<QueryBuilder<Postgres>> {
		(!self.modules.is_empty() || !self.ships.is_empty()).then(|| {
			let mut query = QueryBuilder::new("SELECT t.id FROM galaxy.station AS t WHERE true");
			self.push_goods(&mut query);
			query
		})
	}

	/// Adds the conditions for the modules and ships of a station `t`.
	fn push_goods(&self, query: &mut QueryBuilder<Postgres>) {
		if !self.ships.is_empty() {
			query.push(" AND t.ships @> ").push_bind(self.ships.clone());
		}
		for fitting in &self.modules {
			query.push(" AND t.modules && ").push_bind(fitting.clone());
		}
	}

	fn statement(&self, limit: i64, shell: &Shell) -> QueryBuilder<Postgres> {
		let mut query = QueryBuilder::new("SELECT f.distance, ");
		query.push(answer("f"));
		query.push(" AS row FROM (SELECT t.*, ");
		shell.distance(&mut query, "t");
		query.push(" AS distance FROM galaxy.station AS t WHERE ");
		shell.bound(&mut query, "t");
		self.push(&mut query);
		query.push(" ORDER BY distance, t.system_address, t.id LIMIT ");
		query.push_bind(limit);
		query.push(") AS f ORDER BY f.distance, f.system_address, f.id");
		query
	}

	/// Adds the conditions for a row `t` of `galaxy.station`.
	pub fn push(&self, query: &mut QueryBuilder<Postgres>) {
		let search = &self.search;
		// A carrier that was asked for by type or name counts too. Only carriers
		// report who may dock, which tells them apart when the type is unknown.
		if !search.include_carriers && self.types.is_empty() && search.name.is_none() {
			query.push(format!(
				" AND t.docking_access IS NULL AND (t.kind IS NULL OR t.kind NOT IN ({CARRIERS}))"
			));
		}
		if let Some(name) = &search.name {
			query.push(" AND strpos(lower(concat_ws(' ', t.name, t.given_name)), lower(");
			query.push_bind(name.trim().to_owned()).push(")) > 0");
		}
		if let Some(surface) = search.surface {
			query.push(format!(" AND (t.kind IN ({SURFACE})) = "));
			query.push_bind(surface);
		}
		for (condition, codes) in [
			("t.kind = ANY(", &self.types),
			("t.services @> (", &self.services),
			("t.economy = ANY(", &self.trader),
			("t.allegiance = ANY(", &self.allegiances),
			("t.government = ANY(", &self.governments),
			("(t.economies || t.economy) && (", &self.economies),
		] {
			if !codes.is_empty() {
				query.push(" AND ").push(condition);
				query.push_bind(codes.clone()).push(")");
			}
		}
		self.push_goods(query);
		if let Some(pad) = search.min_pad {
			query.push(format!(" AND {LARGEST_PAD} >= {}", pad as i16 + 1));
		}
		if let Some(faction) = self.faction {
			query.push(" AND t.faction_id = ").push_bind(faction);
		}
		if let Some(most) = search.max_arrival_ls {
			query.push(" AND t.arrival_ls <= ").push_bind(most);
		}
		for (column, counts) in [
			("docked_at", !self.services.is_empty()),
			("modules_at", !self.modules.is_empty()),
			("ships_at", !self.ships.is_empty()),
			("updated_at", true),
		] {
			if counts {
				push_age(query, column, search.max_age_hours);
			}
		}
	}
}

/// Adds the condition that a time of a station `t` is within so many hours.
pub(crate) fn push_age(query: &mut QueryBuilder<Postgres>, column: &str, hours: Option<i32>) {
	if let Some(hours) = hours {
		query.push(format!(
			" AND t.{column} >= now() - make_interval(hours => "
		));
		// Nothing is older, and the server refuses times before its calendar.
		query.push_bind(hours.clamp(0, 1_000_000)).push(")");
	}
}

/// SQL for a station without its market. `t` is the row of `galaxy.station`, with
/// its distance.
pub(crate) fn answer(t: &str) -> String {
	format!(
		"jsonb_build_object(
			'id', {t}.id::text,
			'name', coalesce({t}.given_name || ' ' || {t}.name, {t}.name),
			'type', {kind},
			'system', (SELECT jsonb_build_object('address', s.address::text,
					'name', galaxy.system_name(s.address, s.region, s.name),
					'position_ly', jsonb_build_array({t}.x, {t}.y, {t}.z))
				FROM galaxy.system AS s WHERE s.address = {t}.system_address),
			'distance_ly', round({t}.distance::numeric, 2),
			'arrival_ls', {t}.arrival_ls,
			'body_id', {t}.body_id,
			'faction', (SELECT name FROM galaxy.faction WHERE id = {t}.faction_id),
			'allegiance', {allegiance},
			'government', {government},
			'economy', {economy},
			'economies', {economies},
			'state', {state},
			'docking_access', {access},
			'pads', jsonb_build_object('small', {t}.small_pads, 'medium', {t}.medium_pads, 'large', {t}.large_pads),
			'largest_pad', ('{{small,medium,large}}'::text[])[{largest_pad}],
			'services', {services},
			'updated_at', {t}.updated_at,
			'docked_at', {t}.docked_at,
			'market_at', {t}.market_at,
			'modules_at', {t}.modules_at,
			'ships_at', {t}.ships_at)",
		kind = name_of(&STATION_TYPE, &format!("{t}.kind")),
		largest_pad = LARGEST_PAD.replace("t.", &format!("{t}.")),
		allegiance = name_of(&ALLEGIANCE, &format!("{t}.allegiance")),
		government = name_of(&GOVERNMENT, &format!("{t}.government")),
		economy = name_of(&ECONOMY, &format!("{t}.economy")),
		economies = names_of(&ECONOMY, &format!("{t}.economies")),
		state = name_of(&STATION_STATE, &format!("{t}.state")),
		access = name_of(&DOCKING_ACCESS, &format!("{t}.docking_access")),
		services = names_of(&STATION_SERVICE, &format!("{t}.services")),
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Around, Refused};
	use serde_json::json;

	fn parse(filter: &serde_json::Value) -> serde_json::Result<Around<StationSearch>> {
		serde_json::from_value(json!({"near_system": "Sol", "filter": filter}))
	}

	#[test]
	fn requests_name_a_kind_of_broker_or_none() {
		for (text, kind) in [
			("guardian", BrokerType::Guardian),
			("human", BrokerType::Human),
		] {
			let request = parse(&json!({"technology_broker_type": text})).unwrap();
			assert_eq!(request.filter.technology_broker_type, Some(kind));
		}
		assert!(parse(&json!({"technology_broker_type": "Guardian"})).is_err());
		assert!(parse(&json!({"technology_broker_type": "thargoid"})).is_err());
		let generic = parse(&json!({"services": ["technology_broker"]})).unwrap();
		assert_eq!(generic.filter.technology_broker_type, None);
		check(&generic.filter).unwrap();
	}

	#[test]
	fn a_search_for_one_kind_is_refused_without_a_source() {
		for kind in [BrokerType::Guardian, BrokerType::Human] {
			let search = StationSearch {
				technology_broker_type: Some(kind),
				services: vec!["technology_broker".into()],
				..StationSearch::default()
			};
			let refused = check(&search).unwrap_err().downcast::<Refused>().unwrap();
			assert!(refused.0.contains("search services"), "{refused}");
		}
	}

	#[test]
	fn rows_with_a_broker_say_its_kind_is_unknown() {
		let mut broker = json!({"services": ["dock", "technology_broker"]});
		add_broker(&mut broker);
		assert_eq!(
			broker["technology_broker"],
			json!({"type": null, "status": "unknown", "observed_at": null, "evidence": []})
		);
		for services in [json!(["dock"]), json!(null)] {
			let mut row = json!({"services": services});
			add_broker(&mut row);
			assert!(row.get("technology_broker").is_none(), "{row}");
		}
	}

	#[cfg(feature = "schemars")]
	#[test]
	fn the_schema_offers_both_kinds() {
		let schema = serde_json::to_value(schemars::schema_for!(Around<StationSearch>)).unwrap();
		let text = schema.to_string();
		assert!(text.contains("technology_broker_type"), "{text}");
		let kinds = schema["$defs"]["BrokerType"]["enum"].clone();
		assert_eq!(kinds, json!(["guardian", "human"]), "{schema}");
	}
}
