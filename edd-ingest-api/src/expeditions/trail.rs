//! Where a trip went, what each of its legs brought, and what is still unsold.
use super::{span, view::time};
use chrono::DateTime;
use edd_commander_state::{
	body_scans::{Findings, Flown, MARGIN_SECONDS, Step, Trail},
	unsold_data::UnsoldData,
};
use edd_journal_protocol::expeditions::{Expedition, ExpeditionLeg};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The newest stays in one answer. It is more than a week of flying.
const MOST_STEPS: usize = 4096;
/// A rate from less time than this would only say how the leg began.
const LEAST_RATE_SECONDS: u64 = 600;

#[expect(
	clippy::trivially_copy_pass_by_ref,
	reason = "serde passes a reference"
)]
const fn is_zero(value: &u64) -> bool {
	*value == 0
}

/// What the finds of a stay, a leg or a trip are worth, as far as anybody can say.
#[derive(Clone, Copy, Debug, Default, Serialize)]
struct Worth {
	/// Scans, maps and samples together. None if nothing could be valued.
	#[serde(skip_serializing_if = "Option::is_none")]
	credits: Option<u64>,
	#[serde(skip_serializing_if = "Option::is_none")]
	sample_credits: Option<u64>,
	/// What the samples bring on top if nobody logged them before the sale.
	#[serde(skip_serializing_if = "Option::is_none")]
	possible_bonus: Option<u64>,
	/// Bodies and samples without an estimate.
	#[serde(skip_serializing_if = "is_zero")]
	unvalued: u64,
}

fn sum(values: impl Iterator<Item = u64>) -> Option<u64> {
	values.reduce(u64::saturating_add)
}

fn worth(found: &Findings, unsold: &UnsoldData) -> Worth {
	let value = |species: &str| unsold.species_value(species);
	let values = found.samples.iter().map(|sample| value(&sample.species));
	let sample_credits = sum(values.clone().flatten());
	let new = found.samples.iter();
	let new = new.filter(|sample| sample.was_logged == Some(false));
	Worth {
		credits: sum(found.credits.into_iter().chain(sample_credits)),
		sample_credits,
		possible_bonus: sum(new
			.filter_map(|sample| value(&sample.species))
			.map(|value| value.saturating_mul(4))),
		unvalued: found.unvalued
			+ u64::try_from(values.filter(Option::is_none).count()).unwrap_or(0),
	}
}

#[derive(Serialize)]
struct Counts {
	#[serde(skip_serializing_if = "is_zero")]
	honked: u64,
	#[serde(skip_serializing_if = "is_zero")]
	bodies: u64,
	#[serde(skip_serializing_if = "is_zero")]
	undiscovered: u64,
	#[serde(skip_serializing_if = "is_zero")]
	mapped: u64,
	#[serde(skip_serializing_if = "is_zero")]
	unmapped: u64,
	#[serde(skip_serializing_if = "is_zero")]
	footfalls: u64,
	#[serde(skip_serializing_if = "is_zero")]
	untrodden: u64,
	#[serde(flatten)]
	worth: Worth,
}

fn counts(found: &Findings, unsold: &UnsoldData) -> Counts {
	Counts {
		honked: found.honked,
		bodies: found.bodies,
		undiscovered: found.undiscovered,
		mapped: found.mapped,
		unmapped: found.unmapped,
		footfalls: found.footfalls,
		untrodden: found.untrodden,
		worth: worth(found, unsold),
	}
}

/// All that several stays brought.
fn total(steps: &[&Step], flown: Flown, unsold: &UnsoldData) -> Value {
	let mut found = Findings::default();
	for step in steps {
		found.add(&step.found);
	}
	let worth = worth(&found, unsold);
	let systems: BTreeSet<_> = steps.iter().map(|step| step.system).collect();
	let rate = worth
		.credits
		.filter(|_| flown.played_seconds >= LEAST_RATE_SECONDS);
	let rate = rate.map(|credits| {
		let hourly = u128::from(credits) * 3600 / u128::from(flown.played_seconds);
		u64::try_from(hourly).unwrap_or(u64::MAX)
	});
	json!({
		"systems": systems.len(),
		"jumps": flown.jumps,
		"light_years": (flown.light_years * 10.0).round() / 10.0,
		"played_seconds": flown.played_seconds,
		"honked": found.honked,
		"bodies": found.bodies,
		"undiscovered": found.undiscovered,
		"mapped": found.mapped,
		"unmapped": found.unmapped,
		"footfalls": found.footfalls,
		"untrodden": found.untrodden,
		"samples": found.samples.len(),
		"credits": worth.credits,
		"sample_credits": worth.sample_credits,
		"possible_bonus": worth.possible_bonus,
		"unvalued": worth.unvalued,
		"credits_per_hour": rate,
	})
}

/// One row for each leg, and one for the whole trip.
pub(super) fn totals(
	own: &Expedition,
	legs: &[ExpeditionLeg],
	trail: &Trail,
	unsold: &UnsoldData,
) -> (Vec<Value>, Value) {
	let rows = legs.iter().enumerate().map(|(index, leg)| {
		let steps: Vec<_> = trail
			.steps
			.iter()
			.filter(|step| step.leg == index)
			.collect();
		let mut row = total(&steps, trail.legs[index], unsold);
		row["aim"] = json!(leg.aim);
		row["minutes"] = json!(leg.minutes);
		row["started_at"] = json!(time(leg.started_at));
		let next = legs.get(index + 1).map(|next| next.started_at);
		row["ended_at"] = json!(next.or_else(|| own.ended_at()).and_then(time));
		row
	});
	let whole = trail.legs.iter().fold(Flown::default(), |sum, leg| Flown {
		jumps: sum.jumps + leg.jumps,
		light_years: sum.light_years + leg.light_years,
		played_seconds: sum.played_seconds + leg.played_seconds,
	});
	let steps: Vec<_> = trail.steps.iter().collect();
	let mut all = total(&steps, whole, unsold);
	all["sold"] = sold(own, unsold);
	(rows.collect(), all)
}

/// What the game paid for data in the trip, whenever that was collected.
fn sold(own: &Expedition, unsold: &UnsoldData) -> Value {
	let paid: Vec<_> = unsold
		.sales()
		.filter(|sale| {
			let at = sale.evidence.observed_at.as_deref();
			let at = at.and_then(|at| DateTime::parse_from_rfc3339(at).ok());
			let at = at.map(|at| at.timestamp());
			let sequence = sale.evidence.sequence;
			let mut parts = own.parts.iter().map(span);
			parts.any(|part| part.holds_record(sequence, at))
		})
		.map(|sale| sale.reported.total_earnings.or(sale.reported.value))
		.collect();
	// Only the newest sales are kept, and some of the others may be of this trip.
	let start = own.parts.first().map_or(0, |part| part.started_at);
	let latest = unsold.latest_omitted_sale();
	let is_before = latest.is_some_and(|at| at.timestamp() < start - MARGIN_SECONDS);
	json!({
		"sales": paid.len(),
		"credits": sum(paid.into_iter().flatten()),
		"may_lack_sales": unsold.omissions().sales > 0 && !is_before,
	})
}

/// What the commander would lose with the ship now, from this trip or not.
pub(super) fn at_risk(unsold: &UnsoldData) -> Value {
	let (scans, samples) = (unsold.exploration(), unsold.exobiology());
	json!({
		"credits": sum(scans.estimated_credits.into_iter().chain(samples.estimated_credits)),
		"uncertain_credits": scans.uncertain_credits,
		"systems": scans.systems,
		"samples": samples.organisms,
		"possible_bonus": samples.possible_first_logged_bonus,
		"last_death_at": unsold.last_death().and_then(|death| death.evidence.observed_at.as_ref()),
	})
}

pub(super) fn place(step: &Step) -> Value {
	json!({
		"address": step.system.to_string(),
		"name": step.name,
		"position_ly": step.position_ly,
	})
}

/// The first stay that a page lacks or has as it was before, if the page has all that the
/// journal said up to a record. A sale can give a value to every sample before it.
fn first_new(trail: &Trail, unsold: &UnsoldData, known: u64) -> usize {
	let has_sold = |sequence| {
		let mut sales = unsold.sales();
		sales.any(|sale| sale.evidence.sequence > sequence)
	};
	if trail.through.is_none_or(|through| through < known) || has_sold(known) {
		return 0;
	}
	let first = trail.steps.iter().position(|step| step.through > known);
	first.unwrap_or(trail.steps.len())
}

/// The stays, the oldest first, or only what is new since a record. What is none or zero
/// is left out.
pub(super) fn steps(
	own: &Expedition,
	trail: &Trail,
	unsold: &UnsoldData,
	known: Option<u64>,
) -> Value {
	let omitted = trail.steps.len().saturating_sub(MOST_STEPS);
	let first = known.map_or(0, |known| first_new(trail, unsold, known));
	let first = first.max(omitted);
	let steps = trail.steps[first..].iter().map(|step| {
		let mut row = json!(counts(&step.found, unsold));
		row["address"] = json!(step.system.to_string());
		row["leg"] = json!(step.leg);
		row["by"] = json!(if step.jumped {
			"jump"
		} else if step.arrived {
			"other"
		} else {
			"began"
		});
		let mut add = |key: &str, value: Value| {
			if !value.is_null() {
				row[key] = value;
			}
		};
		add("name", json!(step.name));
		add("position_ly", json!(step.position_ly));
		add("arrived_at", json!(step.arrived_at.and_then(time)));
		add("body_count", json!(step.body_count));
		if !step.found.samples.is_empty() {
			let samples = step.found.samples.iter();
			row["samples"] = samples
				.map(|sample| {
					json!({
						"name": sample.name.as_ref().unwrap_or(&sample.species),
						"credits": unsold.species_value(&sample.species),
						"was_logged": sample.was_logged,
					})
				})
				.collect();
		}
		row
	});
	json!({
		"schema_version": 1,
		"expedition": own.id,
		"through": trail.through.map(|sequence| sequence.to_string()),
		"omitted": omitted,
		"first": first,
		"steps": steps.collect::<Vec<_>>(),
	})
}
