//! The kind of technology broker at stations where this commander unlocked
//! something, from their own `TechnologyBroker` journal events.
//!
//! The game writes the event, with `BrokerType`, `MarketID` and `ItemsUnlocked`,
//! only when the commander unlocks something. So it says nothing about brokers
//! where nobody unlocked anything, and an unlock is no promise of what the broker
//! offers now. The index stays in memory, rebuilt from the processed journal
//! prefix like the other read models. Nothing of it is written to the public
//! galaxy tables, and only the station IDs of verified brokers reach a galaxy
//! query, as bound parameters.
use chrono::{DateTime, Utc};
use edd_galaxy_search::{
	BrokerEvidence, BrokerReports, BrokerSource, BrokerType, ObservedUnlock, StationBroker,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};

/// Stations kept. Unlocks happen at few, so this is far more than a journal has.
/// A strict station search reads this many stations by ID at most.
pub(crate) const MAX_STATIONS: usize = edd_galaxy_search::MAX_BROKER_STATIONS;
/// Reports of the kind kept for each station, the newest.
pub(crate) const MAX_REPORTS: usize = 16;
/// Unlocked items kept for each station, the newest.
pub(crate) const MAX_UNLOCKS: usize = 64;
/// Items read from one event.
const MAX_EVENT_ITEMS: usize = 32;
/// Longest symbol or name kept.
const MAX_TEXT: usize = 128;

/// Counts over the whole journal since the last reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Omissions {
	/// Events without a readable `MarketID` or `timestamp`. They changed nothing.
	invalid_events: u64,
	/// Events whose `BrokerType` is neither guardian nor human. Not evidence.
	unrecognized_broker_types: u64,
	/// Stations left out because the bound was full.
	stations: u64,
	/// Older reports and unlocks that the bounds for a station left out.
	older_reports: u64,
	older_unlocks: u64,
	/// Items too long or too many in one event.
	items: u64,
	/// Market IDs that do not fit a galaxy station ID.
	market_ids_out_of_range: u64,
	/// Journal lines that could not be read as an event.
	unreadable_lines: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct Report {
	kind: BrokerType,
	observed_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Station {
	/// The newest last.
	reports: VecDeque<Report>,
	/// The newest last.
	unlocks: VecDeque<ObservedUnlock>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Brokers {
	stations: BTreeMap<u64, Station>,
	/// The latest record that may have held a report which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

fn text(value: &Value) -> Option<String> {
	value
		.as_str()
		.filter(|text| !text.is_empty() && text.len() <= MAX_TEXT)
		.map(str::to_owned)
}

impl Brokers {
	/// Applies one journal event. Other kinds change nothing.
	pub(crate) fn apply(&mut self, event: &Value, sequence: u64) {
		match event["event"].as_str() {
			Some("TechnologyBroker") => {
				if self.report(event).is_none() {
					self.omissions.invalid_events += 1;
					self.missed = Some(sequence);
				}
			}
			// Another commander, or the same one starting over, unlocked nothing yet.
			Some("ClearSavedGame" | "NewCommander") => *self = Self::default(),
			Some(_) => {}
			None => self.unreadable_line(sequence),
		}
	}

	/// Counts a journal line that holds no readable event. It may have been a
	/// report of a broker.
	pub(crate) fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	fn report(&mut self, event: &Value) -> Option<()> {
		let market = event["MarketID"].as_u64()?;
		let observed_at: DateTime<Utc> = event["timestamp"].as_str()?.parse().ok()?;
		let kind = match event["BrokerType"].as_str().map(str::to_ascii_lowercase) {
			Some(kind) if kind == "guardian" => BrokerType::Guardian,
			Some(kind) if kind == "human" => BrokerType::Human,
			_ => {
				self.omissions.unrecognized_broker_types += 1;
				return Some(());
			}
		};
		if !self.stations.contains_key(&market) && self.stations.len() >= MAX_STATIONS {
			self.omissions.stations += 1;
			return Some(());
		}
		let items: &[Value] = event["ItemsUnlocked"].as_array().map_or(&[], Vec::as_slice);
		let mut unlocks = Vec::new();
		for item in items {
			match text(&item["Name"]) {
				Some(symbol) if unlocks.len() < MAX_EVENT_ITEMS => unlocks.push(ObservedUnlock {
					item: symbol,
					name: text(&item["Name_Localised"]),
					observed_at,
				}),
				_ => self.omissions.items += 1,
			}
		}
		let station = self.stations.entry(market).or_default();
		station.reports.push_back(Report { kind, observed_at });
		if station.reports.len() > MAX_REPORTS {
			station.reports.pop_front();
			self.omissions.older_reports += 1;
		}
		for unlock in unlocks {
			station.unlocks.push_back(unlock);
			if station.unlocks.len() > MAX_UNLOCKS {
				station.unlocks.pop_front();
				self.omissions.older_unlocks += 1;
			}
		}
		Some(())
	}

	/// The reports, for a station search, with how far they go.
	pub(crate) fn reports(&self, processed: u64, received: u64, gap: bool) -> BrokerReports {
		let mut out_of_range = 0;
		let mut stations = BTreeMap::new();
		for (market, station) in &self.stations {
			let Ok(id) = i64::try_from(*market) else {
				out_of_range += 1;
				continue;
			};
			let evidence = station
				.reports
				.iter()
				.rev()
				.map(|report| BrokerEvidence {
					broker_type: report.kind,
					source: BrokerSource::JournalUnlock,
					observed_at: report.observed_at,
				})
				.collect();
			let observed_unlocks = station.unlocks.iter().rev().cloned().collect();
			stations.insert(
				id,
				StationBroker {
					evidence,
					observed_unlocks,
				},
			);
		}
		let omitted = Omissions {
			market_ids_out_of_range: out_of_range,
			..self.omissions
		};
		BrokerReports {
			stations,
			coverage: json!({
				"source": "this commander's TechnologyBroker journal events since the last reset",
				"stations": self.stations.len(),
				"processed_through": processed.to_string(),
				"received_through": received.to_string(),
				"transport_gap": gap,
				"reports_may_be_missing": gap
					|| self.missed.is_some()
					|| omitted.stations > 0
					|| omitted.older_reports > 0
					|| omitted.market_ids_out_of_range > 0,
				"omitted": omitted,
				"limits": {"stations": MAX_STATIONS, "reports": MAX_REPORTS, "unlocks": MAX_UNLOCKS},
				"caveat": "The journal reports a broker's kind only where this commander unlocked something. Other brokers are unknown, not absent. observed_unlocks lists what was unlocked and when, not what the broker or Outfitting offers now.",
			}),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn event(kind: &str, market: u64, time: &str, items: &[&str]) -> Value {
		let items: Vec<_> = items
			.iter()
			.map(|name| json!({"Name": name, "Name_Localised": format!("{name} (localised)")}))
			.collect();
		json!({"timestamp": time, "event": "TechnologyBroker", "BrokerType": kind,
			"MarketID": market, "ItemsUnlocked": items, "Commodities": [], "Materials": []})
	}

	fn apply(brokers: &mut Brokers, events: &[Value]) {
		for (sequence, event) in events.iter().enumerate() {
			brokers.apply(event, sequence as u64 + 1);
		}
	}

	#[test]
	fn unlocks_report_the_kind_of_broker_by_station() {
		let mut brokers = Brokers::default();
		apply(
			&mut brokers,
			&[
				event(
					"guardian",
					4,
					"2026-05-10T00:00:00Z",
					&["Int_GuardianFSDBooster_Size1"],
				),
				event("Guardian", 1, "2025-01-01T00:00:00Z", &[]),
				event(
					"human",
					1,
					"2026-05-01T00:00:00Z",
					&["Int_Engineered_FSD_V1"],
				),
				json!({"event": "Docked", "MarketID": 9}),
			],
		);
		let reports = brokers.reports(4, 4, false);
		let now = "2026-06-01T00:00:00Z".parse().unwrap();
		assert_eq!(reports.verified(BrokerType::Guardian, now, None), [4]);
		assert_eq!(reports.verified(BrokerType::Human, now, None), [1]);
		let first = &reports.stations[&1];
		assert_eq!(first.evidence.len(), 2);
		assert_eq!(
			first.evidence[0].broker_type,
			BrokerType::Human,
			"newest first"
		);
		assert_eq!(first.evidence[0].source, BrokerSource::JournalUnlock);
		let unlock = &reports.stations[&4].observed_unlocks[0];
		assert_eq!(unlock.item, "Int_GuardianFSDBooster_Size1");
		assert_eq!(
			unlock.name.as_deref(),
			Some("Int_GuardianFSDBooster_Size1 (localised)")
		);
		assert!(!reports.stations.contains_key(&9));
		assert_eq!(reports.coverage["reports_may_be_missing"], false);
		assert_eq!(reports.coverage["stations"], 2);
	}

	#[test]
	fn other_kinds_and_broken_events_are_not_evidence() {
		let mut brokers = Brokers::default();
		let mut no_market = event("guardian", 1, "2026-05-10T00:00:00Z", &[]);
		no_market["MarketID"] = json!(null);
		let mut no_time = event("guardian", 1, "2026-05-10T00:00:00Z", &[]);
		no_time["timestamp"] = json!("yesterday");
		apply(
			&mut brokers,
			&[
				event("thargoid", 2, "2026-05-10T00:00:00Z", &[]),
				no_market,
				no_time,
			],
		);
		let reports = brokers.reports(3, 3, false);
		assert!(reports.stations.is_empty());
		assert_eq!(reports.coverage["omitted"]["invalid_events"], 2);
		assert_eq!(reports.coverage["omitted"]["unrecognized_broker_types"], 1);
		assert_eq!(reports.coverage["reports_may_be_missing"], true);
	}

	#[test]
	fn a_reset_forgets_and_gaps_are_reported() {
		let mut brokers = Brokers::default();
		apply(
			&mut brokers,
			&[
				event("guardian", 4, "2026-05-10T00:00:00Z", &[]),
				json!({"event": "NewCommander", "Name": "Synthetic"}),
			],
		);
		assert!(brokers.reports(2, 2, false).stations.is_empty());
		assert_eq!(brokers, Brokers::default(), "nothing of the old commander");
		brokers.apply(&event("guardian", 4, "2026-05-10T00:00:00Z", &[]), 3);
		let gap = brokers.reports(3, 5, true);
		assert_eq!(gap.coverage["transport_gap"], true);
		assert_eq!(gap.coverage["reports_may_be_missing"], true);
		brokers.unreadable_line(6);
		let unreadable = brokers.reports(6, 6, false);
		assert_eq!(unreadable.coverage["reports_may_be_missing"], true);
		assert_eq!(unreadable.coverage["omitted"]["unreadable_lines"], 1);
	}

	#[test]
	fn the_index_is_bounded() {
		let mut brokers = Brokers::default();
		let time = "2026-05-10T00:00:00Z";
		let many: Vec<String> = (0..MAX_EVENT_ITEMS + 2)
			.map(|n| format!("Item{n}"))
			.collect();
		let many: Vec<&str> = many.iter().map(String::as_str).collect();
		let mut events: Vec<_> = (0..=MAX_REPORTS)
			.map(|_| event("human", 1, time, &many))
			.collect();
		events.extend((0..MAX_STATIONS).map(|market| event("human", market as u64 + 2, time, &[])));
		events.push(event("human", u64::MAX, time, &[]));
		apply(&mut brokers, &events);
		let reports = brokers.reports(1, 1, false);
		assert_eq!(reports.stations.len(), MAX_STATIONS);
		assert_eq!(reports.stations[&1].evidence.len(), MAX_REPORTS);
		assert_eq!(reports.stations[&1].observed_unlocks.len(), MAX_UNLOCKS);
		let omitted = &reports.coverage["omitted"];
		let events = MAX_REPORTS + 1;
		assert_eq!(omitted["items"], 2 * events);
		assert_eq!(omitted["older_reports"], 1);
		assert_eq!(
			omitted["older_unlocks"],
			MAX_EVENT_ITEMS * events - MAX_UNLOCKS
		);
		assert_eq!(omitted["stations"], 2);
		assert_eq!(reports.coverage["reports_may_be_missing"], true);
		assert_eq!(reports.coverage["limits"]["stations"], MAX_STATIONS);
	}

	#[test]
	fn a_dropped_older_report_may_have_contradicted() {
		let mut brokers = Brokers::default();
		let mut events = vec![event("guardian", 1, "2025-01-01T00:00:00Z", &[])];
		events.extend((0..MAX_REPORTS).map(|_| event("human", 1, "2026-05-01T00:00:00Z", &[])));
		apply(&mut brokers, &events);
		let reports = brokers.reports(17, 17, false);
		let station = &reports.stations[&1];
		assert!(
			station
				.evidence
				.iter()
				.all(|report| report.broker_type == BrokerType::Human),
			"the guardian report is gone"
		);
		assert_eq!(reports.coverage["omitted"]["older_reports"], 1);
		assert_eq!(reports.coverage["reports_may_be_missing"], true);
	}

	#[test]
	fn market_ids_beyond_station_ids_are_counted() {
		let mut brokers = Brokers::default();
		brokers.apply(&event("guardian", u64::MAX, "2026-05-10T00:00:00Z", &[]), 1);
		let reports = brokers.reports(1, 1, false);
		assert!(reports.stations.is_empty());
		assert_eq!(reports.coverage["omitted"]["market_ids_out_of_range"], 1);
		assert_eq!(reports.coverage["reports_may_be_missing"], true);
	}
}
