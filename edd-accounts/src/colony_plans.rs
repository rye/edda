//! Plans for colonies. Nobody else sees them, administrators included.
//!
//! `docs/COLONY-PLANNER.md` describes a plan. The dashboard knows which buildings and goals there
//! are. This checks the version, the shape and every limit, so that nothing else is kept.
use crate::{
	database::colony_plans::ColonyPlan,
	failure::Failure,
	permission::{Operation, Resource},
	service::{Accounts, Session},
	text::{is_id, is_line, is_lines},
};
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

/// How many colony plans one account can have.
pub const MOST_COLONY_PLANS: usize = 100;
/// How large a colony plan can be as JSON, in bytes: 128 KiB.
pub const MOST_PLAN_BYTES: usize = 128 << 10;
const VERSION: u32 = 1;
const MOST_STEPS: usize = 200;
const MOST_BODIES: usize = 250;
const MOST_SITES: u32 = 50;
const MOST_POINTS: u32 = 1000;
const MAX_NAME: usize = 80;
const MAX_NOTES: usize = 4000;
const MAX_ID: usize = 40;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
	version: u32,
	id: String,
	system: System,
	goal: Option<String>,
	notes: String,
	reserve: Option<Reserve>,
	points: Points,
	bodies: Vec<BodyNote>,
	steps: Vec<Step>,
	created_at: String,
	updated_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct System {
	address: String,
	name: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reserve {
	Depleted,
	Low,
	Common,
	Major,
	Pristine,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Points {
	two: u32,
	three: u32,
}

/// What the player read in the game about a body.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BodyNote {
	id: u16,
	#[serde(skip_serializing_if = "Option::is_none")]
	orbit: Option<u32>,
	#[serde(skip_serializing_if = "Option::is_none")]
	surface: Option<u32>,
	#[serde(skip_serializing_if = "Option::is_none")]
	biological: Option<bool>,
	#[serde(skip_serializing_if = "Option::is_none")]
	geological: Option<bool>,
	#[serde(skip_serializing_if = "Option::is_none")]
	locked: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
	id: String,
	building: String,
	body: Option<u16>,
	name: String,
	layout: Option<String>,
	state: State,
	market: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
	Planned,
	Building,
	Built,
}

/// A colony plan to keep, for [`Accounts::save_colony_plan`], as the browser sends it in
/// JSON.
///
/// The object has four fields:
///
/// - `account` is the ID of the account.
/// - `plan` is the whole plan. The file `docs/COLONY-PLANNER.md` in the repository
///   describes it.
/// - `revision` is a new UUID that the page makes up for each change. If the answer gets
///   lost, the page can send the same change again.
/// - `was` is the revision that the page started from. It is `null` for a new plan.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColonyPlanChange {
	/// Whose it is to be. Another tab may have signed in as somebody else meanwhile.
	account: Uuid,
	/// The revision that this one is based on. None for a new plan.
	was: Option<Uuid>,
	/// A new one for each change, made up by the page. So it knows its own changes again, even
	/// if the answer to one was lost.
	revision: Uuid,
	plan: Plan,
}

/// A colony plan to remove, for [`Accounts::remove_colony_plan`], as the browser sends it
/// in JSON.
///
/// The object has the ID of the `account`, the `id` of the plan, and in `was` the
/// revision that the page shows.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColonyPlanRemoval {
	/// Whose it is, as for [`ColonyPlanChange`].
	account: Uuid,
	id: String,
	was: Uuid,
}

/// Whether a change to a colony plan was made.
///
/// A plan that was changed elsewhere is not a [`Failure`], because the page needs the
/// stored plan to show both to the user.
#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
	/// The change is stored now, or it was already. For a removal: the plan is gone.
	Yes,
	/// Nothing changed, because the plan is no longer the one that the change started
	/// from.
	///
	/// It has the plan that is stored now. `None` means that there is none any more.
	ChangedElsewhere(Option<ColonyPlan>),
}

/// The length as JavaScript counts it, so that the page and the server refuse the same.
fn fits(text: &str, most: usize) -> bool {
	text.encode_utf16().count() <= most
}

fn is_plan_id(id: &str) -> bool {
	(1..=MAX_ID).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The ID of a system or station.
fn is_game_id(id: &str) -> bool {
	id != "0" && is_id::<u64>(id)
}

/// A word of the dashboard, such as `civilian_outpost`.
fn is_word(word: &str) -> bool {
	(1..=MAX_ID).contains(&word.len())
		&& word
			.bytes()
			.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// As JavaScript writes it: `2026-12-27T13:05:00.250Z`.
fn is_time(text: &str) -> bool {
	const FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.3fZ";
	NaiveDateTime::parse_from_str(text, FORMAT)
		.is_ok_and(|time| time.format(FORMAT).to_string() == text)
}

fn are_unique<T: Eq + std::hash::Hash>(all: impl IntoIterator<Item = T>) -> bool {
	let mut seen = HashSet::new();
	all.into_iter().all(|one| seen.insert(one))
}

impl BodyNote {
	fn is_valid(&self) -> bool {
		let mut sites = self.orbit.iter().chain(&self.surface);
		let facts = [self.biological, self.geological, self.locked];
		let says_something = self.orbit.or(self.surface).is_some() || facts != [None; 3];
		says_something && sites.all(|sites| *sites <= MOST_SITES)
	}
}

impl Step {
	fn is_valid(&self) -> bool {
		is_plan_id(&self.id)
			&& is_word(&self.building)
			&& is_line(&self.name)
			&& fits(&self.name, MAX_NAME)
			&& self
				.layout
				.as_ref()
				.is_none_or(|layout| is_line(layout) && (1..=MAX_ID).contains(&layout.len()))
			&& self.market.as_deref().is_none_or(is_game_id)
	}
}

impl Plan {
	/// The plan as it is kept.
	fn checked(&self) -> Result<serde_json::Value, Failure> {
		let Self { system, points, .. } = self;
		let is_valid = self.version == VERSION
			&& is_plan_id(&self.id)
			&& is_game_id(&system.address)
			&& is_line(&system.name)
			&& fits(&system.name, MAX_NAME)
			&& !system.name.trim().is_empty()
			&& self.goal.as_deref().is_none_or(is_word)
			&& is_lines(&self.notes)
			&& fits(&self.notes, MAX_NOTES)
			&& points.two <= MOST_POINTS
			&& points.three <= MOST_POINTS
			&& self.bodies.len() <= MOST_BODIES
			&& self.bodies.iter().all(BodyNote::is_valid)
			&& are_unique(self.bodies.iter().map(|body| body.id))
			&& self.steps.len() <= MOST_STEPS
			&& self.steps.iter().all(Step::is_valid)
			&& are_unique(self.steps.iter().map(|step| &step.id))
			&& are_unique(self.steps.iter().filter_map(|step| step.market.as_ref()))
			&& is_time(&self.created_at)
			&& is_time(&self.updated_at);
		let bytes = serde_json::to_vec(self).map_err(|_never| Failure::Invalid)?;
		if !is_valid || bytes.len() > MOST_PLAN_BYTES {
			return Err(Failure::Invalid);
		}
		serde_json::to_value(self).map_err(|_never| Failure::Invalid)
	}
}

/// Another tab may have signed in as somebody else since the page was loaded.
fn is_own(session: &Session, named: Uuid) -> Result<(), Failure> {
	session
		.can(Operation::Change, Resource::ColonyPlans(named))
		.then_some(())
		.ok_or(Failure::OtherAccount)
}

impl Accounts {
	/// The colony plans of the user, the last changed first.
	///
	/// The order follows the times in the plans, which come from the browser.
	///
	/// # Errors
	/// Returns [`Failure::Unavailable`] if the database is unavailable.
	pub async fn colony_plans(&self, session: &Session) -> Result<Vec<ColonyPlan>, Failure> {
		self.database().colony_plans(session.account()).await
	}

	/// Keeps a new or a changed colony plan.
	///
	/// It changes nothing if another device or tab has changed the plan since. Then it
	/// returns [`Saved::ChangedElsewhere`].
	///
	/// # Errors
	/// Returns an error and changes nothing, for example [`Failure::Invalid`] if the plan
	/// is invalid, [`Failure::TooManyColonyPlans`] if there would be too many, and
	/// [`Failure::OtherAccount`] if the request names another account.
	pub async fn save_colony_plan(
		&self,
		session: &Session,
		change: ColonyPlanChange,
	) -> Result<Saved, Failure> {
		is_own(session, change.account)?;
		let content = change.plan.checked()?;
		let (id, was, revision) = (&change.plan.id, change.was, change.revision);
		self.database()
			.save_colony_plan(change.account, id, was, revision, content)
			.await
	}

	/// Removes a colony plan, unless another device or tab has changed it.
	///
	/// # Errors
	/// Returns an error and changes nothing, for example [`Failure::Invalid`] if the ID
	/// can't be that of a plan, and [`Failure::OtherAccount`] if the request names
	/// another account.
	pub async fn remove_colony_plan(
		&self,
		session: &Session,
		removal: ColonyPlanRemoval,
	) -> Result<Saved, Failure> {
		is_own(session, removal.account)?;
		if !is_plan_id(&removal.id) {
			return Err(Failure::Invalid);
		}
		self.database()
			.remove_colony_plan(removal.account, &removal.id, removal.was)
			.await
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::{Value, json};

	fn step(id: usize) -> Value {
		json!({
			"id": format!("step-{id}"), "building": "civilian_outpost", "body": 5, "name": "",
			"layout": null, "state": "planned", "market": null,
		})
	}

	fn plan(change: &Value) -> Value {
		let mut plan = json!({
			"version": 1, "id": "one", "system": {"address": "18446744073709551615", "name": "Test"},
			"goal": "steel", "notes": "Two\nlines", "reserve": "pristine",
			"points": {"two": 0, "three": 1000}, "bodies": [{"id": 5, "orbit": 50, "locked": false}],
			"steps": [step(1)],
			"created_at": "2026-02-28T23:59:59.999Z", "updated_at": "2026-12-27T13:05:00.250Z",
		});
		let fields = plan.as_object_mut().unwrap();
		fields.extend(change.as_object().unwrap().clone());
		plan
	}

	fn checked(plan: Value) -> Result<Value, Failure> {
		serde_json::from_value::<Plan>(plan)
			.map_err(|_invalid| Failure::Invalid)?
			.checked()
	}

	#[test]
	fn a_plan_is_kept_exactly_as_it_was_sent() {
		let sent = plan(&json!({}));
		assert_eq!(checked(sent.clone()).unwrap(), sent);
		let empty = plan(&json!({"goal": null, "reserve": null, "bodies": [], "steps": []}));
		assert_eq!(checked(empty.clone()).unwrap(), empty);
	}

	#[test]
	fn anything_else_is_refused() {
		let with = |field: &str, value: Value| {
			let mut step = step(1);
			step[field] = value;
			json!({"steps": [step]})
		};
		for wrong in [
			json!({"version": 2}),
			json!({"more": 1}),
			json!({"id": "../x"}),
			json!({"id": "x".repeat(41)}),
			json!({"system": {"address": "0", "name": "Test"}}),
			json!({"system": {"address": "18446744073709551616", "name": "Test"}}),
			json!({"system": {"address": "1", "name": " "}}),
			json!({"system": {"address": "1", "name": "x".repeat(81)}}),
			json!({"goal": "Steel; more"}),
			json!({"notes": "a\u{0}b"}),
			json!({"notes": "x".repeat(4001)}),
			// Four thousand for JavaScript are half as many of these.
			json!({"notes": "🚀".repeat(2001)}),
			json!({"reserve": "endless"}),
			json!({"points": {"two": 1001, "three": 0}}),
			json!({"points": {"two": -1, "three": 0}}),
			json!({"bodies": [{"id": 5}]}),
			json!({"bodies": [{"id": 5, "orbit": 51}]}),
			json!({"bodies": [{"id": 65_536, "orbit": 1}]}),
			json!({"bodies": [{"id": 5, "orbit": 1}, {"id": 5, "orbit": 2}]}),
			json!({"bodies": (0..251).map(|id| json!({"id": id, "orbit": 1})).collect::<Vec<_>>()}),
			json!({"steps": [step(1), step(1)]}),
			json!({"steps": (0..201).map(step).collect::<Vec<_>>()}),
			with("building", json!("")),
			with("name", json!("two\nlines")),
			with("name", json!("x".repeat(81))),
			with("layout", json!("\u{7}")),
			with("state", json!("gone")),
			with("market", json!("01")),
			with("body", json!(-1)),
			json!({"created_at": "1"}),
			json!({"created_at": "2026-02-30T00:00:00.000Z"}),
			json!({"updated_at": "2026-12-27T13:05:00Z"}),
		] {
			let refused = checked(plan(&wrong)).err();
			assert_eq!(refused, Some(Failure::Invalid), "{wrong}");
		}
		// Half of a character is no text at all in Rust.
		serde_json::from_str::<Value>(r#""\ud83d""#).unwrap_err();
	}

	#[test]
	fn a_plan_that_is_full_in_every_way_fits() {
		let steps: Vec<_> = (0..200)
			.map(|id| {
				json!({
					"id": format!("{id:a>40}"), "building": "scientific_surface_outpost", "body": 65_535,
					"name": "界".repeat(80), "layout": "x".repeat(40), "state": "building",
					"market": (u64::MAX - id).to_string(),
				})
			})
			.collect();
		let bodies: Vec<_> = (0..250)
			.map(|id| {
				json!({
					"id": 65_535 - id, "orbit": 50, "surface": 50, "biological": false,
					"geological": false, "locked": false,
				})
			})
			.collect();
		let full = json!({
			"id": "a".repeat(40), "system": {"address": u64::MAX.to_string(), "name": "界".repeat(80)},
			"notes": "界".repeat(4000), "steps": steps, "bodies": bodies,
			"points": {"two": 1000, "three": 1000},
		});
		checked(plan(&full)).unwrap();
	}
}
