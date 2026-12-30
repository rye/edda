//! What the commander scanned, mapped and found, for all systems of the journal.
//!
//! [`BodyScans`] reads the journal once and answers several questions:
//!
//! - [`BodyScans::scanned`]: did a `Scan` ever name this body? A commander reset does not
//!   change the answer.
//! - [`BodyScans::current`]: how much of the current system is surveyed? The answer is a
//!   [`Survey`].
//! - [`BodyScans::trip`]: how much did the commander survey in each system on a trip?
//! - [`BodyScans::trail`]: where did that trip go, in order, and what was found at each
//!   place?
//! - [`BodyScans::pace`] and [`BodyScans::done`]: how fast is the commander, and what
//!   have they done already? The planner of a tour uses this.
//!
//! # Terms
//!
//! - A *discovery scan* is the event `FSSDiscoveryScan`, which players call the *honk*.
//!   It says how many bodies the system has.
//! - A *body* that counts is a star or a planet. Belt clusters and rings have a body ID
//!   too, but the game leaves them out of that number.
//! - *Scanned* means that there is a `Scan` of the body, and *mapped* that there is a
//!   `SAAScanComplete`, the surface scan with probes.
//! - A fact belongs to the system that the event names. The game can write a scan of the
//!   last system after the jump to the next.
//!
//! # Trips
//!
//! A trip is a part of the journal that the commander is interested in, such as an
//! expedition. The caller describes it with a [`Span`] for each part, and with a
//! [`LegStart`] for each leg. In the server they come from an `ExpeditionPart` and an
//! `ExpeditionLeg` of the crate `edd-journal-protocol`, whose fields have the same names.
//!
//! Use [`BodyScans::trip`] for the surveys and bodies by system, and
//! [`BodyScans::trail`] for the stays in order, with the finds and their worth. Both work
//! it out anew at each call from the *facts*: a list of what the events said, in the
//! order of the journal. At most [`Limits::facts`] are kept. If a trip is longer,
//! [`Trip::truncated`] is true.
mod log;
#[cfg(test)]
mod tests;
mod tour;
mod trail;
mod trip;

pub use tour::{Done, MapSample, PaceSamples};
pub use trail::{Findings, Flown, LegStart, Sample, Step, Trail};
pub use trip::{BodySeen, MARGIN_SECONDS, Span, SpanEnd, SystemTrip, Trip};

use crate::event::starts_over;
use crate::fields::{decimal, label};
use crate::unsold_data::held;
use crate::{Evidence, Source};
use log::{Fact, Log};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// A body: the game's address of its system, then its body ID, which is unique only in
/// that system.
pub type BodyKey = (u64, u64);

/// How much a [`BodyScans`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// The most bodies in all systems, scanned or mapped. A further one is left out.
	pub body_keys: usize,
	/// The most systems about which there is a fact. A further one is left out.
	pub systems: usize,
	/// The most facts for the trips, and the most systems whose name and position are
	/// kept for them. The oldest fact makes room for a new one.
	pub facts: usize,
}

/// The limits of [`BodyScans::default`]: 1,000,000 bodies, 262,144 systems and 262,144
/// facts.
pub const LIMITS: Limits = Limits {
	body_keys: 1_000_000,
	systems: 262_144,
	facts: 262_144,
};

/// How a body was revealed, from the least to the most direct.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Revealed {
	/// A `ScanType` that this index doesn't know.
	Other,
	/// `NavBeacon` or `NavBeaconDetail`: the system's navigation beacon.
	NavBeacon,
	/// `AutoScan` or `Basic`: the automatic scan close to a body, or the basic
	/// discovery scan.
	Auto,
	/// `Detailed` scan, separate from surface mapping.
	Detailed,
}

impl Revealed {
	fn of(scan_type: Option<&str>) -> Self {
		match scan_type {
			Some("Detailed") => Self::Detailed,
			Some("AutoScan" | "Basic") => Self::Auto,
			Some("NavBeacon" | "NavBeaconDetail") => Self::NavBeacon,
			_ => Self::Other,
		}
	}
}

#[expect(clippy::cast_possible_truncation, reason = "nobody needs more digits")]
fn arrival_ls(event: &Value) -> Option<f32> {
	let distance = event["DistanceFromArrivalLS"].as_f64()?;
	(0.0..1e9).contains(&distance).then_some(distance as f32)
}

/// Only stars and planets count toward `BodyCount`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
	Star,
	Planet,
	BeltCluster,
	Ring,
}

impl Class {
	fn of_scan(event: &Value) -> Option<Self> {
		if event["StarType"].is_string() {
			Some(Self::Star)
		} else if event["PlanetClass"].is_string() {
			Some(Self::Planet)
		} else if event["BodyName"]
			.as_str()
			.is_some_and(|name| name.contains("Belt Cluster"))
		{
			Some(Self::BeltCluster)
		} else {
			None
		}
	}

	fn of_mapping(event: &Value) -> Option<Self> {
		event["BodyName"]
			.as_str()
			.filter(|name| name.ends_with(" Ring"))
			.map(|_| Self::Ring)
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Body {
	/// A `Scan` named the body at some time. Never cleared.
	scanned: bool,
	/// The survey facts below belong to this commander epoch.
	epoch: u32,
	revealed: Option<Revealed>,
	class: Option<Class>,
	mapped: bool,
}

impl Body {
	fn scan(&mut self, revealed: Revealed, class: Option<Class>) {
		self.scanned = true;
		self.revealed = self.revealed.max(Some(revealed));
		self.class = class.or(self.class);
	}

	fn map(&mut self, class: Option<Class>) {
		self.mapped = true;
		self.class = self.class.or(class);
	}
}

/// A count that the game stated, with the record that did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stated {
	/// The count. It is always `Some` in what [`BodyScans`] gives, because an event
	/// without a usable count is not taken.
	pub count: Option<u64>,
	/// The record. In JSON its fields are beside `count`.
	#[serde(flatten)]
	pub evidence: Evidence,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct System {
	bodies: BTreeMap<u64, Body>,
	/// The survey facts below belong to this commander epoch.
	epoch: u32,
	/// `FSSDiscoveryScan`: `BodyCount`, and `NonBodyCount` apart.
	discovery: Option<(Stated, Option<u64>)>,
	all_found: Option<Stated>,
	nav_beacon: Option<Stated>,
	/// The latest record that may have held a fact of this system and was lost.
	missed: Option<u64>,
	/// A body of this system did not fit the bound.
	truncated: bool,
}

impl System {
	fn refresh(&mut self, epoch: u32) {
		if self.epoch != epoch {
			*self = Self {
				bodies: std::mem::take(&mut self.bodies),
				epoch,
				..Self::default()
			};
		}
	}

	fn survey(&self) -> Survey {
		let mut survey = Survey {
			body_count: None,
			non_body_count: None,
			discovery_scan: None,
			all_bodies_found: self.all_found.clone(),
			nav_beacon: self.nav_beacon.clone(),
			complete: None,
			complete_by: None,
			bodies_found: 0,
			bodies_not_found: None,
			found_by: FoundBy::default(),
			stars: 0,
			planets: 0,
			planets_mapped: 0,
			rings_mapped: 0,
			belt_clusters: 0,
			unclassified: 0,
			may_be_outdated: self.truncated
				|| self.missed.is_some_and(|missed| {
					self.all_found
						.as_ref()
						.is_none_or(|found| found.evidence.sequence < missed)
				}),
			mapped_may_be_outdated: self.truncated || self.missed.is_some(),
		};
		if let Some((stated, non_body_count)) = &self.discovery {
			survey.body_count = stated.count;
			survey.non_body_count = *non_body_count;
			survey.discovery_scan = Some(stated.evidence.clone());
		}
		let bodies = self.bodies.values();
		for body in bodies.filter(|body| body.epoch == self.epoch) {
			match (body.class, body.revealed) {
				(Some(class @ (Class::Star | Class::Planet)), Some(revealed)) => {
					survey.bodies_found += 1;
					let by = &mut survey.found_by;
					*match revealed {
						Revealed::Detailed => &mut by.detailed_scan,
						Revealed::Auto => &mut by.auto_scan,
						Revealed::NavBeacon => &mut by.nav_beacon,
						Revealed::Other => &mut by.other_scan,
					} += 1;
					if class == Class::Star {
						survey.stars += 1;
					} else {
						survey.planets += 1;
						survey.planets_mapped += u64::from(body.mapped);
					}
				}
				(Some(Class::BeltCluster), Some(_)) => survey.belt_clusters += 1,
				(Some(Class::Ring), _) => survey.rings_mapped += u64::from(body.mapped),
				(None, _) if body.revealed.is_some() || body.mapped => survey.unclassified += 1,
				_ => {}
			}
		}
		survey.bodies_not_found = survey
			.body_count
			.map(|total| total.saturating_sub(survey.bodies_found));
		if survey.all_bodies_found.is_some() {
			survey.bodies_not_found = survey.body_count.map(|_| 0);
			survey.complete = Some(true);
			survey.complete_by = Some(CompleteBy::AllBodiesFound);
		} else if let Some(total) = survey.body_count {
			let counted = survey.bodies_found >= total;
			survey.complete = Some(counted);
			survey.complete_by = counted.then_some(CompleteBy::Count);
		}
		survey
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Arrival {
	system_address: u64,
	name: Option<String>,
	source: Source,
}

/// What could not be used since the last commander reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Events of a kind read here that lack something needed. Mostly they changed
	/// nothing. But a `Scan` without a `ScanType` still counts as a scan, and after an
	/// arrival without a system address the current system is not known.
	pub invalid_events: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
	/// `Scan` events without a system address or a body ID, so that nobody knows which
	/// body it was.
	pub unscoped_scans: u64,
}

/// How the stars and planets of a system were found. Each counts once, by the first field
/// here that fits. Together they are [`Survey::bodies_found`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FoundBy {
	/// With a scan of the type `Detailed`.
	pub detailed_scan: u64,
	/// Only by a scan of the type `AutoScan` or `Basic`: the automatic scan close to a
	/// body, or the basic discovery scan.
	pub auto_scan: u64,
	/// Only from the data of a navigation beacon.
	pub nav_beacon: u64,
	/// Only by a scan of another type, for example one that an update of the game added.
	pub other_scan: u64,
}

/// How it is known that all bodies of a system were found.
///
/// JSON has it in snake case, such as `all_bodies_found`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompleteBy {
	/// The game said so, with `FSSAllBodiesFound`.
	AllBodiesFound,
	/// As many stars and planets were found as the discovery scan had counted.
	Count,
}

/// How much of one system the commander has surveyed.
///
/// From [`BodyScans::current`] it covers all visits since the last commander reset. In a
/// [`SystemTrip`] it covers that trip only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Survey {
	/// How many stars and planets the system has, by the latest discovery scan. `None` if
	/// there was none.
	pub body_count: Option<u64>,
	/// `NonBodyCount` of that scan: what the game counts apart from the stars and
	/// planets. `None` if the scan did not say.
	pub non_body_count: Option<u64>,
	/// The record of the latest discovery scan.
	pub discovery_scan: Option<Evidence>,
	/// The latest `FSSAllBodiesFound`, with its count.
	pub all_bodies_found: Option<Stated>,
	/// The latest `NavBeaconScan`, with its `NumBodies`.
	pub nav_beacon: Option<Stated>,
	/// Whether all stars and planets were found. `None` if it is not known, because there
	/// is neither a `body_count` nor an `all_bodies_found`.
	pub complete: Option<bool>,
	/// How that is known. `None` unless `complete` is true.
	pub complete_by: Option<CompleteBy>,
	/// Stars and planets with a `Scan` of any type, also one from a navigation beacon.
	pub bodies_found: u64,
	/// How many of `body_count` are left. `None` without a `body_count`. 0 if there is an
	/// `all_bodies_found`, even if some scans are missing in the journal.
	pub bodies_not_found: Option<u64>,
	/// How the `bodies_found` were found.
	pub found_by: FoundBy,
	/// How many of the `bodies_found` are stars.
	pub stars: u64,
	/// How many of the `bodies_found` are planets. Moons are planets here.
	pub planets: u64,
	/// Planets that were scanned and mapped.
	pub planets_mapped: u64,
	/// Rings that were mapped.
	pub rings_mapped: u64,
	/// Belt clusters that were scanned. `body_count` does not have them.
	pub belt_clusters: u64,
	/// Bodies that were scanned or mapped, but no event says what they are. For example,
	/// a planet that was mapped and has no `Scan` in the journal. They are in no other
	/// count.
	pub unclassified: u64,
	/// Whether a scan or a count of the system may be missing.
	///
	/// True if a record that could not be used may have held one, and no later
	/// `FSSAllBodiesFound` settles it. Also true if a body did not fit
	/// [`Limits::body_keys`].
	pub may_be_outdated: bool,
	/// The same for the maps. Nothing but a commander reset settles it.
	pub mapped_may_be_outdated: bool,
}

/// The system that the commander is in, and how much of it is surveyed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Current {
	/// The game's address of the system. JSON has it as text.
	#[serde(serialize_with = "decimal")]
	pub system_address: u64,
	/// The name of the system, to show it. `None` if the event had no usable one.
	pub name: Option<String>,
	/// The latest `FSDJump`, `Location` or `CarrierJump`.
	pub arrived: Source,
	/// The survey. `None` if the system may have been left out because of
	/// [`Limits::systems`].
	pub survey: Option<Survey>,
}

/// What the commander scanned, mapped and found: see the [module documentation](self).
#[derive(Clone, Debug, PartialEq)]
pub struct BodyScans {
	limits: Limits,
	systems: HashMap<u64, System>,
	body_keys: usize,
	scanned_keys: usize,
	/// A `Scan` did not fit the bound. Never cleared.
	scans_truncated: bool,
	/// Over the whole journal, for the body-scan read.
	unscoped_scan_events: u64,
	epoch: u32,
	current: Option<Arrival>,
	previous_system: Option<u64>,
	/// A record lost before any arrival, for the system of the next one.
	pending_missed: Option<u64>,
	/// The latest lost record since the last commander reset.
	last_missed: Option<u64>,
	omissions: Omissions,
	log: Log,
}

impl Default for BodyScans {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

fn address(event: &Value) -> Option<u64> {
	event["SystemAddress"].as_u64()
}

fn count(value: &Value) -> Option<u64> {
	value.as_u64().filter(|n| u32::try_from(*n).is_ok())
}

impl BodyScans {
	/// An empty state with other limits than [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			systems: HashMap::new(),
			body_keys: 0,
			scanned_keys: 0,
			scans_truncated: false,
			unscoped_scan_events: 0,
			epoch: 0,
			current: None,
			previous_system: None,
			pending_missed: None,
			last_missed: None,
			omissions: Omissions::default(),
			log: Log::new(limits.facts),
		}
	}

	/// The limits it was created with.
	#[must_use]
	pub const fn limits(&self) -> Limits {
		self.limits
	}

	/// Applies one journal event. Kinds that it does not use change nothing.
	///
	/// `sequence` must be higher than that of the event before, because the trips look up
	/// records by it.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let Some(kind) = event["event"].as_str() else {
			self.unreadable_line(sequence);
			return;
		};
		let applied = match kind {
			"Scan" => {
				self.scan(event, sequence);
				Some(())
			}
			"SAAScanComplete" => self.mapped(event, sequence),
			"FSSDiscoveryScan" => self.discovery(event, sequence),
			"FSSAllBodiesFound" => self.all_found(event, sequence),
			"NavBeaconScan" => self.nav_beacon(event, sequence),
			"FSDJump" | "Location" | "CarrierJump" => self.arrive(kind, event, sequence),
			"Disembark" | "ScanOrganic" => {
				self.outside(kind, event, sequence);
				Some(())
			}
			"LoadGame" => {
				self.log.add(event, sequence, 0, Fact::GameStarted);
				Some(())
			}
			"Shutdown" => {
				self.log.add(event, sequence, 0, Fact::GameEnded);
				Some(())
			}
			// Another commander has surveyed nothing yet.
			kind if starts_over(kind) => {
				self.epoch = self.epoch.saturating_add(1);
				self.current = None;
				self.previous_system = None;
				self.pending_missed = None;
				self.last_missed = None;
				self.omissions = Omissions::default();
				self.log.add(event, sequence, 0, Fact::Reset);
				Some(())
			}
			_ => return,
		};
		if applied.is_none() {
			self.omissions.invalid_events += 1;
			if matches!(kind, "FSDJump" | "Location" | "CarrierJump") {
				self.last_missed = Some(sequence);
				self.log.add(event, sequence, 0, Fact::LostArrival);
			} else {
				self.lose(event, sequence, address(event));
			}
		}
	}

	/// What the commander does on foot, for the trail of a trip alone. A survey has none
	/// of it, so an event that can't be used is not missing from one.
	fn outside(&mut self, kind: &str, event: &Value, sequence: u64) {
		let Some(system) = address(event) else {
			return;
		};
		let fact = if kind == "Disembark" {
			event["BodyID"]
				.as_u64()
				.filter(|_| event["OnPlanet"] == true)
				.map(|body| Fact::Landed { body })
		} else {
			// `Log` and `Sample` are unfinished.
			let body = event["Body"]
				.as_u64()
				.filter(|_| event["ScanType"] == "Analyse");
			body.and_then(|body| {
				Some(Fact::Sampled {
					body,
					species: self.log.species_index(event)?,
					was_logged: event["WasLogged"].as_bool(),
				})
			})
		};
		if let Some(fact) = fact {
			self.log.add(event, sequence, system, fact);
		}
	}

	/// The survey of a system since the last commander reset.
	fn known(&self, system: u64) -> Option<&System> {
		self.systems
			.get(&system)
			.filter(|system| system.epoch == self.epoch)
	}

	fn known_body(&self, system: u64, body: u64) -> Option<&Body> {
		self.known(system)?
			.bodies
			.get(&body)
			.filter(|body| body.epoch == self.epoch)
	}

	/// Counts a journal line that holds no readable event.
	///
	/// It may have been a scan of the current system or of the one just left, so the
	/// surveys of both are marked. It may also have been an arrival in another system.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.last_missed = Some(sequence);
		self.log.add(&Value::Null, sequence, 0, Fact::LostLine);
		self.miss(sequence, None);
		// A late scan of the system just left may be written after the jump.
		if let Some(previous) = self.previous_system {
			self.miss(sequence, Some(previous));
		}
	}

	/// Notes an event that was too malformed to use.
	fn lose(&mut self, event: &Value, sequence: u64, system: Option<u64>) {
		let fact = system.map_or(Fact::LostHere, |_| Fact::Lost);
		self.log
			.add(event, sequence, system.unwrap_or_default(), fact);
		self.miss(sequence, system);
	}

	fn miss(&mut self, sequence: u64, system: Option<u64>) {
		match system.or_else(|| self.current.as_ref().map(|c| c.system_address)) {
			Some(address) => {
				if let Some(system) = self.system_mut(address) {
					system.missed = Some(sequence);
				}
			}
			None => self.pending_missed = Some(sequence),
		}
	}

	fn system_mut(&mut self, address: u64) -> Option<&mut System> {
		if !self.systems.contains_key(&address) && self.systems.len() >= self.limits.systems {
			return None;
		}
		let epoch = self.epoch;
		let system = self.systems.entry(address).or_default();
		system.refresh(epoch);
		Some(system)
	}

	/// The body's record for this epoch, or `None` when it doesn't fit.
	fn body_mut(&mut self, address: u64, body_id: u64, scan: bool) -> Option<&mut Body> {
		let full = self.body_keys >= self.limits.body_keys;
		let epoch = self.epoch;
		if !self.systems.contains_key(&address) && self.systems.len() >= self.limits.systems {
			self.scans_truncated |= scan;
			return None;
		}
		let system = self.systems.entry(address).or_default();
		system.refresh(epoch);
		if !system.bodies.contains_key(&body_id) {
			if full {
				system.truncated = true;
				self.scans_truncated |= scan;
				return None;
			}
			self.body_keys += 1;
		}
		let body = system.bodies.entry(body_id).or_default();
		if body.epoch != epoch {
			*body = Body {
				scanned: body.scanned,
				epoch,
				..Body::default()
			};
		}
		Some(body)
	}

	fn scan(&mut self, event: &Value, sequence: u64) {
		let Some((system, body_id)) = address(event).zip(event["BodyID"].as_u64()) else {
			self.unscoped_scan_events += 1;
			self.omissions.unscoped_scans += 1;
			self.lose(event, sequence, address(event));
			return;
		};
		if !event["ScanType"].is_string() {
			self.omissions.invalid_events += 1;
			self.lose(event, sequence, Some(system));
		}
		let revealed = Revealed::of(event["ScanType"].as_str());
		let class = Class::of_scan(event);
		// What a navigation beacon hands out can't be sold.
		let again = self.known_body(system, body_id).is_some_and(|body| {
			body.revealed
				.is_some_and(|revealed| revealed != Revealed::NavBeacon)
		});
		self.log.add(
			event,
			sequence,
			system,
			Fact::Scan {
				body: body_id,
				revealed,
				class,
				was_discovered: event["WasDiscovered"].as_bool(),
				was_mapped: event["WasMapped"].as_bool(),
				was_footfalled: event["WasFootfalled"].as_bool(),
				value: held::scan_value(event),
				arrival_ls: arrival_ls(event),
				arrival_star: held::is_arrival_star(event),
				again,
			},
		);
		let Some(body) = self.body_mut(system, body_id, true) else {
			return;
		};
		let first = !body.scanned;
		body.scan(revealed, class);
		if first {
			self.scanned_keys += 1;
		}
	}

	fn mapped(&mut self, event: &Value, sequence: u64) -> Option<()> {
		let (system, body) = address(event).zip(event["BodyID"].as_u64())?;
		let class = Class::of_mapping(event);
		let again = self
			.known_body(system, body)
			.is_some_and(|body| body.mapped);
		self.log.add(
			event,
			sequence,
			system,
			Fact::Mapped {
				body,
				class,
				efficient: held::is_efficient(event),
				again,
			},
		);
		if let Some(body) = self.body_mut(system, body, false) {
			body.map(class);
		}
		Some(())
	}

	fn discovery(&mut self, event: &Value, sequence: u64) -> Option<()> {
		let system = address(event)?;
		let body_count = count(&event["BodyCount"])?;
		let non_body_count = count(&event["NonBodyCount"]);
		let stated = Stated {
			count: Some(body_count),
			evidence: Evidence::new(event, sequence),
		};
		let again = self
			.known(system)
			.is_some_and(|system| system.discovery.is_some());
		self.log.add(
			event,
			sequence,
			system,
			Fact::Discovery {
				bodies: body_count,
				others: non_body_count,
				again,
			},
		);
		if let Some(system) = self.system_mut(system) {
			system.discovery = Some((stated, non_body_count));
		}
		Some(())
	}

	fn all_found(&mut self, event: &Value, sequence: u64) -> Option<()> {
		let system = address(event)?;
		let count = count(&event["Count"])?;
		let stated = Stated {
			count: Some(count),
			evidence: Evidence::new(event, sequence),
		};
		self.log.add(event, sequence, system, Fact::AllFound(count));
		if let Some(system) = self.system_mut(system) {
			system.all_found = Some(stated);
		}
		Some(())
	}

	fn nav_beacon(&mut self, event: &Value, sequence: u64) -> Option<()> {
		let system = address(event)?;
		let count = count(&event["NumBodies"])?;
		let stated = Stated {
			count: Some(count),
			evidence: Evidence::new(event, sequence),
		};
		self.log
			.add(event, sequence, system, Fact::NavBeacon(count));
		if let Some(system) = self.system_mut(system) {
			system.nav_beacon = Some(stated);
		}
		Some(())
	}

	fn arrive(&mut self, kind: &str, event: &Value, sequence: u64) -> Option<()> {
		if let Some(current) = &self.current
			&& Some(current.system_address) != address(event)
		{
			self.previous_system = Some(current.system_address);
		}
		let Some(system_address) = address(event) else {
			// The commander has moved, to an unknown system.
			self.current = None;
			return None;
		};
		// In a taxi or somebody else's ship the commander is only aboard.
		let is_own = event["Taxi"] != true && event["Multicrew"] != true;
		let jump = kind == "FSDJump" && is_own;
		self.log.learn(event, system_address);
		self.log
			.add(event, sequence, system_address, Fact::Arrived { jump });
		self.current = Some(Arrival {
			system_address,
			name: label(event, "StarSystem"),
			source: Source::new(kind, event, sequence),
		});
		if let Some(missed) = self.pending_missed.take() {
			self.miss(missed, Some(system_address));
		}
		Some(())
	}

	/// Whether any `Scan` in the journal named this body, of any type and by any
	/// commander.
	///
	/// False can also mean that the body did not fit: see
	/// [`scans_truncated`](Self::scans_truncated).
	#[must_use]
	pub fn scanned(&self, (address, body): BodyKey) -> bool {
		self.systems
			.get(&address)
			.and_then(|system| system.bodies.get(&body))
			.is_some_and(|body| body.scanned)
	}

	/// Whether a `Scan` did not fit the limits, so that a body may have been scanned
	/// although [`scanned`](Self::scanned) says no. It stays true.
	#[must_use]
	pub const fn scans_truncated(&self) -> bool {
		self.scans_truncated
	}

	/// How many bodies [`scanned`](Self::scanned) says yes to.
	#[must_use]
	pub const fn scanned_keys(&self) -> usize {
		self.scanned_keys
	}

	/// How many bodies are kept, scanned or only mapped. At most [`Limits::body_keys`].
	#[must_use]
	pub const fn body_keys(&self) -> usize {
		self.body_keys
	}

	/// How many systems are kept. At most [`Limits::systems`].
	#[must_use]
	pub fn systems(&self) -> usize {
		self.systems.len()
	}

	/// How many `Scan` events in the whole journal did not say which body it was. A
	/// commander reset does not clear it, unlike [`Omissions::unscoped_scans`].
	#[must_use]
	pub const fn unscoped_scan_events(&self) -> u64 {
		self.unscoped_scan_events
	}

	/// What could not be used since the last commander reset.
	#[must_use]
	pub const fn omissions(&self) -> Omissions {
		self.omissions
	}

	/// Whether the commander may be in another system than [`current`](Self::current)
	/// says.
	///
	/// True if there was a line that could not be read, or an arrival without a system
	/// address, after the latest usable arrival. The next usable arrival settles it, and so
	/// does a commander reset.
	#[must_use]
	pub fn position_may_be_outdated(&self) -> bool {
		match &self.current {
			Some(arrival) => self.last_missed > Some(arrival.source.evidence.sequence),
			None => self.last_missed.is_some(),
		}
	}

	/// Whether two states have the same surveys, whatever they know of trips.
	#[cfg(test)]
	pub(crate) fn surveys_like(&self, other: &Self) -> bool {
		let mut other = other.clone();
		other.log = self.log.clone();
		*self == other
	}

	/// Whether every trip would look the same.
	#[cfg(test)]
	pub(crate) fn trips_like(&self, other: &Self) -> bool {
		self.log == other.log
	}

	/// The system of the latest arrival, with its survey.
	///
	/// `None` if there was no arrival since the last commander reset, or if the latest
	/// one did not say where.
	#[must_use]
	pub fn current(&self) -> Option<Current> {
		let arrival = self.current.as_ref()?;
		let survey = match self.systems.get(&arrival.system_address) {
			Some(system) if system.epoch == self.epoch => Some(system.survey()),
			// No fact of the system was captured, unless one did not fit.
			None if self.systems.len() >= self.limits.systems => None,
			_ => Some(System::default().survey()),
		};
		Some(Current {
			system_address: arrival.system_address,
			name: arrival.name.clone(),
			arrived: arrival.source.clone(),
			survey,
		})
	}
}
