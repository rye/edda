use crate::{
	Artifact, Progress,
	storage::{atomic, load},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Days, NaiveTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

type Instant = DateTime<Utc>;
const TOLERANCE: TimeDelta = TimeDelta::minutes(15);

/// The latest scheduled 22:00 UTC cutoff at or before publication.
pub fn cutoff(published: Instant) -> Instant {
	let scheduled = published
		.date_naive()
		.and_time(NaiveTime::from_hms_opt(22, 0, 0).unwrap())
		.and_utc();
	if scheduled > published {
		return scheduled
			.checked_sub_days(Days::new(1))
			.unwrap_or(Instant::MIN_UTC);
	}
	scheduled
}

pub fn window_start(kind: &str, cutoff: Instant) -> Option<Instant> {
	let days = match kind {
		"full" => 0,
		"day" => 1,
		"week" => 7,
		"month" => 30,
		_ => return None,
	};
	cutoff.checked_sub_days(Days::new(days))
}

pub fn joins(start: Instant, end: Instant) -> bool {
	start - end <= TOLERANCE
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Generation {
	pub kind: String,
	pub source_url: String,
	pub etag: String,
	pub artifact: String,
	pub cutoff: Instant,
	pub observed_data_cutoff: Option<Instant>,
	pub complete: bool,
}

#[derive(Default, Serialize)]
pub struct Chain<'a> {
	pub anchor: Option<&'a Generation>,
	pub baseline_status: &'static str,
	pub incomplete_baseline: Option<&'a Generation>,
	pub continuous_since: Option<Instant>,
	pub covered_until: Option<Instant>,
	pub gaps: Vec<Gap>,
	pub legacy_watermark: Option<Instant>,
}

#[derive(Serialize)]
pub struct Gap {
	pub from: Instant,
	pub until: Instant,
}

impl<'a> Chain<'a> {
	pub fn from_generations(generations: &'a [Generation]) -> Self {
		let mut chain = Self::default();
		let latest = |kind: &str, complete| {
			generations
				.iter()
				.filter(|g| g.kind == kind && g.complete == complete)
				.max_by_key(|g| g.cutoff)
		};
		chain.anchor = latest("full", true);
		chain.incomplete_baseline = latest("full", false);
		chain.legacy_watermark = latest("legacy", false).map(|g| g.cutoff);
		let mut windows: Vec<_> = generations
			.iter()
			.filter(|g| g.complete)
			.filter_map(|g| Some((window_start(&g.kind, g.cutoff)?, g.cutoff)))
			.collect();
		windows.sort_unstable();
		for (start, end) in windows {
			if let Some(previous) = chain.covered_until {
				if !joins(start, previous) {
					chain.gaps.push(Gap {
						from: previous,
						until: start,
					});
					chain.continuous_since = Some(start);
				}
			} else {
				chain.continuous_since = Some(start);
			}
			chain.covered_until = Some(
				chain
					.covered_until
					.map_or(end, |previous| previous.max(end)),
			);
		}
		chain.baseline_status = if chain
			.anchor
			.is_some_and(|a| Some(a.cutoff) >= chain.continuous_since)
		{
			"anchored"
		} else if chain.incomplete_baseline.is_some() {
			"baseline incomplete"
		} else {
			"unanchored"
		};
		chain
	}
}

pub fn newest_observation(value: &Value) -> Option<Instant> {
	match value {
		Value::Object(fields) => fields
			.iter()
			.filter_map(|(key, value)| {
				if matches!(key.as_str(), "date" | "updateTime") {
					value.as_str().and_then(|raw| {
						DateTime::parse_from_rfc3339(raw)
							.or_else(|_| {
								DateTime::parse_from_rfc3339(&format!("{}Z", raw.replace(' ', "T")))
							})
							.ok()
							.map(|time| time.with_timezone(&Utc))
					})
				} else {
					newest_observation(value)
				}
			})
			.max(),
		Value::Array(items) => items.iter().filter_map(newest_observation).max(),
		_ => None,
	}
}

const FILE: &str = "spansh-coverage.json";

#[derive(Default, Serialize, Deserialize)]
pub struct State {
	scope_hash: String,
	pub generations: Vec<Generation>,
	#[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
	pub superseded_bootstraps: std::collections::BTreeSet<String>,
	/// Older binaries read only this field, so it mirrors the first accepted gap.
	#[serde(default)]
	accepted_gap: Option<AcceptedGap>,
	#[serde(default)]
	accepted_gaps: Vec<AcceptedGap>,
}

#[derive(Clone, Serialize, Deserialize)]
struct AcceptedGap {
	start: Instant,
	end: Instant,
	accepted_by_operator: bool,
}

impl State {
	pub fn exists(root: &Path) -> Result<bool> {
		Ok(root.join(FILE).try_exists()? || root.join("coverage.json").try_exists()?)
	}

	pub fn load(root: &Path, scope: &str) -> Result<Self> {
		let path = root.join(FILE);
		if path.try_exists()? {
			let mut state: Self = load(&path)?;
			let first = state.accepted_gap.take();
			if state.accepted_gaps.is_empty() {
				state.accepted_gaps.extend(first);
			}
			ensure!(state.scope_hash == scope, "Spansh chain scope changed");
			return Ok(state);
		}
		let mut state = Self {
			scope_hash: scope.into(),
			..Self::default()
		};
		let legacy = root.join("coverage.json");
		if legacy.try_exists()? {
			state.generations.push(Generation {
				kind: "legacy".into(),
				source_url: String::new(),
				etag: String::new(),
				artifact: String::new(),
				cutoff: load(&legacy)?,
				observed_data_cutoff: None,
				complete: false,
			});
		}
		Ok(state)
	}

	pub fn status(&self) -> Value {
		json!({"scope_hash":self.scope_hash,
			"chain":Chain::from_generations(&self.generations),
			"accepted_gap":self.accepted_gaps.first(),"accepted_gaps":self.accepted_gaps})
	}

	pub fn local_status(&self, root: &Path) -> Result<Value> {
		let mut status = self.status();
		let path = root.join("maintenance.json");
		if path.try_exists()? {
			let maintenance: Value = load(&path)?;
			let chain = Chain::from_generations(&self.generations);
			if let Some(broken) = maintenance
				.get("broken_chain")
				.filter(|value| !value.is_null())
				&& broken["previous_end"] == json!(chain.covered_until.or(chain.legacy_watermark))
			{
				status["broken_chain"] = broken.clone();
			}
		}
		Ok(status)
	}
}

#[derive(Clone, Copy)]
pub enum MonthMode {
	Normal,
	Bootstrap,
	Rebootstrap,
}

pub fn record(root: &Path, a: &Artifact, progress: &Progress, mode: MonthMode) -> Result<()> {
	let mut state = State::load(root, &progress.scope_hash)?;
	let cutoff = cutoff(a.coverage_end);
	if progress.complete {
		state.superseded_bootstraps.remove(&a.id());
	}
	if a.kind == "month" && progress.complete {
		let chain = Chain::from_generations(&state.generations);
		let start = match mode {
			MonthMode::Bootstrap if chain.covered_until.is_none() => Some(DateTime::UNIX_EPOCH),
			MonthMode::Rebootstrap => chain
				.covered_until
				.or_else(|| chain.legacy_watermark.map(|_| DateTime::UNIX_EPOCH)),
			_ => None,
		};
		if matches!(mode, MonthMode::Bootstrap) {
			state.superseded_bootstraps.extend(
				state
					.generations
					.iter()
					.filter(|g| {
						g.kind == "month"
							&& !g.complete
							&& g.source_url == a.url
							&& g.etag != a.etag
					})
					.map(|g| g.artifact.clone()),
			);
		}
		let end = window_start("month", cutoff).context("month window out of range")?;
		if let Some(start) = start.filter(|&start| !joins(end, start)) {
			eprintln!("Accepted Spansh coverage gap from {start} to {end}");
			state.accepted_gaps.push(AcceptedGap {
				start,
				end,
				accepted_by_operator: true,
			});
		}
	}
	let observed = progress
		.observed_data_cutoff
		.filter(|_| progress.observation_scan_start == Some(1));
	if let Some(g) = state
		.generations
		.iter_mut()
		.find(|g| g.kind == a.kind && g.source_url == a.url && g.etag == a.etag)
	{
		if progress.complete {
			g.artifact = a.id();
		}
		g.complete |= progress.complete;
		g.observed_data_cutoff = g.observed_data_cutoff.max(observed);
	} else {
		state.generations.push(Generation {
			kind: a.kind.clone(),
			source_url: a.url.clone(),
			etag: a.etag.clone(),
			artifact: a.id(),
			cutoff,
			observed_data_cutoff: observed,
			complete: progress.complete,
		});
	}
	state.accepted_gap = state.accepted_gaps.first().cloned();
	atomic(&root.join(FILE), &state)
}

#[derive(Debug, Serialize)]
pub struct BrokenChain {
	previous_end: Option<Instant>,
	month_start: Option<Instant>,
	gap_seconds: Option<i64>,
	recovery_command: &'static str,
}

impl std::fmt::Display for BrokenChain {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(
			f,
			"broken Spansh coverage chain; no rolling tier bridges it. Run {}",
			self.recovery_command
		)
	}
}

impl std::error::Error for BrokenChain {}

pub fn select<'a>(
	artifacts: &'a [Artifact],
	generations: &[Generation],
	allow_full: bool,
	mode: MonthMode,
) -> Result<Option<&'a Artifact>> {
	let chain = Chain::from_generations(generations);
	let end = chain.covered_until;
	let mut has_newer = false;
	let mut full: Option<&Artifact> = None;
	let mut month: Option<&Artifact> = None;
	let mut rolling: Option<(&Artifact, i64, DateTime<Utc>)> = None;
	for a in artifacts {
		let cutoff = cutoff(a.coverage_end);
		let Some(start) = window_start(&a.kind, cutoff) else {
			continue;
		};
		if end.is_some_and(|t| cutoff <= t)
			|| generations.iter().any(|g| {
				g.complete && g.kind == a.kind && g.source_url == a.url && g.etag == a.etag
			}) {
			continue;
		}
		has_newer = true;
		if a.kind == "full" {
			if full.is_none_or(|f| f.coverage_end < a.coverage_end) {
				full = Some(a);
			}
			continue;
		}
		if a.kind == "month" && month.is_none_or(|m| m.coverage_end < a.coverage_end) {
			month = Some(a);
		}
		let days = (cutoff - start).num_days();
		if end.is_some_and(|t| joins(start, t))
			&& rolling
				.is_none_or(|(_, best, latest)| days < best || (days == best && cutoff > latest))
		{
			rolling = Some((a, days, cutoff));
		}
	}
	if matches!(mode, MonthMode::Rebootstrap) {
		let previous = end.or(chain.legacy_watermark)
			.context("re-bootstrap requires an existing chain or legacy watermark; use --bootstrap month for a fresh root")?;
		ensure!(
			rolling.is_none(),
			"re-bootstrap refused: a rolling tier can extend the continuous chain"
		);
		let candidate = month.context("re-bootstrap requires a newer month snapshot")?;
		let start = window_start("month", cutoff(candidate.coverage_end))
			.context("month window out of range")?;
		ensure!(
			end.is_none() || !joins(start, previous),
			"re-bootstrap refused: the month window overlaps the previous coverage watermark"
		);
		return Ok(Some(candidate));
	}
	if !has_newer {
		return Ok(None);
	}
	if let Some((a, _, _)) = rolling {
		return Ok(Some(a));
	}
	if matches!(mode, MonthMode::Bootstrap) && end.is_none() && month.is_some() {
		return Ok(month);
	}
	if allow_full && full.is_some() {
		return Ok(full);
	}
	let previous_end = end.or(chain.legacy_watermark);
	let month_start = month.and_then(|a| window_start("month", cutoff(a.coverage_end)));
	Err(BrokenChain {
		previous_end,
		month_start,
		gap_seconds: previous_end
			.zip(month_start)
			.map(|(end, start)| (start - end).num_seconds().max(0)),
		recovery_command: if previous_end.is_some() {
			"maintain --rebootstrap month --once"
		} else {
			"maintain --bootstrap month --once"
		},
	}
	.into())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn publication(day: i64) -> DateTime<Utc> {
		"2026-12-12T04:39:29Z".parse::<DateTime<Utc>>().unwrap() + TimeDelta::days(day)
	}

	fn artifact(kind: &str, day: i64) -> Artifact {
		Artifact {
			url: format!("https://example.test/{kind}"),
			bytes: 1,
			sha256: None,
			etag: format!("\"{day}\""),
			encoding: "gzip".into(),
			kind: kind.into(),
			coverage_start: DateTime::UNIX_EPOCH,
			coverage_end: publication(day),
		}
	}

	fn generation(artifact: &Artifact, complete: bool) -> Generation {
		Generation {
			kind: artifact.kind.clone(),
			source_url: artifact.url.clone(),
			etag: artifact.etag.clone(),
			artifact: artifact.id(),
			cutoff: cutoff(artifact.coverage_end),
			observed_data_cutoff: None,
			complete,
		}
	}

	#[test]
	fn spansh_chain_selects_smallest_tier_and_rejects_broken_chain() -> Result<()> {
		let mut generations = vec![generation(&artifact("full", 0), true)];
		for day in 1..=3 {
			let list = ["full", "month", "week", "day"].map(|tier| artifact(tier, day));
			let selected = select(&list, &generations, false, MonthMode::Normal)?.unwrap();
			assert_eq!(selected.kind, "day");
			generations.push(generation(selected, true));
			assert!(select(&list, &generations, false, MonthMode::Normal)?.is_none());
		}
		let chain = Chain::from_generations(&generations);
		assert_eq!(chain.continuous_since, Some(cutoff(publication(0))));
		assert_eq!(chain.covered_until, Some(cutoff(publication(3))));
		assert!(chain.gaps.is_empty());
		assert_eq!(chain.baseline_status, "anchored");

		for (new_day, tier) in [(5, "week"), (13, "month")] {
			let list = ["full", "month", "week", "day"].map(|kind| artifact(kind, new_day));
			assert_eq!(
				select(&list, &generations, false, MonthMode::Normal)?
					.unwrap()
					.kind,
				tier
			);
		}
		let list = ["full", "day", "week", "month"].map(|kind| artifact(kind, 43));
		assert!(
			select(&list, &generations, false, MonthMode::Normal)
				.unwrap_err()
				.to_string()
				.contains("broken Spansh coverage chain")
		);
		assert_eq!(
			select(&list, &generations, true, MonthMode::Normal)?
				.unwrap()
				.kind,
			"full"
		);

		let mut repeated = artifact("day", 4);
		repeated.etag = artifact("day", 1).etag;
		assert!(select(&[repeated], &generations, false, MonthMode::Normal)?.is_none());
		Ok(())
	}

	#[test]
	fn spansh_chain_reports_incomplete_baseline_and_healable_gaps() {
		let full = artifact("full", 0);
		let mut generations = vec![
			generation(&full, false),
			generation(&artifact("day", 1), true),
		];
		let partial = Chain::from_generations(&generations);
		assert!(partial.anchor.is_none());
		assert_eq!(partial.baseline_status, "baseline incomplete");
		assert_eq!(partial.covered_until, Some(cutoff(publication(1))));

		generations[0] = generation(&full, true);
		generations.push(generation(&artifact("day", 3), true));
		let broken = Chain::from_generations(&generations);
		assert_eq!(broken.baseline_status, "unanchored");
		assert_eq!(broken.gaps.len(), 1);
		assert_eq!(broken.gaps[0].from, cutoff(publication(1)));
		assert_eq!(broken.gaps[0].until, cutoff(publication(2)));

		generations.push(generation(&artifact("week", 3), true));
		let repaired = Chain::from_generations(&generations);
		assert_eq!(repaired.baseline_status, "anchored");
		assert!(repaired.gaps.is_empty());
	}

	#[test]
	fn loads_old_accepted_gap_and_records_recovery_only_once() -> Result<()> {
		let root = tempfile::tempdir()?;
		let initial = artifact("month", 0);
		let gap = json!({
			"start": DateTime::UNIX_EPOCH,
			"end": window_start("month", cutoff(initial.coverage_end)),
			"accepted_by_operator": true,
		});
		atomic(
			&root.path().join(FILE),
			&json!({
				"scope_hash": "scope",
				"generations": [generation(&initial, true)],
				"accepted_gap": gap,
			}),
		)?;
		let recovery = artifact("month", 40);
		let progress = Progress {
			scope_hash: "scope".into(),
			complete: true,
			..Progress::default()
		};
		for _ in 0..2 {
			record(root.path(), &recovery, &progress, MonthMode::Rebootstrap)?;
		}
		let state = State::load(root.path(), "scope")?;
		assert_eq!(state.generations.len(), 2);
		let status = state.status();
		assert_eq!(status["accepted_gaps"][0], gap);
		assert_eq!(status["accepted_gaps"].as_array().unwrap().len(), 2);
		// Older binaries still read the first gap.
		let raw: Value = load(&root.path().join(FILE))?;
		assert_eq!(raw["accepted_gap"], gap);
		Ok(())
	}

	#[test]
	fn spansh_chain_cutoff_is_a_utc_clock_boundary() -> Result<()> {
		for (modified, expected) in [
			("2026-12-12T04:39:29Z", "2026-12-11T22:00:00Z"),
			("2026-03-08T04:39:29-04:00", "2026-03-07T22:00:00Z"),
			("2026-11-01T04:39:29-05:00", "2026-10-31T22:00:00Z"),
			("2027-01-01T00:00:01Z", "2026-12-31T22:00:00Z"),
			("2027-01-01T22:00:00Z", "2027-01-01T22:00:00Z"),
		] {
			let cutoff = cutoff(modified.parse()?);
			assert_eq!(cutoff, expected.parse::<DateTime<Utc>>()?);
			assert_eq!(
				cutoff - window_start("day", cutoff).unwrap(),
				TimeDelta::hours(24)
			);
		}
		assert!(!joins(publication(1), publication(0)));
		assert!(joins(
			publication(0) + TimeDelta::minutes(15),
			publication(0)
		));
		Ok(())
	}
}
