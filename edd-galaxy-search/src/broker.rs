//! Which kind of technology broker a station has, and how sure that is.
//!
//! Only what the game itself shows says what a broker is: the catalog that the
//! broker offers, or the `BrokerType` of a `TechnologyBroker` journal event, which
//! the game writes when a commander unlocks something there. The economy, the
//! allegiance, the generic `technology_broker` service and modules for sale after
//! an unlock say nothing about it, and neither does a label that somebody copied.
//!
//! No source that the galaxy tables are filled from reports the kind. Station dumps
//! and EDDN `Docked` events list the service only. So every broker is
//! [`BrokerStatus::Unknown`] there, and a search for one kind is refused rather
//! than answered with guesses.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The two kinds of technology broker. They offer different catalogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BrokerType {
	Guardian,
	Human,
}

/// Where a report of the kind came from. Only these count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerSource {
	/// The `BrokerType` of a `TechnologyBroker` journal event.
	JournalUnlock,
	/// The catalog of the broker, seen in game.
	Catalog,
}

/// One report of the kind of a broker.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct BrokerEvidence {
	#[serde(rename = "type")]
	pub broker_type: BrokerType,
	pub source: BrokerSource,
	/// When the game showed it, not when it was received or stored.
	pub observed_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerStatus {
	/// The newest report says so, and none as new says otherwise.
	Verified,
	/// Nobody reported the kind.
	Unknown,
	/// The newest report is older than the search allows.
	Stale,
	/// Reports as new as each other disagree.
	Conflicting,
}

/// What the reports of one broker add up to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrokerVerdict {
	/// The kind that the newest report says, unless they disagree.
	#[serde(rename = "type")]
	pub broker_type: Option<BrokerType>,
	pub status: BrokerStatus,
	/// When the newest report was made.
	pub observed_at: Option<DateTime<Utc>>,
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

/// Adds up the reports of one broker. A report older than `max_age` before `now`
/// does not verify anything.
#[must_use]
pub fn judge(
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
			evidence,
		};
	};
	let at = newest.observed_at;
	let kind = newest.broker_type;
	let agree = evidence
		.iter()
		.take_while(|report| report.observed_at == at)
		.all(|report| report.broker_type == kind);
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
		evidence,
	}
}

/// Why a search for one kind of broker cannot be answered yet.
pub(crate) const NO_BROKER_TYPES: &str = "no stored source reports which kind of technology broker a station has; search services [\"technology_broker\"] for stations with a broker of either kind and check its catalog in game";

#[cfg(test)]
mod tests {
	use super::*;

	fn at(text: &str) -> DateTime<Utc> {
		text.parse().unwrap()
	}

	fn report(kind: BrokerType, source: BrokerSource, time: &str) -> BrokerEvidence {
		BrokerEvidence {
			broker_type: kind,
			source,
			observed_at: at(time),
		}
	}

	const NOW: &str = "2026-06-01T00:00:00Z";

	/// Made-up brokers: what a generic search sees (each has the service) and
	/// what is known of the kind, at different distances.
	fn fixtures() -> Vec<(&'static str, f64, Vec<BrokerEvidence>)> {
		use BrokerSource::{Catalog, JournalUnlock};
		use BrokerType::{Guardian, Human};
		vec![
			(
				"stale guardian, newer human catalog",
				1.0,
				vec![
					report(Guardian, JournalUnlock, "2025-01-01T00:00:00Z"),
					report(Human, Catalog, "2026-05-01T00:00:00Z"),
				],
			),
			("generic, kind unknown", 2.0, vec![]),
			(
				"known human",
				3.0,
				vec![report(Human, Catalog, "2026-05-20T00:00:00Z")],
			),
			(
				"known guardian",
				4.0,
				vec![report(Guardian, JournalUnlock, "2026-05-10T00:00:00Z")],
			),
		]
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
				vec!["stale guardian, newer human catalog", "known human"],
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
	fn a_newer_catalog_supersedes_an_older_label() {
		let (_, _, evidence) = &fixtures()[0];
		let verdict = judge(evidence, at(NOW), None);
		assert_eq!(verdict.status, BrokerStatus::Verified);
		assert_eq!(verdict.broker_type, Some(BrokerType::Human));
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
			serde_json::json!({"type": null, "status": "unknown", "observed_at": null, "evidence": []})
		);
		let day = Duration::from_hours(24);
		let old = [report(
			BrokerType::Guardian,
			BrokerSource::Catalog,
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
			report(BrokerType::Human, BrokerSource::Catalog, time),
		];
		let conflicting = judge(&split, now, None);
		assert_eq!(conflicting.status, BrokerStatus::Conflicting);
		assert_eq!(conflicting.broker_type, None);
		for kind in [BrokerType::Guardian, BrokerType::Human] {
			assert!(!conflicting.is_verified(kind));
		}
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
