//! Which kind of technology broker a station has, and how sure that is.
//!
//! Only what the game itself shows says what a broker is. The one input that
//! records it is the `BrokerType` of a `TechnologyBroker` journal event, which the
//! game writes when a commander unlocks something there. The economy, the
//! allegiance, the generic `technology_broker` service and modules for sale after
//! an unlock say nothing about it, and neither does a label that somebody copied.
//! A catalog seen in game without an unlock is recorded nowhere.
//!
//! No source that the galaxy tables are filled from reports the kind. Station dumps
//! and EDDN `Docked` events list the service only. The only reports are the
//! commander's own journal events, which the caller of a search passes in as
//! [`BrokerReports`]. They never come from a request. Without them every broker
//! is [`BrokerStatus::Unknown`], and a search for one kind is refused rather than
//! answered with guesses.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, time::Duration};

/// The two kinds of technology broker. They offer different things to unlock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BrokerType {
	/// Unlocks what is built with Guardian technology.
	Guardian,
	/// Unlocks what is built with human technology.
	Human,
}

/// Where a report of the kind came from. There is one source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerSource {
	/// The `BrokerType` of a `TechnologyBroker` journal event.
	JournalUnlock,
}

/// Most stations to put into one [`BrokerReports`].
///
/// The search does not check it. A search for one kind of broker can read so many
/// stations by ID if the time does not suffice to look at the whole radius. With more, it
/// does not do that, and the answer can stay incomplete.
pub const MAX_BROKER_STATIONS: usize = 1_000;

/// One report of the kind of a broker.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct BrokerEvidence {
	/// The kind that was reported.
	#[serde(rename = "type")]
	pub broker_type: BrokerType,
	/// Where the report came from.
	pub source: BrokerSource,
	/// When the game showed it, not when it was received or stored.
	pub observed_at: DateTime<Utc>,
}

/// How sure the kind of a broker is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerStatus {
	/// The newest report says so, and none as new says otherwise. Older reports
	/// may disagree; then the verdict is `contradicted`.
	Verified,
	/// The [`BrokerReports`] of the caller do not say the kind.
	Unknown,
	/// The newest report is older than
	/// [`StationSearch::max_broker_evidence_age_hours`](crate::StationSearch::max_broker_evidence_age_hours).
	Stale,
	/// Reports as new as each other disagree.
	Conflicting,
}

/// What the reports of one broker add up to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct BrokerVerdict {
	/// The kind that the newest report says. `None` without a report, or if the newest
	/// ones disagree.
	#[serde(rename = "type")]
	pub broker_type: Option<BrokerType>,
	/// How sure [`BrokerVerdict::broker_type`] is.
	pub status: BrokerStatus,
	/// When the newest report was made.
	pub observed_at: Option<DateTime<Utc>>,
	/// Whether an older report names the other kind. The newest report wins, and
	/// the older one stays in `evidence`.
	pub contradicted: bool,
	/// Every report, newest first, older contradicted ones too.
	pub evidence: Vec<BrokerEvidence>,
}

impl BrokerVerdict {
	/// Whether this broker is certainly of the kind.
	#[must_use]
	pub fn is_verified(&self, wanted: BrokerType) -> bool {
		self.status == BrokerStatus::Verified && self.broker_type == Some(wanted)
	}
}

/// What the row of a station says of its broker, with every report.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct BrokerDetails {
	/// What the reports add up to. In JSON its fields are beside the others.
	#[serde(flatten)]
	pub verdict: BrokerVerdict,
	/// The age of the newest report at the time of the search. Left out without one.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub age_hours: Option<f64>,
	/// Newest first.
	pub observed_unlocks: Vec<ObservedUnlock>,
}

/// What a row that is not about the station itself says of its broker.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct BrokerSummary {
	/// The kind that the newest report says. `None` without a report, or if the newest
	/// ones disagree.
	#[serde(rename = "type")]
	pub broker_type: Option<BrokerType>,
	/// How sure [`BrokerSummary::broker_type`] is.
	pub status: BrokerStatus,
	/// When the newest report was made.
	pub observed_at: Option<DateTime<Utc>>,
	/// Whether an older report names the other kind.
	pub contradicted: bool,
	/// The age of the newest report at the time of the search. Left out without one.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub age_hours: Option<f64>,
}

/// The time since a report, or 0 if it is from later than `now`.
fn age_hours(at: DateTime<Utc>, now: DateTime<Utc>) -> f64 {
	(now - at).to_std().unwrap_or_default().as_secs_f64() / 3600.0
}

/// Adds up the reports of one broker. A report older than `max_age` before `now`
/// does not verify anything.
#[must_use]
pub(crate) fn judge(
	evidence: &[BrokerEvidence],
	now: DateTime<Utc>,
	max_age: Option<Duration>,
) -> BrokerVerdict {
	let mut evidence = evidence.to_vec();
	evidence.sort_by_key(|report| std::cmp::Reverse(report.observed_at));
	let Some(newest) = evidence.first() else {
		return BrokerVerdict {
			broker_type: None,
			status: BrokerStatus::Unknown,
			observed_at: None,
			contradicted: false,
			evidence,
		};
	};
	let at = newest.observed_at;
	let kind = newest.broker_type;
	let agree = evidence
		.iter()
		.take_while(|report| report.observed_at == at)
		.all(|report| report.broker_type == kind);
	let contradicted = agree && evidence.iter().any(|report| report.broker_type != kind);
	let stale = max_age.is_some_and(|age| {
		chrono::Duration::from_std(age).is_ok_and(|age| now.signed_duration_since(at) > age)
	});
	let (broker_type, status) = match (agree, stale) {
		(false, _) => (None, BrokerStatus::Conflicting),
		(true, true) => (Some(kind), BrokerStatus::Stale),
		(true, false) => (Some(kind), BrokerStatus::Verified),
	};
	BrokerVerdict {
		broker_type,
		status,
		observed_at: Some(at),
		contradicted,
		evidence,
	}
}

/// Something that the journal says a commander unlocked at a broker. It says
/// nothing about what the broker offers now, or what Outfitting sells.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ObservedUnlock {
	/// The symbol, as the journal writes it.
	pub item: String,
	/// The name in the language of the game, if the journal has one.
	pub name: Option<String>,
	/// When the commander unlocked it, by the time in the journal event.
	pub observed_at: DateTime<Utc>,
}

/// What is known of the broker of one station.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StationBroker {
	/// The reports of its kind, in any order.
	pub evidence: Vec<BrokerEvidence>,
	/// Newest first.
	pub observed_unlocks: Vec<ObservedUnlock>,
}

/// What a caller knows about the kinds of technology brokers.
///
/// The catalog knows which stations have a technology broker, but not of which kind. Only
/// the `TechnologyBroker` event in a commander's journal says it, which the game writes
/// when the commander unlocks something there. The caller reads these events and passes
/// them in [`StationSearch::broker_reports`](crate::StationSearch::broker_reports).
///
/// Without them, rows say nothing about the kind, and a search for one kind is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrokerReports {
	/// What is known about each broker, by the market ID of its station, for at most
	/// [`MAX_BROKER_STATIONS`].
	pub stations: BTreeMap<i64, StationBroker>,
	/// How much of the journal was read, in a form of the caller's choice. The search
	/// does not use it. The caller can add it to the answer.
	pub coverage: Value,
}

impl BrokerReports {
	/// The stations whose broker is certainly of the kind.
	#[must_use]
	pub fn verified(
		&self,
		wanted: BrokerType,
		now: DateTime<Utc>,
		max_age: Option<Duration>,
	) -> Vec<i64> {
		self.stations
			.iter()
			.filter(|(_, broker)| judge(&broker.evidence, now, max_age).is_verified(wanted))
			.map(|(id, _)| *id)
			.collect()
	}

	/// What a row of the station `id` says of its broker: `None` if nothing is
	/// known and the station reports no broker.
	pub(crate) fn describe(
		&self,
		id: i64,
		has_service: bool,
		now: DateTime<Utc>,
		max_age: Option<Duration>,
	) -> Option<BrokerDetails> {
		let broker = self.stations.get(&id);
		if broker.is_none() && !has_service {
			return None;
		}
		let broker = broker.cloned().unwrap_or_default();
		let verdict = judge(&broker.evidence, now, max_age);
		Some(BrokerDetails {
			age_hours: verdict.observed_at.map(|at| age_hours(at, now)),
			verdict,
			observed_unlocks: broker.observed_unlocks,
		})
	}

	/// The verdict on the broker of the station `id`, without the reports.
	pub(crate) fn summarize(
		&self,
		id: Option<i64>,
		now: DateTime<Utc>,
		max_age: Option<Duration>,
	) -> BrokerSummary {
		let broker = id.and_then(|id| self.stations.get(&id));
		let evidence = broker.map_or(&[][..], |broker| &broker.evidence);
		let verdict = judge(evidence, now, max_age);
		BrokerSummary {
			broker_type: verdict.broker_type,
			status: verdict.status,
			observed_at: verdict.observed_at,
			contradicted: verdict.contradicted,
			age_hours: verdict.observed_at.map(|at| age_hours(at, now)),
		}
	}
}

/// Why a search for one kind of broker cannot be answered without reports.
pub(crate) const NO_BROKER_TYPES: &str = "no source of broker reports is available to this search, and the galaxy tables do not say which kind of technology broker a station has; search services [\"technology_broker\"] for stations with a broker of either kind and check its catalog in game";

/// Made-up brokers for tests: what a generic search sees (each has the service
/// in its row) and what the journal says of the kind.
#[cfg(test)]
pub(crate) mod fixtures {
	use super::*;
	use BrokerSource::JournalUnlock;
	use BrokerType::{Guardian, Human};

	pub(crate) const NOW: &str = "2026-06-01T00:00:00Z";

	pub(crate) fn report(kind: BrokerType, source: BrokerSource, time: &str) -> BrokerEvidence {
		BrokerEvidence {
			broker_type: kind,
			source,
			observed_at: time.parse().unwrap(),
		}
	}

	/// By station ID, nearest first: an old Guardian report contradicted by a
	/// newer Human one, a broker of unknown kind, a known Human and a known
	/// Guardian broker.
	pub(crate) fn brokers() -> Vec<(i64, &'static str, Vec<BrokerEvidence>)> {
		vec![
			(
				1,
				"stale guardian, newer human",
				vec![
					report(Guardian, JournalUnlock, "2025-01-01T00:00:00Z"),
					report(Human, JournalUnlock, "2026-05-01T00:00:00Z"),
				],
			),
			(2, "generic, kind unknown", vec![]),
			(
				3,
				"known human",
				vec![report(Human, JournalUnlock, "2026-05-20T00:00:00Z")],
			),
			(
				4,
				"known guardian",
				vec![report(Guardian, JournalUnlock, "2026-05-10T00:00:00Z")],
			),
		]
	}

	pub(crate) fn reports() -> BrokerReports {
		let mut stations: BTreeMap<_, _> = brokers()
			.into_iter()
			.filter(|(_, _, evidence)| !evidence.is_empty())
			.map(|(id, _, evidence)| {
				(
					id,
					StationBroker {
						evidence,
						observed_unlocks: Vec::new(),
					},
				)
			})
			.collect();
		stations
			.get_mut(&4)
			.unwrap()
			.observed_unlocks
			.push(ObservedUnlock {
				item: "Int_GuardianFSDBooster_Size1".into(),
				name: Some("Guardian FSD Booster".into()),
				observed_at: "2026-05-10T00:00:00Z".parse().unwrap(),
			});
		BrokerReports {
			stations,
			coverage: serde_json::json!({"source": "fixture"}),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use fixtures::{NOW, report};

	fn at(text: &str) -> DateTime<Utc> {
		text.parse().unwrap()
	}

	fn fixtures() -> Vec<(&'static str, i64, Vec<BrokerEvidence>)> {
		fixtures::brokers()
			.into_iter()
			.map(|(id, name, evidence)| (name, id, evidence))
			.collect()
	}

	#[test]
	fn a_strict_search_finds_only_verified_brokers_of_the_kind() {
		let now = at(NOW);
		let all = fixtures();
		let generic: Vec<_> = all.iter().map(|(name, ..)| *name).collect();
		assert_eq!(generic.len(), 4, "a generic search finds every broker");
		for (wanted, expected) in [
			(BrokerType::Guardian, vec!["known guardian"]),
			(
				BrokerType::Human,
				vec!["stale guardian, newer human", "known human"],
			),
		] {
			let strict: Vec<_> = all
				.iter()
				.filter(|(_, _, evidence)| judge(evidence, now, None).is_verified(wanted))
				.map(|(name, ..)| *name)
				.collect();
			assert_eq!(strict, expected, "{wanted:?}, nearer ones too");
		}
	}

	#[test]
	fn a_newer_report_supersedes_an_older_one_and_says_so() {
		let (_, _, evidence) = &fixtures()[0];
		let verdict = judge(evidence, at(NOW), None);
		assert_eq!(verdict.status, BrokerStatus::Verified);
		assert_eq!(verdict.broker_type, Some(BrokerType::Human));
		assert!(verdict.contradicted);
		assert!(!judge(&fixtures()[3].2, at(NOW), None).contradicted);
		assert!(!verdict.is_verified(BrokerType::Guardian));
		assert_eq!(verdict.observed_at, Some(at("2026-05-01T00:00:00Z")));
		assert_eq!(verdict.evidence.len(), 2, "the old report stays visible");
		assert_eq!(verdict.evidence[1].broker_type, BrokerType::Guardian);
	}

	#[test]
	fn missing_stale_and_conflicting_reports_verify_nothing() {
		let now = at(NOW);
		let unknown = judge(&[], now, None);
		assert_eq!(
			serde_json::to_value(&unknown).unwrap(),
			serde_json::json!({"type": null, "status": "unknown", "observed_at": null,
				"contradicted": false, "evidence": []})
		);
		let day = Duration::from_hours(24);
		let old = [report(
			BrokerType::Guardian,
			BrokerSource::JournalUnlock,
			"2026-05-01T00:00:00Z",
		)];
		let stale = judge(&old, now, Some(day));
		assert_eq!(stale.status, BrokerStatus::Stale);
		assert_eq!(stale.broker_type, Some(BrokerType::Guardian));
		assert!(!stale.is_verified(BrokerType::Guardian));
		assert!(judge(&old, now, Some(day * 60)).is_verified(BrokerType::Guardian));
		let time = "2026-05-30T00:00:00Z";
		let split = [
			report(BrokerType::Guardian, BrokerSource::JournalUnlock, time),
			report(BrokerType::Human, BrokerSource::JournalUnlock, time),
		];
		let conflicting = judge(&split, now, None);
		assert_eq!(conflicting.status, BrokerStatus::Conflicting);
		assert_eq!(conflicting.broker_type, None);
		assert!(!conflicting.contradicted, "conflicting says more");
		for kind in [BrokerType::Guardian, BrokerType::Human] {
			assert!(!conflicting.is_verified(kind));
		}
	}

	#[test]
	fn reports_verify_stations_of_one_kind() {
		let reports = fixtures::reports();
		let now = at(NOW);
		assert_eq!(reports.verified(BrokerType::Guardian, now, None), [4]);
		assert_eq!(reports.verified(BrokerType::Human, now, None), [1, 3]);
		let fortnight = Duration::from_hours(24 * 14);
		assert_eq!(
			reports.verified(BrokerType::Human, now, Some(fortnight)),
			[3]
		);
		assert_eq!(
			reports.verified(BrokerType::Guardian, now, Some(fortnight)),
			[] as [i64; 0]
		);
	}

	#[test]
	fn evidence_keeps_its_source_and_time() {
		let report = report(
			BrokerType::Guardian,
			BrokerSource::JournalUnlock,
			"2026-05-10T00:00:00Z",
		);
		assert_eq!(
			serde_json::to_value(&report).unwrap(),
			serde_json::json!({"type": "guardian", "source": "journal_unlock",
				"observed_at": "2026-05-10T00:00:00Z"})
		);
	}
}
