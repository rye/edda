//! Systems near a point.
use crate::{
	BodySearch, Found, Near, SearchError,
	body::Filter as BodyFilter,
	directory::{match_names, pattern},
	measure::{self, Stop, Strategy},
	near::{Best, Shell, run, walk_with_execution},
	refuse, refuse_unless,
	terms::{codes, faction, name_of, names_of},
};
use anyhow::Result;
use edd_galaxy_model::vocabulary::{
	ALLEGIANCE, BODY_CLASS, CONFLICT_STATUS, CONFLICT_TYPE, ECONOMY, FACTION_STATE, GOVERNMENT,
	POWER, POWER_STATE, SECURITY, SYSTEM_SIGNAL,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};
use std::time::{Duration, Instant};

/// How far from an inhabited system a claim can be made, in light-years.
pub(crate) const RANGE: f32 = 15.0;

/// Bodies that a system must have.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BodyCount {
	/// What the bodies must be like. Its order doesn't matter.
	pub like: BodySearch,
	/// How many of them there must be, 1 if left out.
	#[serde(default = "one")]
	pub min_count: i64,
}

fn one() -> i64 {
	1
}

mod catalog;
mod survey;
pub use catalog::CatalogState;
pub(crate) use catalog::evidence;
pub use survey::Survey;

/// What a system must be like. A filter that is left out accepts everything, and
/// an unknown value satisfies no filter.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SystemSearch {
	/// The start of the name in any letter case. If few systems have such a name,
	/// all of them are found at any distance within the radius.
	pub name_prefix: Option<String>,
	/// Fewest inhabitants.
	pub min_population: Option<i64>,
	/// With 0, only systems that are reported to have no inhabitants.
	pub max_population: Option<i64>,
	/// Any of these allegiances, for example federation or independent.
	pub allegiances: Vec<String>,
	/// Any of these governments, for example anarchy.
	pub governments: Vec<String>,
	/// Any of these as the first or second economy, for example `high_tech`.
	pub economies: Vec<String>,
	/// Any of these levels: anarchy, low, medium or high.
	pub securities: Vec<String>,
	/// Any of these powers, in control or present, for example `aisling_duval`.
	pub powers: Vec<String>,
	/// Any of these: unoccupied, exploited, fortified, stronghold or contested.
	pub power_states: Vec<String>,
	/// Any of these classes of the arrival star, for example K or `neutron_star`.
	pub star_classes: Vec<String>,
	/// Least number of stars, planets and moons that the game counts.
	pub min_bodies: Option<i16>,
	/// Largest number of stars, planets and moons that the game counts.
	pub max_bodies: Option<i16>,
	/// Somebody in the system reported something within so many hours.
	pub max_age_hours: Option<i32>,
	/// Nobody has reported anything for so many hours. A system that is known only
	/// from plotted routes does not count.
	pub min_age_hours: Option<i32>,
	/// The name of a minor faction that must be present.
	pub faction: Option<String>,
	/// Least influence of that faction in percent.
	pub min_influence_percent: Option<f32>,
	/// Any faction must be in one of these states now, for example boom.
	pub faction_states: Vec<String>,
	/// Any of these conflicts must be active: war, `civil_war` or election.
	pub conflicts: Vec<String>,
	/// Every one of these signal sources, for example `resource_site_hazardous`,
	/// `compromised_nav_beacon`, `conflict_zone_high`, `tourist_beacon` or titan.
	pub signals: Vec<String>,
	/// Only systems that could be claimed for colonization: without known inhabitants or
	/// stations, and at most 15 light-years from an inhabited one. A construction site or a
	/// station of an unknown type rules a system out, but a carrier or megaship does not.
	pub colonizable: bool,
	/// Only systems that qualify by how far they were surveyed. Each result then has
	/// `survey` with the evidence, and with counts of the systems and footfall leads among
	/// the results within 30 light-years.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub survey: Option<Survey>,
	/// Any of these states of the public catalog of bodies. Each result then has
	/// `catalog` with its state, the reported total, the cataloged stars and planets,
	/// the gap between them and the ages of the scans. Undated, `no_total` and
	/// `missing_bodies` are where a visit can add the most.
	#[serde(skip_serializing_if = "Vec::is_empty")]
	pub catalog: Vec<CatalogState>,
	/// Only destinations strictly under 15 ly from another inhabited system
	/// controlled by this minor faction. Returns the nearest such departure.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub departure_faction: Option<String>,
	/// Require a station owned by this faction with a reported System
	/// Colonisation contact at the departure, independent of system control.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub claim_faction: Option<String>,
	/// Allegiance of that same claim station, for example empire.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub claim_allegiance: Option<String>,
	/// Require this controlling Power at the same departure, strictly under 15 ly.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub departure_power: Option<String>,
	/// Require a reported Fortified system within 20 ly or Stronghold within
	/// 30 ly of the destination controlled by this Power. May differ from departure.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub acquisition_power: Option<String>,
	/// Every one of these kinds of bodies.
	pub bodies: Vec<BodyCount>,
}

/// Finds the nearest systems.
///
/// Each row of the answer is one system, with what is known about it, for example:
///
/// - `address`, `name`, `position_ly` and `distance_ly`
/// - `population`, `allegiance`, `government`, `economy`, `second_economy` and `security`,
///   reported at `society_at`
/// - `controlling_faction`, `factions` with their influence and states, and `conflicts`,
///   reported at `factions_at`
/// - `powers`, `power` and `power_state`, reported at `power_at`
/// - `star_class` of the arrival star, and `body_count`
/// - `signals`: signal sources, each with the time when it was seen
/// - `updated_at`: when anybody last reported anything from there. Null for a system that
///   is known only from plotted routes.
///
/// Some filters add an object to each row:
///
/// - [`SystemSearch::survey`] adds `survey`. It counts bodies: `classified`, `planets`,
///   `high_metal_content`, `rocky` (only landable ones), `unmapped`, `footfalls` that may
///   be the first, and `unknown_claims`. `nearest_rocky` and `nearest_rocky_ls` are about the landable rocky
///   body closest to the arrival star. `value_cr` is the estimate for the planets, and
///   `oldest_claim` is the time of the oldest report about maps and footfalls.
///   `systems_within_30_ly` and `footfalls_within_30_ly` count among the rows of the
///   answer.
/// - [`SystemSearch::catalog`] adds `catalog` with `state`, `reported_total`, `cataloged`
///   and `gap`, and more counts and times for the stars and planets.
/// - The filters about a departure or a claim add `departure`, the inhabited system to
///   claim from. If they ask for a claim station, that is in its `claim_station`.
/// - [`SystemSearch::acquisition_power`] adds `support`, the system of that power.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the database fails.
pub async fn find_systems(
	db: &mut PgConnection,
	search: &SystemSearch,
	near: &Near,
	time: Duration,
) -> Result<Found, SearchError> {
	find_systems_with_execution(db, search, near, time, &mut crate::Execution::ordinary()).await
}

/// Like [`find_systems`], and it can go on where an earlier search ended.
///
/// [`Checkpoint`](crate::Checkpoint) explains how. The filter and the area must be those
/// of the search that the checkpoint is from.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the checkpoint is from another area or if the database
/// fails. It does not notice another filter.
pub async fn find_systems_with_execution(
	db: &mut PgConnection,
	search: &SystemSearch,
	near: &Near,
	time: Duration,
	execution: &mut crate::Execution,
) -> Result<Found, SearchError> {
	execution.observe_systems(search.name_prefix.is_none() && search.survey.is_none());
	let found = search_systems(db, search, near, time, execution).await;
	execution.observe_systems(false);
	let mut found = found?;
	if search.survey.is_some() {
		survey::count_neighbors(&mut found.rows);
	}
	Ok(found)
}

async fn search_systems(
	db: &mut PgConnection,
	search: &SystemSearch,
	near: &Near,
	time: Duration,
	execution: &mut crate::Execution,
) -> Result<Found> {
	near.check()?;
	search.check()?;
	let start = Instant::now();
	let plan = Plan::new(db, search, near.limit).await?;
	// One that goes on has looked for the name already.
	if let Some(prefix) = search
		.name_prefix
		.as_ref()
		.filter(|_| !execution.is_resumed())
	{
		measure::strategy(Strategy::Names);
		// Half of the time is left to look around if too many have such a name.
		let named = match_names(db, prefix, MOST_NAMED, time / 2).await?;
		if named.complete {
			let statement = plan.statement(&Shell::whole(near), Some(named.addresses));
			let left = time.saturating_sub(start.elapsed());
			if let Some(rows) = run(db, statement, left).await? {
				execution.completed();
				measure::stopped(Stop::WholeRadius);
				measure::finished(true);
				return Ok(Found {
					rows: rows
						.iter()
						.map(|row| row.try_get("row"))
						.collect::<Result<_, _>>()?,
					search_complete: true,
					searched_radius_ly: near.radius_ly,
				});
			}
		}
	}
	let left = time.saturating_sub(start.elapsed());
	walk_with_execution(db, near, Best::Nearest, left, execution, |shell| {
		plan.statement(shell, None)
	})
	.await
}

/// Systems whose names start with a text, up to which they are looked up at once.
const MOST_NAMED: usize = 1000;

impl SystemSearch {
	fn check(&self) -> Result<()> {
		fn is_empty<T: PartialOrd>(least: Option<T>, most: Option<T>) -> bool {
			least.zip(most).is_some_and(|(least, most)| least > most)
		}
		refuse_unless!(
			!is_empty(self.min_population, self.max_population)
				&& !is_empty(self.min_bodies, self.max_bodies)
				&& !is_empty(self.min_age_hours, self.max_age_hours),
			"a least value is above the most"
		);
		Ok(())
	}
}

struct Plan<'a> {
	search: &'a SystemSearch,
	limit: i64,
	allegiances: Vec<i16>,
	governments: Vec<i16>,
	economies: Vec<i16>,
	securities: Vec<i16>,
	powers: Vec<i16>,
	power_states: Vec<i16>,
	star_classes: Vec<i16>,
	faction: Option<i32>,
	departure_faction: Option<i32>,
	claim: Claim,
	departure_power: Option<i16>,
	acquisition_power: Option<i16>,
	faction_states: Vec<i16>,
	conflicts: Vec<i16>,
	signals: Vec<i16>,
	bodies: Vec<(BodyFilter, i64)>,
}

impl<'a> Plan<'a> {
	async fn new(db: &mut PgConnection, search: &'a SystemSearch, limit: usize) -> Result<Self> {
		let departure_faction = match &search.departure_faction {
			Some(name) => Some(faction(db, name).await?),
			None => None,
		};
		let claim = Claim {
			faction: match &search.claim_faction {
				Some(name) => Some(faction(db, name).await?),
				None => None,
			},
			allegiance: codes(db, &ALLEGIANCE, search.claim_allegiance.as_slice())
				.await?
				.first()
				.copied(),
		};
		let faction = match &search.faction {
			Some(name) => Some(faction(db, name).await?),
			None if search.min_influence_percent.is_some() => {
				return Err(refuse("name the faction that needs the influence").into());
			}
			None => None,
		};
		let mut bodies = Vec::with_capacity(search.bodies.len());
		for one in &search.bodies {
			bodies.push((
				BodyFilter::new(db, &crate::ResolvedBodySearch::include_all(&one.like)?).await?,
				one.min_count.max(1),
			));
		}
		Ok(Self {
			search,
			limit: i64::try_from(limit)?,
			allegiances: codes(db, &ALLEGIANCE, &search.allegiances).await?,
			governments: codes(db, &GOVERNMENT, &search.governments).await?,
			economies: codes(db, &ECONOMY, &search.economies).await?,
			securities: codes(db, &SECURITY, &search.securities).await?,
			powers: codes(db, &POWER, &search.powers).await?,
			power_states: codes(db, &POWER_STATE, &search.power_states).await?,
			star_classes: codes(db, &BODY_CLASS, &search.star_classes).await?,
			faction,
			departure_faction,
			claim,
			departure_power: codes(db, &POWER, search.departure_power.as_slice())
				.await?
				.first()
				.copied(),
			acquisition_power: codes(db, &POWER, search.acquisition_power.as_slice())
				.await?
				.first()
				.copied(),
			faction_states: codes(db, &FACTION_STATE, &search.faction_states).await?,
			conflicts: codes(db, &CONFLICT_TYPE, &search.conflicts).await?,
			signals: codes(db, &SYSTEM_SIGNAL, &search.signals).await?,
			bodies,
		})
	}

	/// Whether only inhabited systems can match, which have an index of their own.
	fn inhabited(&self) -> bool {
		self.search.min_population.is_some_and(|least| least > 0)
			|| self.faction.is_some()
			|| !(self.faction_states.is_empty() && self.conflicts.is_empty())
	}

	/// The nearest of the systems in a shell, or of those named in all the space
	/// within it.
	fn statement(&self, shell: &Shell, named: Option<Vec<i64>>) -> QueryBuilder<Postgres> {
		let mut query = QueryBuilder::new("SELECT f.distance, ");
		query.push(answer("f"));
		if self.search.survey.is_some() {
			query.push(" || jsonb_build_object('survey', f.survey)");
		}
		if !self.search.catalog.is_empty() {
			// Out here it is read for the rows of the answer only.
			query.push(" || jsonb_build_object('catalog', ");
			query.push(evidence("f")).push(")");
		}
		if self.has_departure() {
			query.push(" || jsonb_build_object('departure', f.departure)");
		}
		if self.acquisition_power.is_some() {
			query.push(" || jsonb_build_object('support', f.support)");
		}
		query.push(" AS row FROM (SELECT s.*, ");
		if self.has_departure() {
			query.push("to_jsonb(origin) AS departure, ");
		}
		if self.acquisition_power.is_some() {
			query.push("to_jsonb(support) AS support, ");
		}
		if self.search.survey.is_some() {
			query.push("to_jsonb(report) AS survey, ");
		}
		shell.distance(&mut query, "s");
		query.push(" AS distance FROM galaxy.system AS s ");
		if self.has_departure() {
			push_neighbor(
				&mut query,
				self.departure_faction,
				self.departure_power,
				self.claim,
				false,
			);
		}
		if let Some(power) = self.acquisition_power {
			push_neighbor(&mut query, None, Some(power), Claim::default(), true);
		}
		if let Some(survey) = self.search.survey {
			survey::push(&mut query, survey);
		}
		query.push(" WHERE ");
		shell.bound(&mut query, "s");
		if let Some(addresses) = named {
			query.push(" AND s.address = ANY(").push_bind(addresses);
			query.push(")");
		} else if let Some(prefix) = &self.search.name_prefix {
			query.push(" AND lower(galaxy.system_name(s.address, s.region, s.name)) LIKE lower(");
			query.push_bind(pattern(prefix.trim())).push(")");
		}
		self.filter(&mut query);
		query
			.push(" ORDER BY distance, s.address LIMIT ")
			.push_bind(self.limit);
		query.push(") AS f ORDER BY f.distance, f.address");
		query
	}

	fn has_departure(&self) -> bool {
		self.departure_faction.is_some() || self.departure_power.is_some() || self.claim.required()
	}

	fn filter(&self, query: &mut QueryBuilder<Postgres>) {
		let search = self.search;
		if self.inhabited() {
			query.push(" AND s.population > 0");
		}
		if let Some(least) = search.min_population {
			query.push(" AND s.population >= ").push_bind(least);
		}
		if let Some(most) = search.max_population {
			query.push(" AND s.population <= ").push_bind(most);
		}
		if let Some(least) = search.min_bodies {
			query.push(" AND s.body_count >= ").push_bind(least);
		}
		if let Some(most) = search.max_bodies {
			query.push(" AND s.body_count <= ").push_bind(most);
		}
		self.push_age(query);
		if !search.catalog.is_empty() {
			query.push(" AND ");
			query.push(catalog::any_of(&search.catalog, "s"));
		}
		for (condition, codes) in [
			("s.allegiance = ANY($)", &self.allegiances),
			("s.government = ANY($)", &self.governments),
			("ARRAY[s.economy, s.second_economy] && $", &self.economies),
			("s.security = ANY($)", &self.securities),
			("(s.powers || s.power) && $", &self.powers),
			("s.power_state = ANY($)", &self.power_states),
			("s.star_class = ANY($)", &self.star_classes),
			(
				"EXISTS (SELECT FROM galaxy.system_faction AS p WHERE p.system_address = s.address
					AND p.active_states && $)",
				&self.faction_states,
			),
			(
				"EXISTS (SELECT FROM galaxy.system_conflict AS c WHERE c.system_address = s.address
					AND c.status = 2 AND c.kind = ANY($))",
				&self.conflicts,
			),
		] {
			if !codes.is_empty() {
				let (before, after) = condition.split_once('$').unwrap_or((condition, ""));
				query.push(" AND ").push(before);
				query.push_bind(codes.clone()).push(after);
			}
		}
		for signal in &self.signals {
			query.push(
				" AND EXISTS (SELECT FROM galaxy.system_signal AS g WHERE g.system_address = s.address
					AND g.kind = ",
			);
			query.push_bind(*signal).push(")");
		}
		if let Some(faction) = self.faction {
			query.push(
				" AND EXISTS (SELECT FROM galaxy.system_faction AS p WHERE p.system_address = s.address
					AND p.faction_id = ",
			);
			query.push_bind(faction);
			if let Some(least) = search.min_influence_percent {
				query.push(" AND p.influence >= ").push_bind(least / 100.0);
			}
			query.push(")");
		}
		for (filter, count) in &self.bodies {
			query.push(
				" AND (SELECT count(*) FROM galaxy.body AS b WHERE b.system_address = s.address",
			);
			filter.push(query);
			query.push(") >= ").push_bind(*count);
		}
		if search.colonizable {
			query.push(" AND ").push(UNCLAIMED);
			if !self.has_departure() {
				query.push(format!(
					" AND EXISTS (SELECT FROM galaxy.system AS n WHERE {}
					AND {DISTANCE_SQUARED} <= {RANGE} * {RANGE})",
					neighboring_cells(false)
				));
			}
		}
	}
}

pub(crate) const DISTANCE_SQUARED: &str =
	"(n.x::float8 - s.x) ^ 2 + (n.y::float8 - s.y) ^ 2 + (n.z::float8 - s.z) ^ 2";

// For a 30 ly radius also visit the middle cell on each axis. The final
// distance check is spherical, before any rounding for display.
pub(crate) fn neighboring_cells(support: bool) -> String {
	let offsets = if support {
		"(-30::real),(0::real),(30::real)"
	} else {
		"(-15::real),(15::real)"
	};
	format!("n.population > 0 AND galaxy.cell(n.x, n.y, n.z) = ANY(ARRAY(
		SELECT DISTINCT galaxy.cell(s.x + dx, s.y + dy, s.z + dz)
		FROM (VALUES {offsets}) AS a (dx), (VALUES {offsets}) AS b (dy), (VALUES {offsets}) AS c (dz)))")
}

/// SQL for a station `t` that stays in its system and has a System Colonisation contact.
/// Carriers have no such contact, so one of an unknown type is no carrier.
pub(crate) const CONTACT: &str =
	"(t.kind IS NULL OR t.kind NOT IN (7,8,9)) AND 40 = ANY(t.services)";

/// SQL for a system `s` that nobody lives in and that has no station of its own, nor
/// one of an unknown type.
const UNCLAIMED: &str = "coalesce(s.population, 0) = 0 AND NOT EXISTS (
	SELECT FROM galaxy.station AS h WHERE h.system_address = s.address
		AND (h.kind IS NULL OR h.kind NOT IN (7, 8, 9)))";

/// Match the owner and service on a single fixed station. The claim
/// station and the system it orbits can have different controllers.
#[derive(Clone, Copy, Default)]
pub(crate) struct Claim {
	pub faction: Option<i32>,
	pub allegiance: Option<i16>,
}

impl Claim {
	pub(crate) fn required(self) -> bool {
		self.faction.is_some() || self.allegiance.is_some()
	}

	pub(crate) fn join(self, query: &mut QueryBuilder<Postgres>) {
		query.push(format!(
			" JOIN LATERAL (
			SELECT t.id::text AS id, coalesce(t.given_name || ' ' || t.name, t.name) AS name,
				(SELECT name FROM galaxy.faction WHERE id = t.faction_id) AS faction,
				{} AS allegiance, t.arrival_ls, t.docked_at,
				('{{small,medium,large}}'::text[])[{}] AS largest_pad
			FROM galaxy.station t WHERE t.system_address = n.address AND {CONTACT}",
			name_of(&ALLEGIANCE, "t.allegiance"),
			crate::station::LARGEST_PAD
		));
		self.push_owner(query);
		query.push(format!(
			" ORDER BY {} DESC NULLS LAST, t.arrival_ls, t.id LIMIT 1) port ON true ",
			crate::station::LARGEST_PAD
		));
	}

	/// Adds the conditions for the owner of the station `t`.
	pub(crate) fn push_owner(self, query: &mut QueryBuilder<Postgres>) {
		if let Some(id) = self.faction {
			query.push(" AND t.faction_id = ").push_bind(id);
		}
		if let Some(id) = self.allegiance {
			query.push(" AND t.allegiance = ").push_bind(id);
		}
	}
}

fn push_neighbor(
	query: &mut QueryBuilder<Postgres>,
	faction: Option<i32>,
	power: Option<i16>,
	claim: Claim,
	support: bool,
) {
	query.push(format!(" JOIN LATERAL (
		SELECT n.address::text AS address, galaxy.system_name(n.address,n.region,n.name) AS name,
			n.factions_at, (SELECT name FROM galaxy.faction WHERE id = n.controlling_faction) AS controlling_faction,
			{} AS power, {} AS power_state, n.power_at, sqrt({DISTANCE_SQUARED}) AS distance_ly {}
		FROM galaxy.system n ",
		name_of(&POWER, "n.power"), name_of(&POWER_STATE, "n.power_state"),
		if claim.required() { ", to_jsonb(port) AS claim_station" } else { "" }));
	if claim.required() {
		claim.join(query);
	}
	query.push(format!(
		" WHERE {} AND n.address <> s.address",
		neighboring_cells(support)
	));
	if let Some(id) = faction {
		query.push(" AND n.controlling_faction = ").push_bind(id);
	}
	if let Some(id) = power {
		query.push(" AND n.power = ").push_bind(id);
	}
	if support {
		query.push(format!(
			" AND n.power_state IN (2,3) AND {DISTANCE_SQUARED}
			<= CASE n.power_state WHEN 2 THEN 400 ELSE 900 END"
		));
	} else {
		query.push(format!(" AND {DISTANCE_SQUARED} < {RANGE} * {RANGE}"));
	}
	query.push(" ORDER BY distance_ly, n.address LIMIT 1) ");
	query
		.push(if support { "support" } else { "origin" })
		.push(" ON true ");
}

impl Plan<'_> {
	fn push_age(&self, query: &mut QueryBuilder<Postgres>) {
		// Nothing is older, and the server refuses times before its calendar.
		let ago = |hours: i32| hours.clamp(0, 1_000_000);
		if let Some(hours) = self.search.max_age_hours {
			query.push(" AND s.updated_at >= now() - make_interval(hours => ");
			// A clock that is far ahead says nothing about how old a report is.
			query
				.push_bind(ago(hours))
				.push(") AND s.updated_at <= now() + interval '5 minutes'");
		}
		if let Some(hours) = self.search.min_age_hours {
			query.push(" AND s.updated_at <= now() - make_interval(hours => ");
			query.push_bind(ago(hours)).push(")");
		}
	}
}

/// SQL for everything about a system but its bodies and stations. The row of
/// `galaxy.system` is `s`, with its distance.
pub(crate) fn answer(s: &str) -> String {
	format!(
		"jsonb_build_object(
			'address', {s}.address::text,
			'name', galaxy.system_name({s}.address, {s}.region, {s}.name),
			'position_ly', jsonb_build_array({s}.x, {s}.y, {s}.z),
			'distance_ly', round({s}.distance::numeric, 2),
			'population', {s}.population,
			'allegiance', {allegiance},
			'government', {government},
			'economy', {economy},
			'second_economy', {second_economy},
			'security', {security},
			'controlling_faction', (SELECT name FROM galaxy.faction WHERE id = {s}.controlling_faction),
			'power', {power},
			'powers', {powers},
			'power_state', {power_state},
			'power_at', {s}.power_at,
			'star_class', {star_class},
			'body_count', {s}.body_count,
			'factions', (SELECT jsonb_agg(jsonb_build_object('name', n.name,
					'allegiance', {faction_allegiance}, 'government', {faction_government},
					'influence_percent', round((p.influence * 100)::numeric, 2), 'state', {state},
					'active_states', {active_states}, 'pending_states', {pending_states},
					'recovering_states', {recovering_states})
					ORDER BY p.influence DESC NULLS LAST)
				FROM galaxy.system_faction AS p JOIN galaxy.faction AS n ON n.id = p.faction_id
				WHERE p.system_address = {s}.address),
			'conflicts', (SELECT jsonb_agg(jsonb_build_object('kind', {kind}, 'status', {status},
					'first', jsonb_build_object('faction', a.name, 'stake', c.first_stake, 'days_won', c.first_days_won),
					'second', jsonb_build_object('faction', z.name, 'stake', c.second_stake, 'days_won', c.second_days_won)))
				FROM galaxy.system_conflict AS c
				JOIN galaxy.faction AS a ON a.id = c.first_faction
				JOIN galaxy.faction AS z ON z.id = c.second_faction
				WHERE c.system_address = {s}.address),
			'signals', (SELECT jsonb_agg(jsonb_build_object('kind', {signal}, 'name', g.name,
					'count', g.count, 'seen_at', g.seen_at) ORDER BY g.kind, g.name)
				FROM galaxy.system_signal AS g WHERE g.system_address = {s}.address),
			'updated_at', {s}.updated_at,
			'society_at', {s}.society_at,
			'factions_at', {s}.factions_at)",
		allegiance = name_of(&ALLEGIANCE, &format!("{s}.allegiance")),
		government = name_of(&GOVERNMENT, &format!("{s}.government")),
		economy = name_of(&ECONOMY, &format!("{s}.economy")),
		second_economy = name_of(&ECONOMY, &format!("{s}.second_economy")),
		security = name_of(&SECURITY, &format!("{s}.security")),
		power = name_of(&POWER, &format!("{s}.power")),
		powers = names_of(&POWER, &format!("{s}.powers")),
		power_state = name_of(&POWER_STATE, &format!("{s}.power_state")),
		star_class = name_of(&BODY_CLASS, &format!("{s}.star_class")),
		faction_allegiance = name_of(&ALLEGIANCE, "n.allegiance"),
		faction_government = name_of(&GOVERNMENT, "n.government"),
		state = name_of(&FACTION_STATE, "p.state"),
		active_states = names_of(&FACTION_STATE, "p.active_states"),
		pending_states = names_of(&FACTION_STATE, "p.pending_states"),
		recovering_states = names_of(&FACTION_STATE, "p.recovering_states"),
		kind = name_of(&CONFLICT_TYPE, "c.kind"),
		status = name_of(&CONFLICT_STATUS, "c.status"),
		signal = name_of(&SYSTEM_SIGNAL, "g.kind"),
	)
}
