//! Private plotted route read model. Journal signals and sampled files retain
//! independent provenance and can arrive in either order.
use crate::read_models::Position;
use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use edd_commander_state::route_journal::{RouteJournal, RouteSignal, RouteSignalKind};
use edd_journal_protocol::{
	CompanionSnapshot,
	route_history::{
		MAX_ROUTE_HISTORY_BYTES, MAX_ROUTE_SNAPSHOTS, ROUTE_HISTORY_FILE, RouteSnapshotHistory,
		RouteSnapshotObservation,
	},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

pub(crate) mod baselines;
pub(crate) mod reconnaissance;

const HISTORY_LIMIT: usize = 64;
const MATCH_SECONDS: i64 = 5;
const PAGE_LIMIT: usize = 64;

pub(crate) fn load(root: &Path, collector: &str) -> anyhow::Result<RouteSnapshotHistory> {
	let path = root.join(ROUTE_HISTORY_FILE);
	if edd_files::entry_absent(&path)? {
		return Ok(RouteSnapshotHistory::default());
	}
	let history: RouteSnapshotHistory = serde_json::from_value(super::companion::load_bounded(
		&path,
		MAX_ROUTE_HISTORY_BYTES,
	)?)?;
	anyhow::ensure!(history.valid(collector), "invalid route snapshot history");
	Ok(history)
}

pub(crate) fn capture(root: &Path, collector: &str, envelope: &Value) -> anyhow::Result<()> {
	let snapshot: CompanionSnapshot = serde_json::from_value(envelope["snapshot"].clone())?;
	if snapshot.name != "NavRoute.json" {
		return Ok(());
	}
	let observation = RouteSnapshotObservation {
		snapshot,
		received_at_unix: envelope["received_at_unix"]
			.as_u64()
			.ok_or_else(|| anyhow::anyhow!("missing route snapshot receipt"))?,
	};
	let Some(file) = FileRoute::parse(&observation) else {
		return Ok(());
	};
	let captured_clock = file.clock == Clock::CollectorCapture;
	let mut history = load(root, collector)?;
	if history.observations.iter().any(|old| {
		old.snapshot.sha256 == observation.snapshot.sha256
			&& (!captured_clock
				|| old.snapshot.captured_at_unix == observation.snapshot.captured_at_unix)
	}) {
		return Ok(());
	}
	history.observations.push(observation);
	loop {
		let bytes = serde_json::to_vec(&history)?;
		if bytes.len() <= MAX_ROUTE_HISTORY_BYTES
			&& history.observations.len() <= MAX_ROUTE_SNAPSHOTS
		{
			super::companion::publish(root, &root.join(ROUTE_HISTORY_FILE), &bytes)?;
			return Ok(());
		}
		history.observations.remove(0);
		history.truncated = true;
	}
}

type Time = DateTime<FixedOffset>;

#[derive(Serialize)]
struct Waypoint {
	star_system: String,
	system_address: String,
	star_pos: [f64; 3],
	star_class: String,
}

fn label(value: &Value, max: usize) -> Option<String> {
	let text = value.as_str()?;
	Some(text.chars().filter(|c| !c.is_control()).take(max).collect())
}

impl Waypoint {
	fn parse(value: &Value) -> Option<Self> {
		Some(Self {
			star_system: label(&value["StarSystem"], 256)?,
			system_address: crate::decimal_address(value.get("SystemAddress"))?,
			star_pos: serde_json::from_value(value["StarPos"].clone()).ok()?,
			star_class: label(&value["StarClass"], 32)?,
		})
	}
}

/// Which clock says when a route was plotted or cleared.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Clock {
	/// The timestamp in the game's route file.
	File,
	/// When the collector read an empty file, which has no timestamp.
	CollectorCapture,
	Journal,
}

struct FileRoute<'a> {
	time: Time,
	timestamp: String,
	clock: Clock,
	observation: &'a RouteSnapshotObservation,
	waypoints: Vec<Waypoint>,
}

impl<'a> FileRoute<'a> {
	fn parse(observation: &'a RouteSnapshotObservation) -> Option<Self> {
		let data: Value = serde_json::from_str(&observation.snapshot.content).ok()?;
		let waypoints: Vec<_> = data["Route"]
			.as_array()?
			.iter()
			.map(Waypoint::parse)
			.collect::<Option<_>>()?;
		let (time, timestamp, clock) = match data.get("timestamp") {
			Some(value) => {
				let timestamp = value.as_str().filter(|time| time.len() <= 64)?.to_owned();
				let time = DateTime::parse_from_rfc3339(&timestamp).ok()?;
				(time, timestamp, Clock::File)
			}
			None if waypoints.is_empty() => {
				let time = DateTime::<Utc>::from_timestamp(
					observation.snapshot.captured_at_unix.try_into().ok()?,
					0,
				)?;
				(
					time.fixed_offset(),
					time.to_rfc3339(),
					Clock::CollectorCapture,
				)
			}
			None => return None,
		};
		Some(Self {
			time,
			timestamp,
			clock,
			observation,
			waypoints,
		})
	}
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
	offset: Option<usize>,
	limit: Option<usize>,
}

impl Page {
	pub(crate) fn valid(&self) -> bool {
		(1..=PAGE_LIMIT).contains(&self.limit.unwrap_or(PAGE_LIMIT))
	}
}

enum Action<'a> {
	Journal(&'a RouteSignal),
	File(FileRoute<'a>),
}

struct Route<'a> {
	plot: Option<&'a RouteSignal>,
	file: Option<FileRoute<'a>>,
	end: Option<(&'static str, String)>,
}

impl FileRoute<'_> {
	/// Tells this plot from every other one.
	fn id(&self) -> String {
		format!("{}:{}", self.timestamp, self.observation.snapshot.sha256)
	}
}

impl Route<'_> {
	fn view(&self, page: Option<&Page>) -> Value {
		let file = self.file.as_ref();
		let waypoints = file.map(|file| file.waypoints.as_slice());
		let digest = file.map(|file| &file.observation.snapshot.sha256);
		let plot_sequence = self.plot.map(|plot| plot.sequence.to_string());
		let mut value = json!({
			"route_id": file.map(FileRoute::id),
			"status": if file.is_some() { "observed" } else { "unobserved" },
			"plotted_at": self.plot.map(|plot| plot.timestamp.as_str())
				.or_else(|| file.map(|file| file.timestamp.as_str())),
			"plot_sequence": plot_sequence,
			"file_timestamp": file.map(|file| &file.timestamp),
			"snapshot_sha256": digest,
			"captured_at_unix": file.map(|file| file.observation.snapshot.captured_at_unix),
			"received_at_unix": file.map(|file| file.observation.received_at_unix),
			"ended_at": self.end.as_ref().map(|(_, time)| time),
			"end_reason": self.end.as_ref().map(|(reason, _)| reason),
			"cleared_at": self.end.as_ref().filter(|(reason, _)| *reason == "cleared").map(|(_, time)| time),
			"waypoint_count": waypoints.map(<[Waypoint]>::len),
			"first_system": waypoints.and_then(|items| items.first()),
			"last_system": waypoints.and_then(|items| items.last()),
		});
		if let Some(page) = page {
			let offset = page.offset.unwrap_or_default();
			let items = waypoints.unwrap_or_default();
			let start = offset.min(items.len());
			let end = start
				.saturating_add(page.limit.unwrap_or(PAGE_LIMIT))
				.min(items.len());
			value["waypoints"] = json!(waypoints.map(|_| &items[start..end]));
			value["page"] = json!({
				"offset": offset,
				"next_offset": (end < items.len()).then_some(end),
			});
		}
		value
	}
}

fn actions<'a>(
	journal: &'a RouteJournal,
	history: &'a RouteSnapshotHistory,
) -> (Vec<Action<'a>>, BTreeMap<u64, FileRoute<'a>>) {
	let mut signals: Vec<_> = journal.signals().collect();
	signals.sort_by_key(|signal| (signal.time, signal.sequence));
	let mut files: Vec<_> = history
		.observations
		.iter()
		.filter_map(FileRoute::parse)
		.collect();
	files.sort_by_key(|file| file.time);
	let mut actions: Vec<_> = signals.iter().copied().map(Action::Journal).collect();
	let mut matched = BTreeMap::new();

	// Pair equal timestamps first, from newest to oldest within the same
	// second. When polling misses a same-second plot, favor the latest plot.
	let mut exact = BTreeMap::<_, Vec<_>>::new();
	let mut exact_clears = std::collections::BTreeSet::new();
	for signal in &signals {
		match signal.kind {
			RouteSignalKind::Plot => exact.entry(signal.time).or_default().push(signal.sequence),
			RouteSignalKind::Clear => {
				exact_clears.insert(signal.time);
			}
		}
	}
	let mut unmatched = Vec::new();
	for file in files.into_iter().rev() {
		if file.waypoints.is_empty() {
			// The journal supplies sequence order for a clear shared by both
			// sources, including a re-plot in the very same second.
			if file.clock != Clock::File || !exact_clears.contains(&file.time) {
				unmatched.push(file);
			}
		} else if let Some(sequence) = exact.get_mut(&file.time).and_then(Vec::pop) {
			matched.insert(sequence, file);
		} else {
			unmatched.push(file);
		}
	}
	let mut empty_file_time = None;
	for file in unmatched.into_iter().rev() {
		if file.waypoints.is_empty() {
			empty_file_time = Some(file.time);
		} else if let Some(plot) = signals.iter().rev().find(|signal| signal.time < file.time)
			&& plot.kind == RouteSignalKind::Plot
			&& file.time - plot.time <= TimeDelta::seconds(MATCH_SECONDS)
			&& empty_file_time.is_none_or(|time| time < plot.time)
			&& let std::collections::btree_map::Entry::Vacant(entry) = matched.entry(plot.sequence)
		{
			entry.insert(file);
			continue;
		}
		actions.push(Action::File(file));
	}

	actions.sort_by_key(|action| match action {
		Action::File(file) if file.waypoints.is_empty() => (file.time, 2, 0),
		Action::File(file) => (file.time, 0, 0),
		Action::Journal(signal) => (signal.time, 1, signal.sequence),
	});
	(actions, matched)
}

/// The plots, the oldest first, and the clear after the last one if there was one.
fn timeline<'a>(
	journal: &'a RouteJournal,
	history: &'a RouteSnapshotHistory,
) -> (Vec<Route<'a>>, Option<Value>) {
	let (actions, mut matched) = actions(journal, history);
	let mut routes: Vec<Route<'_>> = Vec::new();
	let mut cleared = None;
	for action in actions {
		let (timestamp, plot, file, clear_clock) = match action {
			Action::Journal(signal) if signal.kind == RouteSignalKind::Clear => {
				(signal.timestamp.clone(), None, None, Some(Clock::Journal))
			}
			Action::Journal(signal) => (
				signal.timestamp.clone(),
				Some(signal),
				matched.remove(&signal.sequence),
				None,
			),
			Action::File(file) if file.waypoints.is_empty() => {
				(file.timestamp.clone(), None, None, Some(file.clock))
			}
			Action::File(file) => (file.timestamp.clone(), None, Some(file), None),
		};
		if let Some(route) = routes.last_mut().filter(|route| route.end.is_none()) {
			let reason = if clear_clock.is_some() {
				"cleared"
			} else {
				"replotted"
			};
			route.end = Some((reason, timestamp.clone()));
		}
		if let Some(clock) = clear_clock {
			// Prefer the journal marker when the empty file repeats the same clear.
			if cleared.is_none() || clock == Clock::Journal {
				cleared = Some(json!({"timestamp": timestamp, "source": clock}));
			}
		} else {
			routes.push(Route {
				plot,
				file,
				end: None,
			});
			cleared = None;
		}
	}
	(routes, cleared)
}

fn coverage(
	journal: &RouteJournal,
	history: &RouteSnapshotHistory,
	routes: usize,
	position: Position,
) -> Value {
	json!({
		"processed_through": position.processed_through.to_string(),
		"received_through": position.received_through.to_string(),
		"transport_gap": position.transport_gap,
		"history_truncated": journal.truncated() || history.truncated || routes > HISTORY_LIMIT,
	})
}

/// The plot that nothing ended, and what is known about the current route.
fn current<'r, 'a>(
	routes: &'r [Route<'a>],
	cleared: Option<&Value>,
) -> (Option<&'r Route<'a>>, &'static str) {
	let current = routes.last().filter(|route| route.end.is_none());
	let status = match (current, cleared) {
		(Some(route), _) if route.file.is_some() => "active",
		(Some(_), _) => "unobserved",
		(None, Some(_)) => "cleared",
		(None, None) => "never_captured",
	};
	(current, status)
}

pub(crate) fn view(
	journal: &RouteJournal,
	history: &RouteSnapshotHistory,
	page: Option<&Page>,
	position: Position,
) -> Value {
	let (routes, cleared) = timeline(journal, history);
	let coverage = coverage(journal, history, routes.len(), position);
	if let Some(page) = page {
		let (current, status) = current(&routes, cleared.as_ref());
		json!({
			"status": status,
			"route": current.map(|route| route.view(Some(page))),
			"clear": cleared,
			"coverage": coverage,
		})
	} else {
		let routes: Vec<_> = routes
			.iter()
			.rev()
			.take(HISTORY_LIMIT)
			.map(|route| route.view(None))
			.collect();
		json!({"routes": routes, "limit": HISTORY_LIMIT, "coverage": coverage})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Everything up to a record was received and read.
	fn at(sequence: u64) -> Position {
		Position::at(sequence, sequence, false)
	}
	use sha2::{Digest, Sha256};

	#[test]
	fn history_bounds_and_unmatched_evidence_are_explicit() {
		let root = tempfile::tempdir().unwrap();
		let mut journal = RouteJournal::default();
		for sequence in 1..=130 {
			let time = DateTime::<Utc>::from_timestamp(sequence * 10, 0)
				.unwrap()
				.to_rfc3339();
			journal.apply(
				&json!({"event":"NavRoute", "timestamp":time}),
				sequence.try_into().unwrap(),
			);
			let content = json!({"timestamp":time,"Route":[
				{"StarSystem":"Synthetic destination","SystemAddress":42,"StarPos":[0,0,0],"StarClass":"G"}
			]})
			.to_string();
			let snapshot = CompanionSnapshot {
				schema_version: 1,
				collector_id: "synthetic".to_owned(),
				name: "NavRoute.json".to_owned(),
				captured_at_unix: 1500,
				sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
				content,
			};
			capture(
				root.path(),
				"synthetic",
				&json!({"snapshot":snapshot,"received_at_unix":1501}),
			)
			.unwrap();
		}
		let history = load(root.path(), "synthetic").unwrap();
		assert_eq!(history.observations.len(), MAX_ROUTE_SNAPSHOTS);
		assert_eq!(
			journal.signals().count(),
			edd_commander_state::route_journal::ROUTE_SIGNAL_LIMIT
		);
		let report = view(&journal, &history, None, at(130));
		assert_eq!(report["routes"].as_array().unwrap().len(), HISTORY_LIMIT);
		assert_eq!(report["coverage"]["history_truncated"], true);
		assert_eq!(report["routes"][0]["plot_sequence"], "130");
		assert_eq!(report["routes"][63]["plot_sequence"], "67");

		journal.apply(
			&json!({"event":"NavRoute","timestamp":"1970-01-01T01:00:00Z"}),
			131,
		);
		let page = Page::default();
		let current = view(&journal, &history, Some(&page), at(131));
		assert_eq!(current["status"], "unobserved");
		assert!(current["route"]["waypoint_count"].is_null());
	}

	fn file(root: &Path, timestamp: &str, targets: &[&str], captured_at_unix: u64) {
		let route: Vec<_> = targets
			.iter()
			.map(|target| json!({"StarSystem":target,"SystemAddress":u64::MAX,"StarPos":[0,0,0],"StarClass":"K"}))
			.collect();
		let content = json!({"timestamp":timestamp,"Route":route}).to_string();
		let snapshot = CompanionSnapshot {
			schema_version: 1,
			collector_id: "synthetic".to_owned(),
			name: "NavRoute.json".to_owned(),
			captured_at_unix,
			sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
			content,
		};
		capture(
			root,
			"synthetic",
			&json!({"snapshot":snapshot,"received_at_unix":captured_at_unix}),
		)
		.unwrap();
	}

	fn routes(report: &Value) -> Vec<(Value, Value, Value)> {
		report["routes"]
			.as_array()
			.unwrap()
			.iter()
			.map(|route| {
				(
					route["status"].clone(),
					route["plotted_at"].clone(),
					route["end_reason"].clone(),
				)
			})
			.collect()
	}

	#[test]
	fn late_files_match_only_within_the_window() {
		let mut journal = RouteJournal::default();
		journal.apply(
			&json!({"event":"NavRoute","timestamp":"2026-01-01T00:00:00Z"}),
			1,
		);
		let within = tempfile::tempdir().unwrap();
		file(within.path(), "2026-01-01T00:00:05Z", &["A"], 10);
		let report = view(
			&journal,
			&load(within.path(), "synthetic").unwrap(),
			None,
			at(1),
		);
		assert_eq!(
			routes(&report),
			[(
				json!("observed"),
				json!("2026-01-01T00:00:00Z"),
				Value::Null
			)]
		);
		assert_eq!(report["routes"][0]["plot_sequence"], "1");

		let outside = tempfile::tempdir().unwrap();
		file(outside.path(), "2026-01-01T00:00:06Z", &["A"], 10);
		let report = view(
			&journal,
			&load(outside.path(), "synthetic").unwrap(),
			None,
			at(1),
		);
		assert_eq!(
			routes(&report),
			[
				(
					json!("observed"),
					json!("2026-01-01T00:00:06Z"),
					Value::Null
				),
				(
					json!("unobserved"),
					json!("2026-01-01T00:00:00Z"),
					json!("replotted")
				),
			]
		);
	}

	#[test]
	fn backfilled_signals_order_by_source_time() {
		let root = tempfile::tempdir().unwrap();
		file(root.path(), "2026-01-01T00:00:00Z", &["A"], 10);
		file(root.path(), "2026-01-01T00:01:00Z", &["B"], 70);
		let history = load(root.path(), "synthetic").unwrap();
		let events = [
			json!({"event":"NavRoute","timestamp":"2026-01-01T00:00:00Z"}),
			json!({"event":"NavRoute","timestamp":"2026-01-01T00:01:00Z"}),
			json!({"event":"NavRouteClear","timestamp":"2026-01-01T00:02:00Z"}),
		];
		let mut forward = RouteJournal::default();
		let mut backfilled = RouteJournal::default();
		for (sequence, event) in (1..).zip(&events) {
			forward.apply(event, sequence);
		}
		for (sequence, event) in (1..).zip(events.iter().rev()) {
			backfilled.apply(event, sequence);
		}
		let expected = [
			(
				json!("observed"),
				json!("2026-01-01T00:01:00Z"),
				json!("cleared"),
			),
			(
				json!("observed"),
				json!("2026-01-01T00:00:00Z"),
				json!("replotted"),
			),
		];
		for journal in [&forward, &backfilled] {
			let report = view(journal, &history, None, at(3));
			assert_eq!(routes(&report), expected);
			let current = view(journal, &history, Some(&Page::default()), at(3));
			assert_eq!(current["status"], "cleared");
		}
	}

	#[test]
	fn an_empty_file_alone_is_cleared_not_never_captured() {
		let root = tempfile::tempdir().unwrap();
		file(root.path(), "2026-01-01T00:00:00Z", &[], 10);
		let history = load(root.path(), "synthetic").unwrap();
		let page = Page::default();
		let report = view(&RouteJournal::default(), &history, Some(&page), at(0));
		assert_eq!(report["status"], "cleared");
		assert_eq!(
			report["clear"],
			json!({"timestamp":"2026-01-01T00:00:00Z","source":"file"})
		);
		assert!(report["route"].is_null());
	}
}
