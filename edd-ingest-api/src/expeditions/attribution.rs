//! Which changes of the public catalog the commander's own visit explains.
//!
//! The catalog keeps no name with a report. What it does keep is the game's time of
//! the newest one, and a report carries the time of the journal event it was made
//! from. We can confirm an addition matches the journal when both are true:
//!
//! - a whole catalog lacked it at a check that was not long before the commander's
//!   own event, and
//! - the report that the next check found with it has the time of that event.
//!
//! A match cannot identify the sender. A plotted route alone never proves a visit.
use super::evidence::NOT_IN_CATALOG;
use edd_commander_state::body_scans::{BodySeen, SystemTrip};
use edd_journal_protocol::expeditions::{BodyEvidence, SystemEvidence};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// How long before the commander's event the catalog must have been checked. In a
/// longer time, somebody else could have reported the same thing first, and the
/// catalog keeps only the newest report.
const WATCHED_SECONDS: i64 = 15 * 60;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum What {
	/// The system itself.
	System,
	/// How many bodies it has.
	BodyCount,
	Body,
	/// The class or scan of a body that was known without it.
	Detail,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
	/// The catalog lacked it and the new public report matches the journal.
	Confirmed,
	/// The commander observed it, and the catalog still lacks it.
	NotPublished,
	/// The catalog had it before the trip.
	AlreadyPublic,
	/// None of these is proved.
	Unresolved,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reason {
	/// The catalog was not checked for this system.
	NoBaseline,
	/// It was missing from a catalog that was not known to be complete.
	BaselineIncomplete,
	/// The first check found it with the commander's own time, so the check came late.
	LateBaseline,
	/// A plotted route added the system. That is no visit.
	Route,
	/// A plotted route and the visit both came between two checks.
	PlotOrVisit,
	/// The public report does not match the relevant journal event.
	OtherReport,
	/// Nothing in the journal of the trip fits.
	NoObservation,
	/// The same, and the journal has a gap.
	JournalGap,
	/// The journal event or the report has no time to compare.
	Undated,
	/// The last check without it was too long before.
	Unwatched,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Change {
	pub what: What,
	pub outcome: Outcome,
	pub reason: Option<Reason>,
}

pub(super) type Changes = BTreeMap<Change, u64>;

/// A verdict without what it is about.
type Verdict = (Outcome, Option<Reason>);

const fn open(reason: Reason) -> Verdict {
	(Outcome::Unresolved, Some(reason))
}

const fn settled(outcome: Outcome) -> Verdict {
	(outcome, None)
}

/// What the commander did in a system, and whether the journal may lack some of it.
pub(super) struct Own<'a> {
	pub trip: Option<&'a SystemTrip>,
	pub may_lack: bool,
}

impl Own<'_> {
	fn visited(&self) -> bool {
		self.trip.is_some_and(SystemTrip::visited)
	}

	const fn unseen(&self) -> Verdict {
		open(if self.may_lack {
			Reason::JournalGap
		} else {
			Reason::NoObservation
		})
	}
}

/// The changes of one system since the start of the trip.
pub(super) fn changes(evidence: Option<&SystemEvidence>, own: &Own<'_>) -> Changes {
	let mut all = Changes::new();
	let mut add = |what, verdict: Option<Verdict>| {
		if let Some((outcome, reason)) = verdict {
			let change = Change {
				what,
				outcome,
				reason,
			};
			*all.entry(change).or_default() += 1;
		}
	};
	let evidence = evidence.filter(|system| system.baseline.is_some());
	let honked = own
		.trip
		.is_some_and(|trip| trip.survey.discovery_scan.is_some());
	add(
		What::System,
		match evidence {
			None => own.visited().then(|| open(Reason::NoBaseline)),
			Some(system) => identity(system, own),
		},
	);
	add(
		What::BodyCount,
		match evidence {
			None => honked.then(|| open(Reason::NoBaseline)),
			Some(system) => body_count(system, own, honked),
		},
	);
	let scanned = |id: &u64| -> Option<&BodySeen> {
		let body = own.trip?.bodies.get(id)?;
		(body.counted && body.scanned).then_some(body)
	};
	let none = BTreeMap::new();
	let cataloged = evidence.map_or(&none, |system| &system.bodies);
	let ids: BTreeSet<_> = own
		.trip
		.iter()
		.flat_map(|trip| trip.bodies.keys())
		.filter(|id| scanned(id).is_some())
		.chain(cataloged.keys())
		.collect();
	for id in ids {
		let (what, verdict) = match evidence {
			None => (What::Body, Some(open(Reason::NoBaseline))),
			Some(system) => body(system, cataloged.get(id), scanned(id), own),
		};
		add(what, verdict);
	}
	all
}

fn is_complete(system: &SystemEvidence) -> bool {
	system
		.baseline
		.as_ref()
		.is_some_and(edd_journal_protocol::expeditions::CatalogCheck::is_complete)
}

/// The commander observed what the first check found already.
fn found_at_first(system: &SystemEvidence, is_own: bool) -> Verdict {
	if !is_complete(system) {
		open(Reason::BaselineIncomplete)
	} else if is_own {
		open(Reason::LateBaseline)
	} else {
		settled(Outcome::AlreadyPublic)
	}
}

fn identity(system: &SystemEvidence, own: &Own<'_>) -> Option<Verdict> {
	let latest = system.latest.as_ref()?;
	if latest.known.is_none() {
		return own.visited().then(|| settled(Outcome::NotPublished));
	}
	let was_missing_before_plot = system
		.before_plot
		.as_ref()
		.is_some_and(|before| before.class == NOT_IN_CATALOG);
	if system.found_route_only && (system.absent_at.is_some() || was_missing_before_plot) {
		return Some(open(Reason::Route));
	}
	let is_own = |at: i64| own.trip.is_some_and(|trip| trip.times.contains(&at));
	let Some(absent_at) = system.absent_at else {
		// The first check found it.
		return if was_missing_before_plot {
			Some(match system.first_report_at {
				Some(at) if own.visited() && is_own(at) => open(Reason::PlotOrVisit),
				_ => open(Reason::OtherReport),
			})
		} else {
			let is_own = system.first_report_at.is_some_and(is_own);
			own.visited().then(|| found_at_first(system, is_own))
		};
	};
	if !own.visited() {
		return Some(own.unseen());
	}
	let Some(report) = system.first_report_at else {
		return Some(open(Reason::Undated));
	};
	if !is_own(report) {
		return Some(open(Reason::OtherReport));
	}
	let plotted_at = system
		.plotted_at
		.max(system.before_plot.as_ref().map(|before| before.plotted_at));
	if plotted_at.is_some_and(|at| at > absent_at - WATCHED_SECONDS) {
		return Some(open(Reason::PlotOrVisit));
	}
	let arrived = own.trip.and_then(|trip| trip.times.first().copied());
	Some(watched(absent_at, arrived))
}

fn body_count(system: &SystemEvidence, own: &Own<'_>, honked: bool) -> Option<Verdict> {
	let latest = system.latest.as_ref()?;
	let Some(total) = latest.known.as_ref().and_then(|known| known.reported_total) else {
		return honked.then(|| settled(Outcome::NotPublished));
	};
	let is_own = |at: i64| own.trip.is_some_and(|trip| trip.times.contains(&at));
	let Some(missing_at) = system.no_total_at else {
		let is_own = system.total_report_at.is_some_and(is_own);
		return honked.then(|| found_at_first(system, is_own));
	};
	if !honked {
		return Some(own.unseen());
	}
	let honks = own.trip.map(|trip| &trip.honked_at);
	let Some((report, honks)) = system
		.total_report_at
		.zip(honks.filter(|honks| !honks.is_empty()))
	else {
		return Some(open(Reason::Undated));
	};
	// There is no timestamp specific to the count. A later scan could have
	// updated the system after somebody else reported the total.
	let observed = own.trip.and_then(|trip| trip.survey.body_count);
	if !honks.contains(&report) || observed != u64::try_from(total).ok() {
		return Some(open(Reason::OtherReport));
	}
	Some(watched(missing_at, Some(report)))
}

fn body(
	system: &SystemEvidence,
	kept: Option<&BodyEvidence>,
	seen: Option<&BodySeen>,
	own: &Own<'_>,
) -> (What, Option<Verdict>) {
	let Some(kept) = kept else {
		let verdict = if system.bodies_truncated {
			open(Reason::BaselineIncomplete)
		} else {
			settled(Outcome::NotPublished)
		};
		return (What::Body, seen.map(|_| verdict));
	};
	let is_own = |at: i64| seen.is_some_and(|seen| seen.scanned_at.contains(&at));
	let (what, missing_at) = match (kept.absent_at, kept.lacking_at) {
		(None, None) => {
			let is_own = kept.scanned_at.is_some_and(is_own);
			return (What::Body, seen.map(|_| found_at_first(system, is_own)));
		}
		(Some(absent), None) => (What::Body, absent),
		// It was known without its detail in between, or from the start.
		(_, Some(lacking)) => (What::Detail, lacking),
	};
	let Some(report) = kept.scanned_at else {
		// The body itself was added, and only a complete scan has a time.
		if kept.absent_at.is_some() {
			let verdict = seen.map_or_else(|| own.unseen(), |_| open(Reason::Undated));
			return (What::Body, Some(verdict));
		}
		return (what, seen.map(|_| settled(Outcome::NotPublished)));
	};
	let Some(seen) = seen else {
		return (what, Some(own.unseen()));
	};
	if seen.scanned_at.is_empty() {
		return (what, Some(open(Reason::Undated)));
	}
	if !is_own(report) {
		return (what, Some(open(Reason::OtherReport)));
	}
	(what, Some(watched(missing_at, Some(report))))
}

/// It was missing at the first time, and the commander's event was at the other.
fn watched(missing_at: i64, event_at: Option<i64>) -> Verdict {
	match event_at {
		Some(at) if missing_at >= at - WATCHED_SECONDS => settled(Outcome::Confirmed),
		Some(_) => open(Reason::Unwatched),
		None => open(Reason::Undated),
	}
}
