//! Stations near a point.
use crate::{
	Near, Refused, SearchError,
	broker::{BrokerReports, BrokerSummary, BrokerType, MAX_BROKER_STATIONS, NO_BROKER_TYPES},
	measure,
	near::{Best, FEW, Otherwise, Shell, walk_or_with_execution},
	refuse_unless,
	terms::{codes, faction, goods, name_of, names_of},
};
use anyhow::Result;
use edd_galaxy_model::vocabulary::{
	ALLEGIANCE, DOCKING_ACCESS, ECONOMY, GOVERNMENT, SHIP, STATION_SERVICE, STATION_STATE,
	STATION_TYPE,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use std::{sync::Arc, time::Duration};
mod found;
mod row;
pub use found::{StationFound, StationRow};
pub(crate) use row::Shape;
pub use row::{Measurement, ObservationTime, StationFacts, StationId, StationPads, StationSystem};

/// Whether a station `t` is on the ground of a planet or moon, or null if nobody knows.
///
/// Colonization ships and stronghold carriers have the type of an outpost on the ground,
/// and are in space. A place without a type is on the ground if its body is known,
/// because only reports from the ground name one. `whereIs` in the dashboard decides the
/// same way.
const ON_GROUND: &str = "CASE
	WHEN t.kind = 11 AND concat_ws(' ', t.name, t.given_name) ~* 'colonisation ?ship|stronghold carrier' THEN false
	WHEN t.latitude_deg IS NOT NULL OR t.kind IN (10, 11, 12, 13, 14, 16) THEN true
	WHEN t.kind IN (1, 2, 3, 4, 5, 6, 7, 8, 9, 15) THEN false
	WHEN t.kind IS NULL AND t.body_id IS NOT NULL THEN true END";
/// Codes of [`STATION_TYPE`] for carriers, which move.
pub(crate) const CARRIERS: &str = "8, 9";
/// The size of the largest pad of a station `t`, from 1 to 3. If nobody reported
/// the pads, it is the one that every station of the type has.
pub(crate) const LARGEST_PAD: &str = "CASE WHEN t.large_pads IS NULL
		THEN CASE WHEN t.kind IN (1, 2, 3, 4, 5, 8, 9, 10) THEN 3 WHEN t.kind = 6 THEN 2 END
	WHEN t.large_pads > 0 THEN 3 WHEN t.medium_pads > 0 THEN 2 WHEN t.small_pads > 0 THEN 1 END";

// The numbers are those of `LARGEST_PAD`. A doc comment would get into the schema.
/// The size of a landing pad. A larger pad also takes smaller ships.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Pad {
	/// For small ships.
	Small = 1,
	/// For medium and small ships.
	Medium = 2,
	/// For ships of any size.
	Large = 3,
}

/// What a material trader exchanges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Trader {
	/// Raw materials.
	Raw,
	/// Manufactured materials.
	Manufactured,
	/// Encoded data.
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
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
	/// Whether it must be on the ground of a planet or moon, or in space. One of
	/// which nobody knows counts for neither.
	pub surface: Option<bool>,
	/// Every one of these services, for example repair, shipyard, `black_market`,
	/// `interstellar_factors`, `technology_broker` or `vista_genomics`.
	pub services: Vec<String>,
	/// A material trader of this kind, judged by the economy of the station.
	pub material_trader: Option<Trader>,
	/// A technology broker verified to be of this kind, `guardian` or `human`, by
	/// the commander's own `TechnologyBroker` journal events. Other brokers,
	/// unknown, stale or conflicting ones, are left out. Search `services` for
	/// `technology_broker` to find brokers of either kind.
	pub technology_broker_type: Option<BrokerType>,
	/// The newest report of a broker's kind must be within so many hours, or the
	/// broker is stale. Without it reports do not age: a station's broker does
	/// not change kind by itself. `max_age_hours` does not apply to reports.
	pub max_broker_evidence_age_hours: Option<i32>,
	/// Reports of brokers that the server adds. A request cannot give them. Without them, a
	/// search with a `technology_broker_type` is refused.
	#[serde(skip)]
	#[cfg_attr(feature = "schemars", schemars(skip))]
	pub broker_reports: Option<Arc<BrokerReports>>,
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

impl StationSearch {
	/// Refuses a negative `max_broker_evidence_age_hours`.
	///
	/// # Errors
	/// Returns [`crate::Refused`] if it is negative.
	pub fn check_evidence_age(&self) -> Result<(), Refused> {
		refuse_unless!(
			self.max_broker_evidence_age_hours
				.is_none_or(|hours| hours >= 0),
			"max_broker_evidence_age_hours must not be negative"
		);
		Ok(())
	}
}

/// Finds the nearest stations.
///
/// Settlements and construction sites count as stations too. Fleet and squadron carriers
/// count only if the filter asks for them, by [`StationSearch::include_carriers`], by a
/// type or by a name.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the database fails or a returned row does not have the
/// expected fields.
pub async fn find_stations(
	db: &mut PgConnection,
	search: &StationSearch,
	near: &Near,
	time: Duration,
) -> Result<StationFound, SearchError> {
	find_stations_with_execution(db, search, near, time, &mut crate::Execution::ordinary()).await
}

/// Like [`find_stations`], and it can go on where an earlier search ended.
///
/// [`Checkpoint`](crate::Checkpoint) explains how. The filter and the area must be those
/// of the search that the checkpoint is from.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the checkpoint is from another area, if the database
/// fails, or if a returned row does not have the expected fields. It does not notice
/// another filter.
pub async fn find_stations_with_execution(
	db: &mut PgConnection,
	search: &StationSearch,
	near: &Near,
	time: Duration,
	execution: &mut crate::Execution,
) -> Result<StationFound, SearchError> {
	let filter = Filter::new(db, search).await?;
	let limit = near.sql_limit()?;
	let few = filter.few().map(Otherwise::Few);
	let found = walk_or_with_execution(db, near, Best::Nearest, time, execution, few, |shell| {
		filter.statement(limit, shell)
	})
	.await?;
	let mut found = StationFound::try_from(found)?;
	let reports = search
		.broker_reports
		.as_deref()
		.cloned()
		.unwrap_or_default();
	let max_age = evidence_age(search);
	for row in &mut found.rows {
		let id = row.station.id.get();
		let has_service = row.station.has_service("technology_broker");
		row.technology_broker = reports.describe(id, has_service, filter.now, max_age);
	}
	Ok(found)
}

// Verified stations are then read by ID, whatever the radius.
#[expect(clippy::cast_possible_wrap, reason = "both are small constants")]
const _: () = assert!(MAX_BROKER_STATIONS as i64 <= FEW);

/// How old the newest report of a broker may be.
fn evidence_age(search: &StationSearch) -> Option<Duration> {
	search
		.max_broker_evidence_age_hours
		.map(|hours| Duration::from_secs(u64::try_from(hours.max(0)).unwrap_or(0) * 3600))
}

/// The stations with a verified broker of the kind asked for, if one is.
fn verified_brokers(
	search: &StationSearch,
	now: chrono::DateTime<chrono::Utc>,
) -> Option<Vec<i64>> {
	let kind = search.technology_broker_type?;
	let reports = search.broker_reports.as_ref()?;
	Some(reports.verified(kind, now, evidence_age(search)))
}

/// Refuses what cannot be answered, before anything is read.
fn check(search: &StationSearch) -> Result<(), Refused> {
	search.check_evidence_age()?;
	refuse_unless!(
		search.technology_broker_type.is_none() || search.broker_reports.is_some(),
		"{NO_BROKER_TYPES}"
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
	/// The stations with a verified broker of the kind asked for, if one is.
	brokers: Option<Vec<i64>>,
	/// When the reports were judged. Rows are described as of the same time.
	now: chrono::DateTime<chrono::Utc>,
}

impl Filter {
	pub(crate) async fn new(db: &mut PgConnection, search: &StationSearch) -> Result<Self> {
		check(search)?;
		let now = chrono::Utc::now();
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
			let measured = measure::statement();
			let found: Vec<i16> = sqlx::query_scalar(
				"SELECT id FROM galaxy.module WHERE (lower(symbol) = lower($1) OR strpos(lower(name), lower($1)) > 0)
					AND ($2 IS NULL OR class = $2) AND ($3 IS NULL OR rating = upper($3))",
			)
			.bind(module.name.trim())
			.bind(module.class)
			.bind(&module.rating)
			.fetch_all(&mut *db)
			.await?;
			drop(measured);
			refuse_unless!(
				!found.is_empty(),
				"no module is like {:?}{}{}",
				module.name,
				module
					.class
					.map_or_else(String::new, |class| format!(" of class {class}")),
				module
					.rating
					.as_ref()
					.map_or_else(String::new, |rating| format!(" with rating {rating}")),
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
			brokers: verified_brokers(search, now),
			now,
			search: search.clone(),
		})
	}

	/// In another search for a kind of broker, says briefly what the reports say
	/// of a station. `None` if no kind was asked for. A station search has the
	/// evidence and unlocks too.
	pub(crate) fn broker(&self, id: Option<i64>) -> Option<BrokerSummary> {
		self.brokers.as_ref()?;
		let reports = self.search.broker_reports.as_ref()?;
		Some(reports.summarize(id, self.now, evidence_age(&self.search)))
	}

	/// Adds [`Self::broker`] to rows without a type.
	pub(crate) fn describe_brokers(&self, rows: &mut [serde_json::Value]) {
		for row in rows {
			let id = row["id"].as_str().and_then(|id| id.parse().ok());
			if let Some(broker) = self.broker(id)
				&& let Ok(broker) = serde_json::to_value(broker)
				&& let Some(row) = row.as_object_mut()
			{
				row.insert("technology_broker".into(), broker);
			}
		}
	}

	/// A statement for the IDs of the stations with the modules and ships, or
	/// with a verified broker, if any are asked for. If the walk runs out of
	/// time, those few are read in the whole radius at once.
	fn few(&self) -> Option<QueryBuilder<Postgres>> {
		(!self.modules.is_empty() || !self.ships.is_empty() || self.brokers.is_some()).then(|| {
			let mut query = QueryBuilder::new("SELECT t.id FROM galaxy.station AS t WHERE true");
			self.push_goods(&mut query);
			query
		})
	}

	/// Adds the conditions for the modules, ships and verified broker of a
	/// station `t`.
	fn push_goods(&self, query: &mut QueryBuilder<Postgres>) {
		if let Some(brokers) = &self.brokers {
			query
				.push(" AND t.id = ANY(")
				.push_bind(brokers.clone())
				.push(")");
		}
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
	pub(crate) fn push(&self, query: &mut QueryBuilder<Postgres>) {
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
			query.push(format!(" AND ({ON_GROUND}) = "));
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
			query.push(format!(" AND {LARGEST_PAD} >= {}", pad as i16));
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
			'latitude_deg', {t}.latitude_deg,
			'longitude_deg', {t}.longitude_deg,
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
	use crate::{Around, BrokerStatus, broker::fixtures};
	use serde_json::json;

	fn parse(filter: &serde_json::Value) -> serde_json::Result<Around<StationSearch>> {
		serde_json::from_value(json!({"near_system": "Sol", "filter": filter}))
	}

	fn now() -> chrono::DateTime<chrono::Utc> {
		fixtures::NOW.parse().unwrap()
	}

	/// The filter that `Filter::new` makes, without the names it looks up.
	fn filter(search: &StationSearch) -> Filter {
		Filter {
			search: search.clone(),
			types: Vec::new(),
			services: Vec::new(),
			trader: Vec::new(),
			modules: Vec::new(),
			ships: Vec::new(),
			allegiances: Vec::new(),
			governments: Vec::new(),
			economies: Vec::new(),
			faction: None,
			brokers: verified_brokers(search, now()),
			now: now(),
		}
	}

	fn strict(kind: BrokerType) -> StationSearch {
		StationSearch {
			technology_broker_type: Some(kind),
			broker_reports: Some(Arc::new(fixtures::reports())),
			..StationSearch::default()
		}
	}

	#[test]
	fn requests_name_a_kind_of_broker_or_none() {
		for (text, kind) in [
			("guardian", BrokerType::Guardian),
			("human", BrokerType::Human),
		] {
			let request = parse(&json!({"technology_broker_type": text})).unwrap();
			assert_eq!(request.filter.technology_broker_type, Some(kind));
			assert_eq!(request.filter.broker_reports, None);
		}
		parse(&json!({"technology_broker_type": "Guardian"})).unwrap_err();
		parse(&json!({"technology_broker_type": "thargoid"})).unwrap_err();
		let generic = parse(&json!({"services": ["technology_broker"]})).unwrap();
		assert_eq!(generic.filter.technology_broker_type, None);
		check(&generic.filter).unwrap();
	}

	#[test]
	fn a_request_cannot_bring_its_own_evidence() {
		let evidence = json!({"stations": {"1": {"evidence": [{"type": "guardian",
			"source": "catalog", "observed_at": "2026-05-01T00:00:00Z"}]}}});
		for key in ["broker_reports", "evidence"] {
			let error = parse(&json!({"technology_broker_type": "guardian", key: evidence}));
			assert!(
				error.unwrap_err().to_string().contains("unknown field"),
				"{key}"
			);
		}
		let sent = serde_json::to_value(strict(BrokerType::Guardian)).unwrap();
		assert!(sent.get("broker_reports").is_none(), "{sent}");
	}

	#[test]
	fn negative_evidence_ages_are_refused() {
		let search = |hours| StationSearch {
			max_broker_evidence_age_hours: Some(hours),
			..strict(BrokerType::Guardian)
		};
		let refused = check(&search(-1)).unwrap_err();
		assert!(refused.0.contains("negative"), "{refused}");
		check(&search(0)).unwrap();
		let generic = StationSearch {
			max_broker_evidence_age_hours: Some(-24),
			..StationSearch::default()
		};
		assert!(check(&generic).is_err(), "refused in any search");
	}

	#[test]
	fn nested_rows_say_briefly_what_the_reports_say() {
		let mut rows = vec![
			json!({"id": "1", "station": "One", "services": ["technology_broker"]}),
			json!({"id": "3", "station": "Three"}),
		];
		filter(&strict(BrokerType::Human)).describe_brokers(&mut rows);
		assert_eq!(
			rows[0]["technology_broker"],
			json!({"type": "human", "status": "verified",
				"observed_at": "2026-05-01T00:00:00Z", "age_hours": 744.0, "contradicted": true})
		);
		assert_eq!(rows[1]["technology_broker"]["contradicted"], false);
		let mut generic = vec![json!({"id": "1", "services": ["technology_broker"]})];
		let unasked = StationSearch {
			broker_reports: Some(Arc::new(fixtures::reports())),
			..StationSearch::default()
		};
		filter(&unasked).describe_brokers(&mut generic);
		assert!(
			generic[0].get("technology_broker").is_none(),
			"only strict searches"
		);
	}

	#[test]
	fn a_search_for_one_kind_is_refused_without_reports() {
		for kind in [BrokerType::Guardian, BrokerType::Human] {
			let search = StationSearch {
				technology_broker_type: Some(kind),
				services: vec!["technology_broker".into()],
				..StationSearch::default()
			};
			let refused = check(&search).unwrap_err();
			assert!(refused.0.contains("search services"), "{refused}");
			check(&strict(kind)).unwrap();
		}
	}

	#[test]
	fn only_verified_stations_are_selected_before_the_nearest() {
		assert_eq!(filter(&strict(BrokerType::Guardian)).brokers, Some(vec![4]));
		assert_eq!(filter(&strict(BrokerType::Human)).brokers, Some(vec![1, 3]));
		let fresh_rows = StationSearch {
			max_age_hours: Some(24),
			..strict(BrokerType::Human)
		};
		assert_eq!(
			filter(&fresh_rows).brokers,
			Some(vec![1, 3]),
			"the age of the station rows does not age the reports"
		);
		let aged = StationSearch {
			max_broker_evidence_age_hours: Some(24 * 14),
			..strict(BrokerType::Human)
		};
		assert_eq!(filter(&aged).brokers, Some(vec![3]), "station 1 is older");
		let generic = StationSearch {
			services: vec!["technology_broker".into()],
			broker_reports: Some(Arc::new(fixtures::reports())),
			..StationSearch::default()
		};
		assert_eq!(filter(&generic).brokers, None);
		assert!(
			filter(&generic).few().is_none(),
			"generic searches walk the map"
		);

		let guardian = filter(&strict(BrokerType::Guardian));
		let few = guardian.few().expect("verified stations are few");
		let sql = few.sql();
		assert!(sql.as_str().contains("t.id = ANY($1)"), "{}", sql.as_str());
		let mut query = QueryBuilder::new("SELECT t.id FROM galaxy.station AS t WHERE true");
		guardian.push(&mut query);
		let sql = query.sql();
		assert!(sql.as_str().contains("t.id = ANY("), "{}", sql.as_str());
		// Without IDs of its own, as when walking the map.
		let shell = Shell::whole(&Near {
			center: [0.0; 3],
			radius_ly: 100.0,
			limit: 1,
		});
		let statement = guardian.statement(1, &shell);
		let sql = statement.sql();
		let sql = sql.as_str();
		let (condition, limit) = (
			sql.find("t.id = ANY(").unwrap(),
			sql.find(" LIMIT ").unwrap(),
		);
		assert!(
			condition < limit,
			"the condition comes before the limit: {sql}"
		);
	}

	#[test]
	fn rows_say_what_is_known_of_their_broker() {
		let reports = fixtures::reports();
		let describe = |id, has_service| reports.describe(id, has_service, now(), None);
		let unknown = describe(5, true).unwrap();
		assert_eq!(
			serde_json::to_value(&unknown).unwrap(),
			json!({"type": null, "status": "unknown", "observed_at": null,
				"contradicted": false, "evidence": [], "observed_unlocks": []})
		);
		let superseded = describe(1, true).unwrap();
		let verdict = &superseded.verdict;
		assert!(verdict.is_verified(BrokerType::Human));
		assert!(verdict.contradicted);
		assert_eq!(superseded.age_hours, Some(31.0 * 24.0));
		assert_eq!(verdict.evidence[1].broker_type, BrokerType::Guardian);
		let day = Some(Duration::from_hours(24));
		let stale = reports.describe(1, true, now(), day).unwrap();
		assert_eq!(stale.verdict.status, BrokerStatus::Stale);
		let guardian = describe(4, false).unwrap();
		assert_eq!(
			guardian.verdict.status,
			BrokerStatus::Verified,
			"reports count without the service"
		);
		assert_eq!(
			guardian.observed_unlocks[0].item,
			"Int_GuardianFSDBooster_Size1"
		);
		assert_eq!(describe(6, false), None);
	}

	#[cfg(feature = "schemars")]
	#[test]
	fn the_schema_offers_both_kinds_and_no_evidence() {
		let schema = serde_json::to_value(schemars::schema_for!(Around<StationSearch>)).unwrap();
		let text = schema.to_string();
		assert!(text.contains("technology_broker_type"), "{text}");
		assert!(!text.contains("broker_reports"), "{text}");
		let kinds = &schema["$defs"]["BrokerType"]["oneOf"];
		assert_eq!(kinds[0]["const"], "guardian", "{schema}");
		assert_eq!(kinds[1]["const"], "human", "{schema}");
		assert_eq!(kinds.as_array().map(Vec::len), Some(2), "{schema}");
	}
}
