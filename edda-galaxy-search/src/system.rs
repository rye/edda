//! Systems near a point.
use crate::{
	BodySearch, Found, Near,
	body::Filter as BodyFilter,
	directory::{match_names, pattern},
	near::{Best, Shell, run, walk},
	refuse,
	terms::{codes, faction, name_of, names_of},
};
use anyhow::{Result, ensure};
use edda_galaxy_model::vocabulary::{
	ALLEGIANCE, BODY_CLASS, CONFLICT_STATUS, CONFLICT_TYPE, ECONOMY, FACTION_STATE, GOVERNMENT,
	POWER, POWER_STATE, SECURITY, SYSTEM_SIGNAL,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};
use std::time::{Duration, Instant};

/// How far from an inhabited system a claim can be made, in light-years.
const RANGE: f32 = 15.0;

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

/// What a system must be like. A filter that is left out accepts everything, and
/// an unknown value satisfies no filter.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SystemSearch {
	/// The start of the name in any letter case. If few systems have such a name,
	/// all of them are found at any distance within the radius.
	pub name_prefix: Option<String>,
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
	/// Only uninhabited systems within reach of an inhabited one, 15 light-years,
	/// that could be claimed for colonization.
	pub colonizable: bool,
	/// Every one of these kinds of bodies.
	pub bodies: Vec<BodyCount>,
}

/// Finds the nearest systems.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if
/// the database fails.
pub async fn find_systems(
	db: &mut PgConnection,
	search: &SystemSearch,
	near: &Near,
	time: Duration,
) -> Result<Found> {
	near.check()?;
	search.check()?;
	let start = Instant::now();
	let plan = Plan::new(db, search, near.limit).await?;
	if let Some(prefix) = &search.name_prefix {
		// Half of the time is left to look around if too many have such a name.
		let named = match_names(db, prefix, MOST_NAMED, time / 2).await?;
		if named.complete {
			let statement = plan.statement(&Shell::whole(near), Some(named.addresses));
			let left = time.saturating_sub(start.elapsed());
			if let Some(rows) = run(db, statement, left).await? {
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
	walk(db, near, Best::Nearest, left, |shell| {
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
		ensure!(
			!is_empty(self.min_population, self.max_population)
				&& !is_empty(self.min_bodies, self.max_bodies)
				&& !is_empty(self.min_age_hours, self.max_age_hours),
			refuse("a least value is above the most")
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
	faction_states: Vec<i16>,
	conflicts: Vec<i16>,
	signals: Vec<i16>,
	bodies: Vec<(BodyFilter, i64)>,
}

impl<'a> Plan<'a> {
	async fn new(db: &mut PgConnection, search: &'a SystemSearch, limit: usize) -> Result<Self> {
		let faction = match &search.faction {
			Some(name) => Some(faction(db, name).await?),
			None if search.min_influence_percent.is_some() => {
				return Err(refuse("name the faction that needs the influence"));
			}
			None => None,
		};
		let mut bodies = Vec::with_capacity(search.bodies.len());
		for one in &search.bodies {
			bodies.push((BodyFilter::new(db, &one.like).await?, one.min_count.max(1)));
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
	fn statement(&self, shell: &Shell, named: Option<Vec<i64>>) -> QueryBuilder<'static, Postgres> {
		let mut query = QueryBuilder::new("SELECT f.distance, ");
		query.push(answer("f"));
		query.push(" AS row FROM (SELECT s.*, ");
		shell.distance(&mut query, "s");
		query.push(" AS distance FROM galaxy.system AS s WHERE ");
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
			.push(" ORDER BY distance LIMIT ")
			.push_bind(self.limit);
		query.push(") AS f ORDER BY f.distance");
		query
	}

	fn filter(&self, query: &mut QueryBuilder<'static, Postgres>) {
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
			// The cells around a system that its neighbors within reach can be in.
			query.push(format!(
				" AND coalesce(s.population, 0) = 0 AND NOT EXISTS (
					SELECT FROM galaxy.station AS h WHERE h.system_address = s.address AND h.kind NOT IN (7, 8, 9))
				AND EXISTS (SELECT FROM galaxy.system AS n WHERE n.population > 0
					AND galaxy.cell(n.x, n.y, n.z) = ANY(ARRAY(
						SELECT DISTINCT galaxy.cell(s.x + dx, s.y + dy, s.z + dz)
						FROM (VALUES (-{RANGE}::real), ({RANGE})) AS a (dx), (VALUES (-{RANGE}::real), ({RANGE})) AS b (dy),
							(VALUES (-{RANGE}::real), ({RANGE})) AS c (dz)))
					AND (n.x - s.x) ^ 2 + (n.y - s.y) ^ 2 + (n.z - s.z) ^ 2 <= {RANGE} * {RANGE})"
			));
		}
	}
}

impl Plan<'_> {
	fn push_age(&self, query: &mut QueryBuilder<'static, Postgres>) {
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
			'star_class', {star_class},
			'body_count', {s}.body_count,
			'factions', (SELECT jsonb_agg(jsonb_build_object('name', n.name,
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
		state = name_of(&FACTION_STATE, "p.state"),
		active_states = names_of(&FACTION_STATE, "p.active_states"),
		pending_states = names_of(&FACTION_STATE, "p.pending_states"),
		recovering_states = names_of(&FACTION_STATE, "p.recovering_states"),
		kind = name_of(&CONFLICT_TYPE, "c.kind"),
		status = name_of(&CONFLICT_STATUS, "c.status"),
		signal = name_of(&SYSTEM_SIGNAL, "g.kind"),
	)
}
