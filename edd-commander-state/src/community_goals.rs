//! The community goals that the commander joined, how far they are, and what became of
//! them.
//!
//! [`CommunityGoals`] reads this from four kinds of events:
//!
//! - `CommunityGoal` is a *list* of every goal that the commander is subscribed to, with
//!   its numbers.
//! - `CommunityGoalJoin`, `CommunityGoalDiscard` and `CommunityGoalReward` change one
//!   goal between two lists.
//!
//! The numbers of a goal are as old as its [list](Goal::listed), because other players
//! keep contributing. A goal that was just joined has none until the next list.
//!
//! A goal is *joined* until a discard or a reward ends it, or a later list leaves it out.
//! In the last case the journal does not say why: see [`Status::NotListed`] and
//! [`Row::end_may_be_missed`]. A later list that has the goal, or a join, reopens it,
//! except after a reward.
//!
//! A [commander reset](crate#when-another-commander-begins) clears everything. An event
//! that only names another commander, such as `LoadGame`, does not: this assumes one
//! commander per journal.
//!
//! # Example
//!
//! ```
//! use edd_commander_state::community_goals::CommunityGoals;
//! use serde_json::json;
//!
//! let mut goals = CommunityGoals::default();
//! goals.apply(
//!     &json!({"event": "CommunityGoal", "CurrentGoals": [{
//!         "CGID": 1, "Title": "Synthetic goal", "SystemName": "Alpha",
//!         "Expiry": "3311-01-08T00:00:00Z", "PlayerContribution": 0,
//!         "PlayerPercentileBand": 100,
//!     }]}),
//!     1,
//! );
//!
//! let now = "3311-01-01T00:00:00Z".parse()?;
//! let joined = goals.joined(now);
//! assert_eq!(joined[0].past_deadline, Some(false));
//! assert_eq!(joined[0].goal.player_contribution, Some(0));
//! // The list has no tier yet.
//! assert_eq!(joined[0].goal.tier_reached, None);
//! # Ok::<(), chrono::ParseError>(())
//! ```
#[cfg(test)]
mod tests;

use crate::Source;
use crate::event::starts_over;
use crate::fields::{credits, decimal};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// How much [`CommunityGoals`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Joined goals, and goals in one list. A longer list is refused as a whole, and so
	/// is a join beyond the limit.
	pub joined: usize,
	/// Ended goals kept. The one that ended first is dropped.
	pub ended: usize,
	/// Bytes in one text field. A longer text is unreadable.
	pub text: usize,
}

/// The limits of [`CommunityGoals::default`], which [`Commander`](crate::Commander) uses:
/// 16 joined and 32 ended goals, and 256 bytes for a text.
pub const LIMITS: Limits = Limits {
	joined: 16,
	ended: 32,
	text: 256,
};

/// The longest RFC 3339 time that is read.
const MAX_TIME: usize = 64;

/// What a limit or an unusable record kept out, since the last [commander
/// reset](crate#when-another-commander-begins).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events that were refused: malformed, too long, a join beyond the limit, or a join
	/// after the reward. They changed no goal.
	///
	/// An event with a single unusable detail is not refused: see
	/// [`Goal::unreadable_fields`].
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
	/// Ended goals that were dropped to make room.
	pub ended_dropped: u64,
}

/// What became of a goal, as far as the journal says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
	/// Joined, or in the latest list, and not rewarded.
	Joined,
	/// The commander left it: `CommunityGoalDiscard`.
	Discarded,
	/// A reward was paid: `CommunityGoalReward`. This is final.
	Rewarded,
	/// A later list left it out. The journal doesn't say why: the goal may have
	/// ended, or the commander left it without a captured discard.
	NotListed,
}

/// The top tier of a goal, in the game's words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TopTier {
	/// Its name, such as `Tier 5`. `None` if the list does not state it.
	pub name: Option<String>,
	/// The bonus for it. The game writes this one as text, which can be empty.
	pub bonus: Option<String>,
}

/// One community goal. `None` is unknown, never zero.
///
/// A list gives the fields from `title` to `top_tier`. The other events only have the
/// title and the system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Goal {
	/// The game's ID for the goal (`CGID`). Text in JSON.
	#[serde(serialize_with = "decimal")]
	pub cgid: u64,
	/// Whether it is joined, or how it ended.
	pub status: Status,
	/// The title, in the language of the game.
	pub title: Option<String>,
	/// The name of the system where it takes place.
	pub system: Option<String>,
	/// The name of the station where it takes place.
	pub market: Option<String>,
	/// The deadline (`Expiry`), as the RFC 3339 text that the game wrote.
	pub expiry: Option<String>,
	#[serde(skip)]
	deadline: Option<DateTime<Utc>>,
	/// Whether the game says that the goal is complete.
	pub is_complete: Option<bool>,
	/// What all players contributed together, in the unit of the goal.
	pub current_total: Option<u64>,
	/// What the commander contributed, in the same unit.
	pub player_contribution: Option<u64>,
	/// How many players contributed.
	pub contributors: Option<u64>,
	/// The commander's place among the contributors: 25 means that they are among the
	/// best 25 percent.
	pub percentile_band: Option<u64>,
	/// How many players the top rank has. Only in goals where that number is fixed.
	pub top_rank_size: Option<u64>,
	/// Whether the commander is in the top rank. Only in the same goals.
	pub player_in_top_rank: Option<bool>,
	/// The tier that the goal has reached, such as `Tier 1`. A list leaves it out until
	/// the first one is reached.
	pub tier_reached: Option<String>,
	/// The bonus reached, in credits. Reported with `TierReached`.
	pub bonus: Option<u64>,
	/// The highest tier that the goal can reach.
	pub top_tier: Option<TopTier>,
	/// The list that gave the numbers above. They are as old as it is. `None` if no list
	/// had the goal since it was joined.
	pub listed: Option<Source>,
	/// The latest `CommunityGoalJoin`. `None` if none was captured.
	pub joined: Option<Source>,
	/// The discard, reward or list that ended it. `None` while it is joined.
	pub ended: Option<Source>,
	/// The latest reward paid, in credits. `None` if no payment was captured.
	pub reward: Option<u64>,
	/// Game field names whose value was there but unusable. They are `None`.
	pub unreadable_fields: Vec<&'static str>,
}

/// A goal with its deadline compared with a clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Row<'a> {
	/// What is known of it. In JSON its fields stand beside the others.
	#[serde(flatten)]
	pub goal: &'a Goal,
	/// Whether the deadline had passed at the time that the caller gave. `None` when it
	/// is unknown.
	pub past_deadline: Option<bool>,
	/// Whether the goal's discard or reward may have been missed.
	///
	/// Only for [`Status::NotListed`], if a record could not be read or used after the
	/// goal was last listed or joined. A later list does not end this: it says that the
	/// goal is gone, but not how it ended.
	pub end_may_be_missed: bool,
}

/// The community goals of one commander, as the events applied so far say.
///
/// [`Commander::community_goals`](crate::Commander::community_goals) gives the one that a
/// [`Journal`](crate::Journal) maintains.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommunityGoals {
	limits: Limits,
	goals: BTreeMap<u64, Goal>,
	/// The latest list.
	listed: Option<Source>,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Default for CommunityGoals {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

/// Reads the fields of one object. An unusable value is `None` and named.
struct Fields<'a> {
	object: &'a Map<String, Value>,
	text: usize,
	unreadable: Vec<&'static str>,
}

impl<'a> Fields<'a> {
	fn new(object: &'a Map<String, Value>, text: usize) -> Self {
		Self {
			object,
			text,
			unreadable: Vec::new(),
		}
	}

	/// `None` for a missing or null field, and for an unusable one, which is
	/// named.
	fn read<T>(&mut self, key: &'static str, read: impl Fn(&Value) -> Option<T>) -> Option<T> {
		let value = self.object.get(key).filter(|value| !value.is_null())?;
		let read = read(value);
		if read.is_none() {
			self.unreadable.push(key);
		}
		read
	}

	fn text(&mut self, key: &'static str) -> Option<String> {
		let limit = self.text;
		self.read(key, |value| {
			value
				.as_str()
				.filter(|text| text.len() <= limit)
				.map(str::to_owned)
		})
	}

	fn whole(&mut self, key: &'static str) -> Option<u64> {
		self.read(key, credits)
	}

	fn flag(&mut self, key: &'static str) -> Option<bool> {
		self.read(key, Value::as_bool)
	}

	fn time(&mut self, key: &'static str) -> Option<(String, DateTime<Utc>)> {
		self.read(key, |value| {
			let text = value.as_str().filter(|text| text.len() <= MAX_TIME)?;
			let time = DateTime::parse_from_rfc3339(text).ok()?;
			Some((text.to_owned(), time.with_timezone(&Utc)))
		})
	}

	fn top_tier(&mut self) -> Option<TopTier> {
		let limit = self.text;
		self.read("TopTier", |value| {
			let object = value.as_object()?;
			let mut tier = Fields::new(object, limit);
			let read = TopTier {
				name: tier.text("Name"),
				bonus: tier.text("Bonus"),
			};
			tier.unreadable.is_empty().then_some(read)
		})
	}
}

/// The `CGID` of a goal, which every event here needs.
fn cgid(object: &Map<String, Value>) -> Option<u64> {
	object.get("CGID")?.as_u64()
}

impl CommunityGoals {
	/// Knows nothing yet, and keeps no more than the limits. [`CommunityGoals::default`]
	/// uses [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			goals: BTreeMap::new(),
			listed: None,
			missed: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	///
	/// `sequence` is the [number of its record](crate#records-and-their-order). Apply the
	/// events in that order, which is not checked. An event that is read here but can't
	/// be used is counted in [`Omissions::invalid_events`]. One without an `event` name
	/// counts as an [unreadable line](Self::unreadable_line).
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		let source = || Source::new(kind, event, sequence);
		let applied = match kind {
			"CommunityGoal" => self.list(event, source()),
			"CommunityGoalJoin" => self.join(event, source()),
			"CommunityGoalDiscard" => self.end(event, source(), Status::Discarded),
			"CommunityGoalReward" => self.end(event, source(), Status::Rewarded),
			// Another commander has other goals.
			kind if starts_over(kind) => {
				*self = Self::with_limits(self.limits);
				Some(())
			}
			_ => return,
		};
		if applied.is_none() {
			self.omissions.invalid_events += 1;
			self.missed = Some(sequence);
		}
	}

	/// Counts a journal line that holds no readable event.
	///
	/// It may have been any of the events read here. So
	/// [`CommunityGoals::may_be_outdated`] is true until the next list.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	fn joined_count(&self) -> usize {
		self.goals
			.values()
			.filter(|goal| goal.status == Status::Joined)
			.count()
	}

	/// Replaces the numbers of every listed goal. A joined goal that the list
	/// leaves out is no longer listed.
	fn list(&mut self, event: &Value, source: Source) -> Option<()> {
		let current = event.get("CurrentGoals")?.as_array()?;
		if current.len() > self.limits.joined {
			return None;
		}
		let mut listed = BTreeMap::new();
		for entry in current {
			let object = entry.as_object()?;
			let id = cgid(object)?;
			let mut fields = Fields::new(object, self.limits.text);
			let (expiry, deadline) = fields.time("Expiry").unzip();
			let goal = Goal {
				cgid: id,
				status: Status::Joined,
				title: fields.text("Title"),
				system: fields.text("SystemName"),
				market: fields.text("MarketName"),
				expiry,
				deadline,
				is_complete: fields.flag("IsComplete"),
				current_total: fields.whole("CurrentTotal"),
				player_contribution: fields.whole("PlayerContribution"),
				contributors: fields.whole("NumContributors"),
				percentile_band: fields.whole("PlayerPercentileBand"),
				top_rank_size: fields.whole("TopRankSize"),
				player_in_top_rank: fields.flag("PlayerInTopRank"),
				tier_reached: fields.text("TierReached"),
				bonus: fields.whole("Bonus"),
				top_tier: fields.top_tier(),
				listed: Some(source.clone()),
				joined: None,
				ended: None,
				reward: None,
				unreadable_fields: fields.unreadable,
			};
			// The same goal twice is no list of goals.
			if listed.insert(id, goal).is_some() {
				return None;
			}
		}
		for goal in self.goals.values_mut() {
			if goal.status == Status::Joined && !listed.contains_key(&goal.cgid) {
				goal.status = Status::NotListed;
				goal.ended = Some(source.clone());
			}
		}
		for (id, mut goal) in listed {
			if !goal.unreadable_fields.is_empty() {
				self.missed = Some(source.evidence.sequence);
			}
			if let Some(old) = self.goals.remove(&id) {
				goal.joined = old.joined;
				goal.reward = old.reward;
				// A reward ends a goal for good; the list only has later numbers.
				if old.status == Status::Rewarded {
					goal.status = Status::Rewarded;
					goal.ended = old.ended;
				}
				if !goal.unreadable_fields.contains(&"Title") {
					goal.title = goal.title.or(old.title);
				}
				if !goal.unreadable_fields.contains(&"SystemName") {
					goal.system = goal.system.or(old.system);
				}
			}
			self.goals.insert(id, goal);
		}
		self.listed = Some(source);
		self.trim();
		Some(())
	}

	/// Adds or reopens one goal. Its numbers are unknown until the next list.
	fn join(&mut self, event: &Value, source: Source) -> Option<()> {
		let object = event.as_object()?;
		let id = cgid(object)?;
		let previous = self.goals.get(&id).map(|goal| goal.status);
		if previous == Some(Status::Rewarded) {
			// A conflicting join cannot undo a recorded payout.
			return None;
		}
		if previous != Some(Status::Joined) && self.joined_count() == self.limits.joined {
			return None;
		}
		// A fresh subscription has no contribution or tier statement yet.
		let old = self.goals.remove(&id);
		let goal = self.goal(object, id, source.evidence.sequence);
		if let Some(old) = old {
			goal.title = goal.title.take().or(old.title);
			goal.system = goal.system.take().or(old.system);
		}
		goal.joined = Some(source);
		Some(())
	}

	/// Ends one goal and keeps its last numbers.
	fn end(&mut self, event: &Value, source: Source, status: Status) -> Option<()> {
		let object = event.as_object()?;
		let id = cgid(object)?;
		let reward = if status == Status::Rewarded {
			Some(credits(object.get("Reward")?)?)
		} else {
			None
		};
		let goal = self.goal(object, id, source.evidence.sequence);
		// A discard after a reward changes nothing that was paid.
		if goal.status != Status::Rewarded || status == Status::Rewarded {
			goal.status = status;
			goal.ended = Some(source);
		}
		if reward.is_some() {
			goal.reward = reward;
		}
		self.trim();
		Some(())
	}

	/// Read the identifying fields shared by join, discard and reward events.
	fn goal(&mut self, object: &Map<String, Value>, id: u64, sequence: u64) -> &mut Goal {
		let mut fields = Fields::new(object, self.limits.text);
		let title = fields.text("Name");
		let system = fields.text("System");
		if !fields.unreadable.is_empty() {
			self.missed = Some(sequence);
		}
		let goal = self.goals.entry(id).or_insert_with(|| Goal::unknown(id));
		goal.title = goal.title.take().or(title);
		goal.system = goal.system.take().or(system);
		for field in fields.unreadable {
			if !goal.unreadable_fields.contains(&field) {
				goal.unreadable_fields.push(field);
			}
		}
		goal
	}

	/// Drops the ended goals that ended first, beyond the bound.
	fn trim(&mut self) {
		let mut ended: Vec<(u64, u64)> = self
			.goals
			.values()
			.filter(|goal| goal.status != Status::Joined)
			.map(|goal| (goal.ended_sequence(), goal.cgid))
			.collect();
		if ended.len() <= self.limits.ended {
			return;
		}
		ended.sort_unstable();
		let excess = ended.len() - self.limits.ended;
		for (_, id) in &ended[..excess] {
			self.goals.remove(id);
		}
		self.omissions.ended_dropped += u64::try_from(excess).unwrap_or(u64::MAX);
	}

	/// Joined goals by deadline, soonest first. Goals without a known deadline come last.
	///
	/// `now` decides [`Row::past_deadline`]. A goal stays joined after its deadline until
	/// an event ends it or a list leaves it out.
	#[must_use]
	pub fn joined(&self, now: DateTime<Utc>) -> Vec<Row<'_>> {
		let mut rows: Vec<&Goal> = self
			.goals
			.values()
			.filter(|goal| goal.status == Status::Joined)
			.collect();
		rows.sort_by_key(|goal| (goal.deadline.is_none(), goal.deadline, goal.cgid));
		rows.into_iter()
			.map(|goal| goal.row(now, self.missed))
			.collect()
	}

	/// Ended goals, the one that ended last first. `now` decides [`Row::past_deadline`].
	#[must_use]
	pub fn ended(&self, now: DateTime<Utc>) -> Vec<Row<'_>> {
		let mut rows: Vec<&Goal> = self
			.goals
			.values()
			.filter(|goal| goal.status != Status::Joined)
			.collect();
		rows.sort_by_key(|goal| (std::cmp::Reverse(goal.ended_sequence()), goal.cgid));
		rows.into_iter()
			.map(|goal| goal.row(now, self.missed))
			.collect()
	}

	/// The latest list, which had all goals that the commander was subscribed to. `None`
	/// if there was none.
	#[must_use]
	pub fn last_list(&self) -> Option<&Source> {
		self.listed.as_ref()
	}

	/// Whether a goal may be missing or wrong.
	///
	/// That is so if there is no list, or if a record could not be read or used, or had
	/// an unusable detail, since the latest one. This is only about the records applied
	/// so far. The caller has to know whether there are later ones.
	#[must_use]
	pub fn may_be_outdated(&self) -> bool {
		self.listed
			.as_ref()
			.is_none_or(|listed| self.missed >= Some(listed.evidence.sequence))
	}

	/// The limits that it was made with.
	#[must_use]
	pub fn limits(&self) -> Limits {
		self.limits
	}

	/// What was left out or could not be read.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

impl Goal {
	fn unknown(cgid: u64) -> Self {
		Self {
			cgid,
			status: Status::Joined,
			title: None,
			system: None,
			market: None,
			expiry: None,
			deadline: None,
			is_complete: None,
			current_total: None,
			player_contribution: None,
			contributors: None,
			percentile_band: None,
			top_rank_size: None,
			player_in_top_rank: None,
			tier_reached: None,
			bonus: None,
			top_tier: None,
			listed: None,
			joined: None,
			ended: None,
			reward: None,
			unreadable_fields: Vec::new(),
		}
	}

	fn ended_sequence(&self) -> u64 {
		self.ended
			.as_ref()
			.map_or(0, |source| source.evidence.sequence)
	}

	fn row(&self, now: DateTime<Utc>, missed: Option<u64>) -> Row<'_> {
		let last_seen = self
			.listed
			.iter()
			.chain(&self.joined)
			.map(|source| source.evidence.sequence)
			.max();
		Row {
			goal: self,
			end_may_be_missed: self.status == Status::NotListed && missed > last_seen,
			past_deadline: self.deadline.map(|deadline| deadline <= now),
		}
	}
}
