//! The rows of the answer. Names and places are read once the best are known.
use super::{
	Ranked,
	rules::{ACQUIRED, Facts, Fighter, Party, word},
};
use crate::{
	near::run,
	terms::{name_of, names_of},
};
use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use edd_galaxy_model::vocabulary::{
	ALLEGIANCE, CONFLICT_STATUS, CONFLICT_TYPE, POWER, POWER_STATE,
};
use serde_json::{Value, json};
use sqlx::{PgConnection, QueryBuilder, Row};
use std::{
	collections::{BTreeSet, HashMap},
	time::{Duration, Instant},
};

/// Over how many days the change of influence is told.
const TREND_DAYS: i64 = 7;

#[expect(
	clippy::cast_precision_loss,
	reason = "it is a power of ten below a thousand"
)]
fn round(value: f64, places: u32) -> f64 {
	let by = 10_u64.pow(places) as f64;
	(value * by).round() / by
}

fn percent(share: f64) -> f64 {
	round(share * 100.0, 2)
}

#[derive(Default)]
struct Names {
	powers: HashMap<i16, String>,
	factions: HashMap<i32, String>,
	systems: HashMap<i64, Value>,
	/// Influence a week ago, by system and faction, if it was known then.
	before: HashMap<(i64, i32), f64>,
}

impl Names {
	fn power(&self, code: i16) -> Value {
		json!(self.powers.get(&code))
	}

	fn faction(&self, id: i32) -> Value {
		json!(self.factions.get(&id))
	}

	fn party(&self, party: Party) -> Value {
		match party {
			Party::Power(code) => json!({"type": "power", "name": self.power(code)}),
			Party::Faction(id) => json!({"type": "faction", "name": self.faction(id)}),
			Party::Superpower(code) => {
				json!({"type": "superpower", "name": word(&ALLEGIANCE, Some(code))})
			}
		}
	}

	fn fighter(&self, fighter: Option<&Fighter>) -> Value {
		fighter.map_or(Value::Null, |fighter| {
			json!({"faction": self.faction(fighter.faction), "days_won": fighter.days_won,
				"stake": fighter.stake})
		})
	}

	fn change(&self, address: i64, faction: i32, now: Option<f64>) -> Value {
		let before = self.before.get(&(address, faction));
		json!(now.zip(before).map(|(now, before)| percent(now - before)))
	}

	fn facts(&self, address: i64, facts: &Facts) -> Value {
		match facts {
			Facts::Level {
				power,
				state,
				next,
				progress,
				points,
				is_below,
				reinforcement,
				undermining,
			} => json!({
				"power": self.power(*power), "state": word(&POWER_STATE, Some(*state)),
				"next_state": word(&POWER_STATE, Some(*next)), "progress_percent": percent(*progress),
				"control_points": points, "is_below": is_below,
				"reinforcement": reinforcement, "undermining": undermining,
			}),
			Facts::Acquire {
				power,
				progress,
				points,
				anchor,
				contenders,
				is_contested,
			} => json!({
				"power": self.power(*power), "progress_percent": percent(*progress),
				"control_points": points, "is_contested": is_contested,
				"supported_from": anchor.map(|anchor| {
					let system = self.systems.get(&anchor.address);
					json!({"address": anchor.address.to_string(),
						"name": system.map(|system| &system["name"]),
						"state": word(&POWER_STATE, Some(anchor.state)),
						"distance_ly": round(anchor.distance, 2), "reported_at": anchor.at})
				}),
				"contenders": contenders.iter().map(|(power, progress)| json!({
					"power": self.power(*power), "progress_percent": percent(*progress),
					"control_points": (progress * ACQUIRED).round(),
				})).collect::<Vec<_>>(),
			}),
			Facts::Conflict {
				kind,
				status,
				work_for,
				against,
				is_about_control,
			} => json!({
				"conflict": word(&CONFLICT_TYPE, *kind),
				"status": word(&CONFLICT_STATUS, Some(*status)),
				"work_for": self.fighter(work_for.as_ref()), "against": self.fighter(against.as_ref()),
				"is_about_control": is_about_control,
			}),
			Facts::Control {
				controller,
				challenger,
				work_for,
				against,
			} => {
				let side = |(faction, influence): (i32, f64)| {
					json!({"faction": self.faction(faction), "influence_percent": percent(influence),
						"change_in_a_week": self.change(address, faction, Some(influence))})
				};
				json!({"controller": side(*controller), "challenger": side(*challenger),
					"work_for": self.faction(*work_for), "against": self.faction(*against)})
			}
			Facts::Influence {
				faction,
				influence,
				state,
			} => json!({
				"faction": self.faction(*faction), "influence_percent": influence.map(percent),
				"change_in_a_week": self.change(address, *faction, *influence), "state": state,
			}),
		}
	}
}

impl Facts {
	fn factions(&self) -> Vec<i32> {
		match self {
			Self::Level { .. } | Self::Acquire { .. } => Vec::new(),
			Self::Conflict {
				work_for, against, ..
			} => [work_for, against]
				.into_iter()
				.flatten()
				.map(|side| side.faction)
				.collect(),
			Self::Control {
				controller,
				challenger,
				..
			} => vec![controller.0, challenger.0],
			Self::Influence { faction, .. } => vec![*faction],
		}
	}
}

/// Describes the best. If the time is up first, the rows say that they lack names.
pub(super) async fn rows(
	db: &mut PgConnection,
	best: Vec<Ranked>,
	now: DateTime<Utc>,
	time: Duration,
) -> Result<Vec<Value>> {
	if best.is_empty() {
		return Ok(Vec::new());
	}
	let names = read(db, &best, now, time).await?;
	let is_short = names.is_none();
	let names = names.unwrap_or_default();
	let rows = best.iter().map(|one| {
		let chance = &one.chance;
		let party = |parties: &[Party]| -> Vec<_> {
			parties.iter().map(|party| names.party(*party)).collect()
		};
		let mut row = json!({
			"address": one.address.to_string(),
			"position_ly": one.at,
			"distance_ly": round(one.distance, 2),
			"kind": chance.kind,
			"score": round(one.score, 0),
			"helps": party(&chance.helps),
			"hinders": party(&chance.hinders),
			"why": names.facts(one.address, &chance.facts),
			"certainty": chance.certainty,
			"actions": chance.actions,
			"reported_at": chance.reported_at,
			"outdated": chance.is_outdated,
		});
		if let (Some(row), Some(Value::Object(system))) =
			(row.as_object_mut(), names.systems.get(&one.address))
		{
			row.extend(system.clone());
		}
		if is_short {
			row["details_missing"] = json!(true);
		}
		row
	});
	Ok(rows.collect())
}

/// Reads what the rows need to be understood, or nothing if the time was up.
async fn read(
	db: &mut PgConnection,
	best: &[Ranked],
	now: DateTime<Utc>,
	time: Duration,
) -> Result<Option<Names>> {
	let start = Instant::now();
	let left = || time.saturating_sub(start.elapsed());
	let mut names = Names::default();

	let query = QueryBuilder::new("SELECT code, name FROM galaxy.term WHERE vocabulary = 'power'");
	let Some(rows) = run(db, query, left()).await? else {
		return Ok(None);
	};
	for row in &rows {
		names
			.powers
			.insert(row.try_get("code")?, row.try_get("name")?);
	}

	let anchors = best.iter().filter_map(|one| match &one.chance.facts {
		Facts::Acquire { anchor, .. } => anchor.map(|anchor| anchor.address),
		_ => None,
	});
	let systems: BTreeSet<i64> = best.iter().map(|one| one.address).chain(anchors).collect();
	let mut query = QueryBuilder::new(format!(
		"SELECT s.address, jsonb_build_object(
			'name', galaxy.system_name(s.address, s.region, s.name), 'population', s.population,
			'allegiance', {}, 'controlling_faction', (SELECT name FROM galaxy.faction WHERE id = s.controlling_faction),
			'power', {}, 'power_state', {}, 'powers', {}) AS row
		FROM galaxy.system AS s WHERE s.address = ANY(",
		name_of(&ALLEGIANCE, "s.allegiance"),
		name_of(&POWER, "s.power"),
		name_of(&POWER_STATE, "s.power_state"),
		names_of(&POWER, "s.powers"),
	));
	query
		.push_bind(systems.into_iter().collect::<Vec<_>>())
		.push(")");
	let Some(rows) = run(db, query, left()).await? else {
		return Ok(None);
	};
	for row in &rows {
		names
			.systems
			.insert(row.try_get("address")?, row.try_get("row")?);
	}

	let of_parties = best.iter().flat_map(|one| {
		let parties = one.chance.helps.iter().chain(&one.chance.hinders);
		parties.filter_map(|party| match party {
			Party::Faction(id) => Some(*id),
			_ => None,
		})
	});
	let pairs: BTreeSet<(i64, i32)> = best
		.iter()
		.flat_map(|one| {
			let factions = one.chance.facts.factions();
			factions.into_iter().map(|faction| (one.address, faction))
		})
		.collect();
	let factions: BTreeSet<i32> = pairs
		.iter()
		.map(|(_, faction)| *faction)
		.chain(of_parties)
		.collect();
	if factions.is_empty() {
		return Ok(Some(names));
	}
	let mut query = QueryBuilder::new("SELECT id, name FROM galaxy.faction WHERE id = ANY(");
	query
		.push_bind(factions.into_iter().collect::<Vec<_>>())
		.push(")");
	let Some(rows) = run(db, query, left()).await? else {
		return Ok(None);
	};
	for row in &rows {
		names
			.factions
			.insert(row.try_get("id")?, row.try_get("name")?);
	}

	let (addresses, factions): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
	let mut query = QueryBuilder::new(
		"SELECT k.address, k.faction, (SELECT h.influence FROM galaxy.influence_history AS h
			WHERE h.system_address = k.address AND h.faction_id = k.faction AND h.changed_at <= ",
	);
	query.push_bind(now - TimeDelta::days(TREND_DAYS));
	query.push(" ORDER BY h.changed_at DESC LIMIT 1) AS before FROM unnest(");
	query.push_bind(addresses).push("::bigint[], ");
	query.push_bind(factions);
	query.push("::integer[]) AS k (address, faction)");
	// The rows are of use without it.
	for row in &run(db, query, left()).await?.unwrap_or_default() {
		if let Some(before) = row.try_get::<Option<f32>, _>("before")? {
			let key = (row.try_get("address")?, row.try_get("faction")?);
			names.before.insert(key, before.into());
		}
	}
	Ok(Some(names))
}
