//! Missions that are open, what each one needs, and how recent ones ended.
//!
//! [`Missions`] reads this from the events of one journal. At a game start, the event
//! `Missions` lists all open missions, but with little more than a name and the time
//! left. The details come from `MissionAccepted`. Between two lists, single events add,
//! change and end missions.
//!
//! # Terms
//!
//! - A mission is *open* until an event ends it, or a list leaves it out or has it as
//!   failed. Passing its deadline does not end it, because the game can keep it in the
//!   list and write the ending later. So an open mission can be
//!   [expired](OpenMission::expired).
//! - An [`EndedMission`] has an [`Outcome`]. If no event said how it ended, the outcome
//!   is worked out from the list that no longer has it.
//! - *Offered* is the reward that a mission promises, and *paid* the one that its ending
//!   event states.
//!
//! Whether a mission is expired depends on the time that the caller passes, usually from
//! the server's clock. The deadlines are by the game's clock.
//!
//! A [commander reset](crate#when-another-commander-begins) clears everything. An event
//! that only names another commander, such as `LoadGame`, does not: this assumes one
//! commander per journal.
//!
//! The journal does not count kills. Progress is known only for cargo that goes through a
//! mission depot.
//!
//! # Example
//!
//! ```
//! use edd_commander_state::missions::Missions;
//! use serde_json::json;
//!
//! let mut missions = Missions::default();
//! missions.apply(
//!     &json!({"event": "MissionAccepted", "MissionID": 7, "Name": "Mission_Courier",
//!         "LocalisedName": "Carry some data", "DestinationSystem": "Alpha",
//!         "Expiry": "3311-01-02T00:00:00Z", "Reward": 50_000}),
//!     1,
//! );
//!
//! let now = "3311-01-01T00:00:00Z".parse()?;
//! let open = missions.open(now);
//! assert_eq!(open[0].mission.reward, Some(50_000));
//! assert_eq!(open[0].expired, Some(false));
//! assert_eq!(missions.offered(now).credits, Some(50_000));
//! // There may be older missions: no full list was read yet.
//! assert!(missions.may_be_outdated());
//! # Ok::<(), chrono::ParseError>(())
//! ```
mod rows;
#[cfg(test)]
mod tests;

use crate::Source;
use crate::event::starts_over;
use crate::fields::{credits, label};
use chrono::{DateTime, Utc};
pub use rows::{
	Cargo, Destination, EndedMission, ListedAs, Mission, OpenMission, Outcome, Passengers,
	Progress, Redirect, Target,
};
use rows::{expiry, short_name};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

/// How many missions [`Missions`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Open missions. A list with more missions is refused as a whole. A further mission
	/// that another event names is left out, see [`Missions::truncated`].
	pub open: usize,
	/// Ended missions. The one that ended first is dropped for a new one.
	pub ended: usize,
}

/// The limits of [`Missions::default`], which [`Commander`](crate::Commander) uses: 256
/// open and 256 ended missions.
pub const LIMITS: Limits = Limits {
	open: 256,
	ended: 256,
};

/// What a limit or an unusable record kept out, since the last [commander
/// reset](crate#when-another-commander-begins).
///
/// The counts stay when a later list settles what was missed.
/// [`Missions::may_be_outdated`] says whether something is in doubt now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// How often an event named an open mission that did not fit. The same one can count
	/// several times.
	pub open_missions: u64,
	/// Ended missions that were dropped to make room.
	pub older_ended_missions: u64,
	/// Events of a kind that is read here, but malformed or with too long a list. They
	/// changed no mission.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// What the open missions that have not expired offer. See [`Missions::offered`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Offered {
	/// The stated rewards together, in credits. `None` when no mission states one.
	pub credits: Option<u64>,
	/// Missions that `credits` leaves out: they pay no credits, or their details are not
	/// known.
	pub missions_without_stated_reward: usize,
}

/// The missions of one commander, as the events applied so far say.
///
/// See the [module documentation](self) for the terms.
/// [`Commander::missions`](crate::Commander::missions) gives the one that a
/// [`Journal`](crate::Journal) maintains.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missions {
	limits: Limits,
	open: BTreeMap<u64, Mission>,
	/// The latest one last.
	ended: VecDeque<EndedMission>,
	listed: Option<Source>,
	/// The latest record that may have held a fact which is missing here.
	missed: Option<u64>,
	/// The bound has left out an open mission since the last list.
	truncated: bool,
	omissions: Omissions,
}

impl Default for Missions {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl Missions {
	/// Knows nothing yet, and keeps no more than the limits. [`Missions::default`] uses
	/// [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			open: BTreeMap::new(),
			ended: VecDeque::new(),
			listed: None,
			missed: None,
			truncated: false,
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
			"Missions" => self.list(event, &source()),
			"MissionAccepted" => self.accept(event, source()),
			"MissionRedirected" => self.redirect(event, source()),
			"CargoDepot" => self.progress(event, source()),
			"MissionCompleted" => self.end_by_event(event, Outcome::Completed, source()),
			"MissionFailed" => self.end_by_event(event, Outcome::Failed, source()),
			"MissionAbandoned" => self.end_by_event(event, Outcome::Abandoned, source()),
			// Another commander starts with other missions.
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
	/// It may have been any of the events read here. So [`Missions::may_be_outdated`] is
	/// true until the next list.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	/// Replaces the set of open missions and keeps the details known so far.
	fn list(&mut self, event: &Value, source: &Source) -> Option<()> {
		let mut rows = BTreeMap::new();
		for (key, listed_as) in [
			("Active", Some(ListedAs::Active)),
			("Complete", Some(ListedAs::Complete)),
			("Failed", None),
		] {
			for row in event[key].as_array()? {
				// One mission in two states would be a guess.
				if rows.insert(id(row)?, (listed_as, row)).is_some()
					|| rows.len() > self.limits.open
				{
					return None;
				}
			}
		}
		let time = time(event);
		let missing: Vec<u64> = self
			.open
			.keys()
			.copied()
			.filter(|id| !rows.contains_key(id))
			.collect();
		for id in missing {
			if let Some(mission) = self.open.remove(&id) {
				let outcome = if mission.expired(time) == Some(true) {
					Outcome::Expired
				} else {
					Outcome::NotListed
				};
				self.end(EndedMission::new(mission, outcome, source.clone()));
			}
		}
		for (id, (listed_as, row)) in rows {
			if listed_as.is_none() && self.ended.iter().any(|e| e.is(id) && e.outcome.is_stated()) {
				continue;
			}
			let mut mission = self
				.take(id)
				.unwrap_or_else(|| Mission::unknown(id, source.evidence.sequence));
			mission.name_from(row, "Name_Localised");
			mission.passenger_mission = mission
				.passenger_mission
				.or(row["PassengerMission"].as_bool());
			let expires_at = expiry(row, time);
			mission.expires_at = if mission.accepted.is_some() {
				mission.expires_at.or(expires_at)
			} else {
				// The game can use one ID again for missions that it never
				// writes as accepted, so the newest list is right.
				expires_at.or(mission.expires_at)
			};
			mission.listed_as = listed_as;
			if listed_as.is_some() {
				self.open.insert(id, mission);
			} else {
				self.end(EndedMission::new(mission, Outcome::Failed, source.clone()));
			}
		}
		self.listed = Some(source.clone());
		self.truncated = false;
		Some(())
	}

	fn accept(&mut self, event: &Value, source: Source) -> Option<()> {
		let id = id(event)?;
		self.take(id);
		let mut mission = Mission::stated(id, event, source.evidence.sequence);
		mission.accepted = Some(source);
		self.insert(id, mission);
		Some(())
	}

	fn redirect(&mut self, event: &Value, source: Source) -> Option<()> {
		let id = id(event)?;
		let destination = |system, station| Destination {
			star_systems: label(event, system).into_iter().collect(),
			station_name: label(event, station),
			settlement_name: None,
		};
		let to = destination("NewDestinationSystem", "NewDestinationStation");
		if to.star_systems.is_empty() {
			return None;
		}
		if let Some(mission) = self.named(id, event, &source) {
			mission.destination = Some(to);
			mission.redirected = Some(Redirect {
				from: destination("OldDestinationSystem", "OldDestinationStation"),
				source,
			});
		}
		Some(())
	}

	fn progress(&mut self, event: &Value, source: Source) -> Option<()> {
		let id = id(event)?;
		let items_delivered = event["ItemsDelivered"].as_u64()?;
		let items_total = event["TotalItemsToDeliver"].as_u64()?;
		if let Some(mission) = self.named(id, event, &source) {
			// An update by a wing member names no cargo.
			let before = mission.cargo_progress.take();
			let commodity = label(event, "CargoType").map(|name| {
				(
					short_name(&name).to_ascii_lowercase(),
					label(event, "CargoType_Localised"),
				)
			});
			let (commodity, commodity_name) = commodity
				.map(|(commodity, name)| (Some(commodity), name))
				.or_else(|| before.map(|before| (before.commodity, before.commodity_name)))
				.unwrap_or_default();
			mission.cargo_progress = Some(Progress {
				commodity,
				commodity_name,
				update_type: label(event, "UpdateType"),
				items_collected: event["ItemsCollected"].as_u64(),
				items_delivered,
				items_total,
				items_remaining: items_total.checked_sub(items_delivered),
				source,
			});
		}
		Some(())
	}

	fn end_by_event(&mut self, event: &Value, outcome: Outcome, source: Source) -> Option<()> {
		let id = id(event)?;
		let mut mission = self
			.take(id)
			.unwrap_or_else(|| Mission::unknown(id, source.evidence.sequence));
		if outcome == Outcome::Completed && mission.accepted.is_none() {
			// This event repeats most details. Its reward is the one paid.
			let stated = Mission::stated(id, event, mission.since);
			mission = Mission {
				passenger_mission: mission.passenger_mission,
				expires_at: mission.expires_at,
				reward: None,
				destination: mission.destination.or(stated.destination),
				redirected: mission.redirected,
				cargo_progress: mission.cargo_progress,
				listed_as: mission.listed_as,
				..stated
			};
		}
		let mut ended = EndedMission::new(mission, outcome, source);
		ended.mission.name_from(event, "LocalisedName");
		ended.reward_paid = credits(&event["Reward"]);
		ended.donated = credits(&event["Donated"]);
		ended.fine = credits(&event["Fine"]);
		self.end(ended);
		Some(())
	}

	fn end(&mut self, ended: EndedMission) {
		self.ended.push_back(ended);
		if self.ended.len() > self.limits.ended {
			self.ended.pop_front();
			self.omissions.older_ended_missions += 1;
		}
	}

	/// Removes the mission from wherever it is.
	fn take(&mut self, id: u64) -> Option<Mission> {
		self.open.remove(&id).or_else(|| {
			let index = self.ended.iter().position(|ended| ended.is(id))?;
			self.ended.remove(index).map(|ended| ended.mission)
		})
	}

	fn insert(&mut self, id: u64, mission: Mission) {
		if self.open.len() < self.limits.open {
			self.open.insert(id, mission);
		} else {
			self.omissions.open_missions += 1;
			self.truncated = true;
		}
	}

	/// The open mission that a change names. The change proves that a mission is
	/// open, unless an earlier event ended it: a wing member can report later.
	fn named(&mut self, id: u64, event: &Value, source: &Source) -> Option<&mut Mission> {
		if !self.open.contains_key(&id) {
			if self.ended.iter().any(|e| e.is(id) && e.outcome.is_stated()) {
				return None;
			}
			let mission = self
				.take(id)
				.unwrap_or_else(|| Mission::unknown(id, source.evidence.sequence));
			self.insert(id, mission);
		}
		let mission = self.open.get_mut(&id)?;
		mission.name_from(event, "LocalisedName");
		Some(mission)
	}

	/// The open missions: the soonest deadline first, then those without a known one,
	/// then the expired ones.
	///
	/// `now` decides which ones are expired.
	#[must_use]
	pub fn open(&self, now: DateTime<Utc>) -> Vec<OpenMission<'_>> {
		let mut rows: Vec<_> = self
			.open
			.values()
			.map(|mission| OpenMission {
				mission,
				expired: mission.expired(Some(now)),
				may_be_outdated: self.missed >= Some(mission.since),
			})
			.collect();
		rows.sort_by_key(|row| {
			let group = match row.expired {
				Some(false) => 0,
				None => 1,
				Some(true) => 2,
			};
			(group, row.mission.expires_at)
		});
		rows
	}

	/// Adds up the stated rewards of the open missions that have not expired at `now`. A
	/// mission without a known deadline counts too.
	#[must_use]
	pub fn offered(&self, now: DateTime<Utc>) -> Offered {
		let mut offered = Offered::default();
		let open = self.open.values();
		for mission in open.filter(|mission| mission.expired(Some(now)) != Some(true)) {
			if let Some(reward) = mission.reward {
				let credits = offered.credits.unwrap_or(0);
				offered.credits = Some(credits.saturating_add(reward));
			} else {
				offered.missions_without_stated_reward += 1;
			}
		}
		offered
	}

	/// Ended missions, the latest first. One that a later list has again is back among
	/// the open ones.
	pub fn ended(&self) -> impl ExactSizeIterator<Item = &EndedMission> {
		self.ended.iter().rev()
	}

	/// The last `Missions` event, which had all open missions. `None` if there was none.
	#[must_use]
	pub fn listed(&self) -> Option<&Source> {
		self.listed.as_ref()
	}

	/// Whether a mission may be missing or no longer open.
	///
	/// That is so if there is no full list, or if since the last one a mission did not
	/// fit or something may have been missed. This is only about the records applied so
	/// far. The caller has to know whether there are later ones.
	///
	/// False is no proof that all are here: the game writes no `MissionAccepted` for some
	/// missions, which appear only in the next list.
	#[must_use]
	pub fn may_be_outdated(&self) -> bool {
		self.truncated
			|| self
				.listed
				.as_ref()
				.is_none_or(|listed| self.missed >= Some(listed.evidence.sequence))
	}

	/// Whether an open mission did not fit since the last full list.
	#[must_use]
	pub fn truncated(&self) -> bool {
		self.truncated
	}

	/// What was left out or could not be read.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}
}

fn id(event: &Value) -> Option<u64> {
	event["MissionID"].as_u64()
}

fn time(event: &Value) -> Option<DateTime<Utc>> {
	rows::parse_time(&event["timestamp"])
}
