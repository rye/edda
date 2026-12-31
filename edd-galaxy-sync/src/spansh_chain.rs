use crate::{artifact_kind::ArtifactKind, download::Artifact, import::Progress};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Days, NaiveTime, TimeDelta, Utc};
use edd_eddn::storage::{atomic, load};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

type Instant = DateTime<Utc>;
const TOLERANCE: TimeDelta = TimeDelta::minutes(15);
/// Status lists at most this many generations, newest cutoffs first, so the
/// maintenance status row and dashboard feeds stay bounded.
pub(crate) const STATUS_GENERATIONS: usize = 256;

/// The latest scheduled 22:00 UTC cutoff at or before publication.
pub(crate) fn cutoff(published: Instant) -> Instant {
	let scheduled = published
		.date_naive()
		.and_time(NaiveTime::from_hms_opt(22, 0, 0).expect("22:00 is a time"))
		.and_utc();
	if scheduled > published {
		return scheduled
			.checked_sub_days(Days::new(1))
			.unwrap_or(Instant::MIN_UTC);
	}
	scheduled
}

/// Where the window of a dump begins. `None` for an archive, which is no dump.
pub(crate) fn window_start(kind: ArtifactKind, cutoff: Instant) -> Option<Instant> {
	let days = match kind {
		ArtifactKind::Archive => return None,
		dump => dump.rolling_days().unwrap_or(0),
	};
	cutoff.checked_sub_days(Days::new(days.into()))
}

pub(crate) fn joins(start: Instant, end: Instant) -> bool {
	start - end <= TOLERANCE
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Generation {
	pub kind: ArtifactKind,
	pub source_url: String,
	pub etag: String,
	pub artifact: String,
	pub cutoff: Instant,
	pub observed_data_cutoff: Option<Instant>,
	#[serde(default)]
	observation_scan_complete: bool,
	#[serde(default)]
	month_observations: Option<MonthObservations>,
	pub complete: bool,
	/// When this program finished the import. Unknown for one that an earlier version
	/// recorded, or that another program merged.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub imported_at: Option<Instant>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct MonthObservations {
	pub start: Option<Instant>,
}

impl Generation {
	fn matches(&self, a: &Artifact) -> bool {
		self.kind == a.kind && self.source_url == a.url && self.etag == a.etag
	}

	pub(crate) fn covered_end(&self) -> Option<Instant> {
		if !self.complete {
			return None;
		}
		self.observed_data_cutoff
			.map(|observed| observed.min(self.cutoff))
			.or_else(|| (!self.observation_scan_complete).then_some(self.cutoff))
	}

	/// The times that a complete generation covers.
	pub(crate) fn window(&self) -> Option<(Instant, Instant)> {
		let end = self.covered_end()?;
		let start = if let Some(month) = &self.month_observations {
			month.start?
		} else {
			let basis = if self.kind == ArtifactKind::Month {
				self.cutoff
			} else {
				end
			};
			window_start(self.kind, basis)?
		};
		(start <= end).then_some((start, end))
	}

	pub(crate) fn bounds(&self) -> Value {
		json!({
			"artifact": self.artifact,
			"kind": self.kind,
			"etag": self.etag,
			"complete": self.complete,
			"nominal_cutoff": self.cutoff,
			"observed_data_cutoff": self.observed_data_cutoff,
			"window_start": self.window().map(|(start, _)| start),
			"effective_cutoff": self.covered_end(),
			"shortfall_seconds": self.observed_data_cutoff.map(|observed| {
				(self.cutoff - observed).num_seconds().max(0)
			}),
			"imported_at": self.imported_at,
		})
	}
}

#[derive(Default, Serialize)]
pub(crate) struct Chain<'a> {
	pub anchor: Option<&'a Generation>,
	pub baseline_status: &'static str,
	pub incomplete_baseline: Option<&'a Generation>,
	/// Where the windows begin that lead to `covered_until` without a gap. If the chain is
	/// anchored, everything before that is covered too, by the full dump.
	pub continuous_since: Option<Instant>,
	pub covered_until: Option<Instant>,
	pub gaps: Vec<Gap>,
}

#[derive(Serialize)]
pub(crate) struct Gap {
	pub from: Instant,
	pub until: Instant,
}

impl<'a> Chain<'a> {
	pub(crate) fn from_generations(generations: &'a [Generation]) -> Self {
		let mut chain = Self::default();
		let latest = |kind, complete| {
			generations
				.iter()
				.filter(|g| g.kind == kind && g.complete == complete)
				.max_by_key(|g| g.cutoff)
		};
		chain.anchor = generations
			.iter()
			.filter(|g| g.kind == ArtifactKind::Full && g.covered_end().is_some())
			.max_by_key(|g| g.covered_end());
		chain.incomplete_baseline = latest(ArtifactKind::Full, false);
		// It has everything before its end, so nothing before that is a gap.
		chain.covered_until = chain.anchor.and_then(Generation::covered_end);
		chain.continuous_since = chain.covered_until;
		let mut windows: Vec<_> = generations.iter().filter_map(Generation::window).collect();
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
				chain.continuous_since = chain.continuous_since.min(Some(start));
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
			.is_some_and(|a| a.covered_end() >= chain.continuous_since)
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

/// The newest timestamp in one record, ignoring timestamps after `ceiling`.
pub(crate) fn newest_observation(value: &Value, ceiling: Option<Instant>) -> Option<Instant> {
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
							.filter(|time| ceiling.is_none_or(|ceiling| *time <= ceiling))
					})
				} else {
					newest_observation(value, ceiling)
				}
			})
			.max(),
		Value::Array(items) => items
			.iter()
			.filter_map(|item| newest_observation(item, ceiling))
			.max(),
		_ => None,
	}
}

/// The chain of dumps in the galaxy tables.
const FILE: &str = "typed-coverage.json";

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct State {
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
	pub(crate) fn exists(root: &Path) -> Result<bool> {
		Ok(root.join(FILE).try_exists()?)
	}

	pub(crate) fn load(root: &Path, scope: &str) -> Result<Self> {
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
		Ok(Self {
			scope_hash: scope.into(),
			..Self::default()
		})
	}

	pub(crate) fn generation(&self, artifact: &Artifact) -> Option<&Generation> {
		self.generations.iter().find(|g| g.matches(artifact))
	}

	pub(crate) fn status(&self) -> Value {
		let latest: Vec<_> = ArtifactKind::DUMPS
			.into_iter()
			.filter_map(|kind| {
				self.generations
					.iter()
					.filter(|g| g.kind == kind)
					.max_by_key(|g| g.cutoff)
					.map(Generation::bounds)
			})
			.collect();
		// The end an earlier release reported from nominal cutoffs alone. When it
		// is later than `chain.covered_until`, observed data moved the end back.
		let nominal_covered_until = self
			.generations
			.iter()
			.filter(|g| g.complete && window_start(g.kind, g.cutoff).is_some())
			.map(|g| g.cutoff)
			.max();
		let mut recent: Vec<_> = self.generations.iter().collect();
		recent.sort_unstable_by_key(|g| {
			std::cmp::Reverse((g.cutoff, g.kind.as_str(), g.artifact.as_str()))
		});
		let generations_truncated = recent.len() > STATUS_GENERATIONS;
		recent.truncate(STATUS_GENERATIONS);
		recent.reverse();
		let generations: Vec<_> = recent.into_iter().map(Generation::bounds).collect();
		json!({"scope_hash":self.scope_hash,
			"chain":Chain::from_generations(&self.generations),
			"nominal_covered_until":nominal_covered_until,
			"accepted_gap":self.accepted_gaps.first(),"accepted_gaps":self.accepted_gaps,
			"latest_generations":latest,
			"generations":generations,"generations_truncated":generations_truncated,
			"superseded_bootstraps":self.superseded_bootstraps})
	}

	pub(crate) fn local_status(&self, root: &Path) -> Result<Value> {
		let mut status = self.status();
		let path = root.join("maintenance.json");
		if path.try_exists()? {
			let maintenance: Value = load(&path)?;
			let chain = Chain::from_generations(&self.generations);
			if let Some(broken) = maintenance
				.get("broken_chain")
				.filter(|value| !value.is_null())
				&& broken["previous_end"] == json!(chain.covered_until)
			{
				status["broken_chain"] = broken.clone();
			}
		}
		Ok(status)
	}
}

#[derive(Clone, Copy)]
pub(crate) enum MonthMode {
	Normal,
	Bootstrap,
	Rebootstrap,
}

/// Called under import.lock, with completion only after the last commit and EOF.
pub(crate) fn record(
	root: &Path,
	a: &Artifact,
	progress: &Progress,
	mode: MonthMode,
) -> Result<()> {
	let mut state = State::load(root, &progress.scope_hash)?;
	if progress.complete {
		state.superseded_bootstraps.remove(&a.id());
	}
	let gap_start = if a.kind == ArtifactKind::Month && progress.complete {
		if matches!(mode, MonthMode::Bootstrap) {
			state.superseded_bootstraps.extend(
				state
					.generations
					.iter()
					.filter(|g| {
						g.kind == ArtifactKind::Month
							&& !g.complete
							&& g.source_url == a.url
							&& g.etag != a.etag
					})
					.map(|g| g.artifact.clone()),
			);
		}
		let chain = Chain::from_generations(&state.generations);
		match mode {
			MonthMode::Bootstrap if chain.covered_until.is_none() => Some(DateTime::UNIX_EPOCH),
			MonthMode::Rebootstrap => chain.covered_until,
			_ => None,
		}
	} else {
		None
	};
	let imported_at = (!progress.merged_elsewhere).then(Utc::now);
	let scan_complete = !progress.merged_elsewhere
		&& (progress.ordinal == 0 || progress.observation_scan_start == Some(1));
	let observed = progress.observed_data_cutoff.filter(|_| scan_complete);
	let generation = if let Some(index) = state.generations.iter().position(|g| g.matches(a)) {
		&mut state.generations[index]
	} else {
		state.generations.push(Generation {
			kind: a.kind,
			source_url: a.url.clone(),
			etag: a.etag.clone(),
			artifact: a.id(),
			cutoff: cutoff(a.coverage_end),
			observed_data_cutoff: None,
			observation_scan_complete: false,
			month_observations: None,
			complete: false,
			imported_at: None,
		});
		state
			.generations
			.last_mut()
			.expect("generation was just added")
	};
	if progress.complete {
		generation.artifact = a.id();
		if !std::mem::replace(&mut generation.complete, true) {
			generation.imported_at = imported_at;
		}
		generation.observation_scan_complete |= scan_complete;
		generation.observed_data_cutoff = generation.observed_data_cutoff.max(observed);
		if let Some(month) = &progress.month_observations {
			generation.month_observations = Some(month.clone());
		}
		if generation.window().is_none() {
			eprintln!(
				"warning: it is not known which time the Spansh {} dump {} covers, so it does not count as covering any",
				generation.kind, generation.artifact
			);
		}
	}
	if let Some((start, (end, _))) = gap_start.zip(generation.window())
		&& !joins(end, start)
	{
		eprintln!("Accepted that no Spansh dump covers the time from {start} to {end}");
		state.accepted_gaps.push(AcceptedGap {
			start,
			end,
			accepted_by_operator: true,
		});
	}
	state.accepted_gap = state.accepted_gaps.first().cloned();
	atomic(&root.join(FILE), &state)
}

/// What the typed tables' position says about a dump.
pub(crate) fn source(artifact: &str) -> String {
	format!("{SOURCE}{artifact}")
}
const SOURCE: &str = "spansh ";

/// How the text of a [`BrokenChain`] starts.
pub(crate) const BROKEN: &str = "broken Spansh coverage chain";

#[derive(Debug, Serialize)]
pub(crate) struct BrokenChain {
	previous_end: Option<Instant>,
	month_start: Option<Instant>,
	gap_seconds: Option<i64>,
	recovery_command: &'static str,
}

impl std::fmt::Display for BrokenChain {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(
			f,
			"{BROKEN}; no rolling tier bridges it. Run {}",
			self.recovery_command
		)
	}
}

impl std::error::Error for BrokenChain {}

/// Whether time without coverage would remain around the window of a dump. The window of a
/// covered dump always joins the others.
pub(crate) fn leaves_gap(artifact: &Artifact, generations: &[Generation]) -> bool {
	let chain = Chain::from_generations(generations);
	let end = cutoff(artifact.coverage_end);
	let Some(start) = window_start(artifact.kind, end) else {
		return true;
	};
	let is_after = chain.covered_until.is_none_or(|until| !joins(start, until));
	// A full dump has everything before it, whatever gaps come after it.
	let is_before = chain.anchor.is_none()
		&& chain
			.continuous_since
			.is_some_and(|since| !joins(since, end));
	is_after || is_before
}

pub(crate) fn select<'a>(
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
		let Some(start) = window_start(a.kind, cutoff) else {
			continue;
		};
		if end.is_some_and(|t| joins(cutoff, t))
			|| generations.iter().any(|g| g.complete && g.matches(a))
		{
			continue;
		}
		has_newer = true;
		if a.kind == ArtifactKind::Full {
			if full.is_none_or(|f| f.coverage_end < a.coverage_end) {
				full = Some(a);
			}
			continue;
		}
		if a.kind == ArtifactKind::Month && month.is_none_or(|m| m.coverage_end < a.coverage_end) {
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
		let previous = end.context(
			"re-bootstrap requires an existing chain; use --bootstrap month for a fresh root",
		)?;
		ensure!(
			rolling.is_none(),
			"re-bootstrap refused: a rolling tier can extend the continuous chain"
		);
		let candidate = month.context("re-bootstrap requires a newer month snapshot")?;
		let start = window_start(ArtifactKind::Month, cutoff(candidate.coverage_end))
			.context("month window out of range")?;
		ensure!(
			!joins(start, previous),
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
	let month_start = month.and_then(|a| window_start(ArtifactKind::Month, cutoff(a.coverage_end)));
	Err(BrokenChain {
		previous_end: end,
		month_start,
		gap_seconds: end
			.zip(month_start)
			.map(|(end, start)| (start - end).num_seconds().max(0)),
		recovery_command: if end.is_some() {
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
	use crate::encoding::Encoding;

	fn publication(day: i64) -> DateTime<Utc> {
		"2026-12-12T04:39:29Z".parse::<DateTime<Utc>>().unwrap() + TimeDelta::days(day)
	}

	fn artifact(kind: ArtifactKind, day: i64) -> Artifact {
		Artifact {
			url: format!("https://example.test/{kind}"),
			bytes: 1,
			sha256: None,
			etag: format!("\"{day}\""),
			encoding: Encoding::Gzip,
			kind,
			coverage_start: DateTime::UNIX_EPOCH,
			coverage_end: publication(day),
		}
	}

	fn generation(artifact: &Artifact, complete: bool) -> Generation {
		Generation {
			kind: artifact.kind,
			source_url: artifact.url.clone(),
			etag: artifact.etag.clone(),
			artifact: artifact.id(),
			cutoff: cutoff(artifact.coverage_end),
			observed_data_cutoff: None,
			observation_scan_complete: false,
			month_observations: None,
			complete,
			imported_at: None,
		}
	}

	#[test]
	fn spansh_chain_selects_smallest_tier_and_rejects_broken_chain() -> Result<()> {
		let mut generations = vec![generation(&artifact(ArtifactKind::Full, 0), true)];
		for day in 1..=3 {
			let list = [
				ArtifactKind::Full,
				ArtifactKind::Month,
				ArtifactKind::Week,
				ArtifactKind::Day,
			]
			.map(|tier| artifact(tier, day));
			let selected = select(&list, &generations, false, MonthMode::Normal)?.unwrap();
			assert_eq!(selected.kind, ArtifactKind::Day);
			let mut imported = generation(selected, true);
			imported.observed_data_cutoff = Some(imported.cutoff - TimeDelta::minutes(1));
			generations.push(imported);
			assert!(select(&list, &generations, false, MonthMode::Normal)?.is_none());
		}
		let chain = Chain::from_generations(&generations);
		assert_eq!(
			chain.continuous_since,
			Some(cutoff(publication(0)) - TimeDelta::minutes(1))
		);
		assert_eq!(
			chain.covered_until,
			Some(cutoff(publication(3)) - TimeDelta::minutes(1))
		);
		assert!(chain.gaps.is_empty());
		assert_eq!(chain.baseline_status, "anchored");

		for (new_day, tier) in [(5, ArtifactKind::Week), (13, ArtifactKind::Month)] {
			let list = [
				ArtifactKind::Full,
				ArtifactKind::Month,
				ArtifactKind::Week,
				ArtifactKind::Day,
			]
			.map(|kind| artifact(kind, new_day));
			assert_eq!(
				select(&list, &generations, false, MonthMode::Normal)?
					.unwrap()
					.kind,
				tier
			);
		}
		let list = [
			ArtifactKind::Full,
			ArtifactKind::Day,
			ArtifactKind::Week,
			ArtifactKind::Month,
		]
		.map(|kind| artifact(kind, 43));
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
			ArtifactKind::Full
		);

		let mut repeated = artifact(ArtifactKind::Day, 4);
		repeated.etag = artifact(ArtifactKind::Day, 1).etag;
		assert!(select(&[repeated], &generations, false, MonthMode::Normal)?.is_none());
		Ok(())
	}

	#[test]
	fn spansh_chain_reports_incomplete_baseline_and_healable_gaps() {
		let full = artifact(ArtifactKind::Full, 0);
		let mut generations = vec![
			generation(&full, false),
			generation(&artifact(ArtifactKind::Day, 1), true),
		];
		let partial = Chain::from_generations(&generations);
		assert!(partial.anchor.is_none());
		assert_eq!(partial.baseline_status, "baseline incomplete");
		assert_eq!(partial.covered_until, Some(cutoff(publication(1))));

		generations[0] = generation(&full, true);
		generations.push(generation(&artifact(ArtifactKind::Day, 3), true));
		let broken = Chain::from_generations(&generations);
		assert_eq!(broken.baseline_status, "unanchored");
		assert_eq!(broken.gaps.len(), 1);
		assert_eq!(broken.gaps[0].from, cutoff(publication(1)));
		assert_eq!(broken.gaps[0].until, cutoff(publication(2)));

		generations.push(generation(&artifact(ArtifactKind::Week, 3), true));
		let repaired = Chain::from_generations(&generations);
		assert_eq!(repaired.baseline_status, "anchored");
		assert!(repaired.gaps.is_empty());
	}

	#[test]
	fn a_full_dump_covers_everything_before_its_cutoff() {
		let mut generations = vec![
			generation(&artifact(ArtifactKind::Day, -40), true),
			generation(&artifact(ArtifactKind::Day, -20), true),
		];
		assert_eq!(Chain::from_generations(&generations).gaps.len(), 1);
		assert_eq!(
			Chain::from_generations(&generations).baseline_status,
			"unanchored"
		);
		generations.push(generation(&artifact(ArtifactKind::Full, 0), true));
		let chain = Chain::from_generations(&generations);
		assert!(chain.gaps.is_empty());
		assert_eq!(chain.baseline_status, "anchored");
		assert_eq!(chain.covered_until, Some(cutoff(publication(0))));
		// An older window inside of it does not end the coverage earlier.
		assert_eq!(
			chain.continuous_since,
			window_start(ArtifactKind::Day, cutoff(publication(-40)))
		);
		// What is missing after it is still a gap, and only that.
		generations.push(generation(&artifact(ArtifactKind::Day, 3), true));
		let chain = Chain::from_generations(&generations);
		assert_eq!(chain.baseline_status, "unanchored");
		assert_eq!(chain.gaps.len(), 1);
		assert_eq!(chain.gaps[0].from, cutoff(publication(0)));
		assert_eq!(chain.gaps[0].until, cutoff(publication(2)));
	}

	#[test]
	fn a_covered_dump_leaves_no_gap_and_never_shortens_coverage() {
		let anchored = vec![
			generation(&artifact(ArtifactKind::Full, 0), true),
			generation(&artifact(ArtifactKind::Day, 1), true),
		];
		let month_only = vec![generation(&artifact(ArtifactKind::Month, 1), true)];
		for mut generations in [anchored, month_only] {
			let before = Chain::from_generations(&generations).covered_until;
			for (kind, day) in [
				(ArtifactKind::Day, 1),
				(ArtifactKind::Week, 1),
				(ArtifactKind::Month, 1),
				(ArtifactKind::Month, 0),
				(ArtifactKind::Day, 0),
			] {
				let dump = artifact(kind, day);
				assert!(!leaves_gap(&dump, &generations), "{kind} {day}");
				let mut imported = generation(&dump, true);
				// Its newest observation can be well before its cutoff.
				imported.observed_data_cutoff = Some(imported.cutoff - TimeDelta::hours(9));
				generations.push(imported);
				let chain = Chain::from_generations(&generations);
				assert_eq!(chain.covered_until, before, "{kind} {day}");
				assert!(chain.gaps.is_empty(), "{kind} {day}");
			}
			assert!(!leaves_gap(&artifact(ArtifactKind::Day, 2), &generations));
			assert!(leaves_gap(&artifact(ArtifactKind::Day, 3), &generations));
			assert!(!leaves_gap(&artifact(ArtifactKind::Week, 3), &generations));
		}
		// With a full dump before the gap, a dump that ends in the gap still leaves less of it.
		let with_gap = [
			generation(&artifact(ArtifactKind::Full, 0), true),
			generation(&artifact(ArtifactKind::Day, 9), true),
		];
		assert_eq!(Chain::from_generations(&with_gap).gaps.len(), 1);
		assert!(!leaves_gap(&artifact(ArtifactKind::Week, 5), &with_gap));
		assert!(leaves_gap(&artifact(ArtifactKind::Day, 1), &[]));
		// A window before the first one, with nothing in between.
		let week = [generation(&artifact(ArtifactKind::Week, 20), true)];
		assert!(leaves_gap(&artifact(ArtifactKind::Day, 1), &week));
	}

	#[test]
	fn the_time_of_an_import_is_kept_and_only_known_for_its_own_work() -> Result<()> {
		let dir = tempfile::tempdir()?;
		for (kind, merged_elsewhere) in [(ArtifactKind::Day, false), (ArtifactKind::Week, true)] {
			let dump = artifact(kind, 0);
			let progress = Progress {
				scope_hash: "scope".into(),
				complete: true,
				merged_elsewhere,
				..Progress::default()
			};
			record(dir.path(), &dump, &progress, MonthMode::Normal)?;
			let first = State::load(dir.path(), "scope")?
				.generation(&dump)
				.unwrap()
				.imported_at;
			assert_eq!(first.is_none(), merged_elsewhere);
			// Startup records a finished import again.
			record(dir.path(), &dump, &progress, MonthMode::Normal)?;
			let again = State::load(dir.path(), "scope")?
				.generation(&dump)
				.unwrap()
				.imported_at;
			assert_eq!(first, again);
		}
		Ok(())
	}

	#[test]
	fn existing_month_chain_keeps_its_start_and_corrects_its_end() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let month = artifact(ArtifactKind::Month, 0);
		let nominal = cutoff(month.coverage_end);
		let observed = nominal - TimeDelta::days(1);
		let start = window_start(ArtifactKind::Month, nominal).unwrap();
		atomic(
			&dir.path().join(FILE),
			&json!({
				"scope_hash": "scope",
				"generations": [{
					"kind": "month", "source_url": month.url, "etag": month.etag,
					"artifact": month.id(), "cutoff": nominal,
					"observed_data_cutoff": observed, "complete": true
				}],
				"accepted_gap": {"start": DateTime::UNIX_EPOCH, "end": start, "accepted_by_operator": true}
			}),
		)?;
		let state = State::load(dir.path(), "scope")?;
		assert_eq!(
			state.generation(&month).unwrap().window(),
			Some((start, observed))
		);
		assert_eq!(state.accepted_gaps[0].end, start);
		Ok(())
	}

	#[test]
	fn future_observations_never_extend_coverage_past_the_nominal_cutoff() {
		// Stores recorded before the publication ceiling can hold upstream outliers.
		let mut day = generation(&artifact(ArtifactKind::Day, 0), true);
		day.observed_data_cutoff = Some("2198-01-01T00:00:00Z".parse().unwrap());
		day.observation_scan_complete = true;
		let nominal = day.cutoff;
		assert_eq!(day.covered_end(), Some(nominal));
		assert_eq!(day.window(), Some((nominal - TimeDelta::days(1), nominal)));
		assert_eq!(day.bounds()["shortfall_seconds"], 0);
		let generations = [day];
		let chain = Chain::from_generations(&generations);
		assert_eq!(chain.covered_until, Some(nominal));
	}

	#[test]
	fn empty_dump_records_completion_without_coverage() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let month = artifact(ArtifactKind::Month, 0);
		let empty = Progress {
			scope_hash: "scope".into(),
			month_observations: Some(MonthObservations::default()),
			complete: true,
			..Progress::default()
		};
		record(dir.path(), &month, &empty, MonthMode::Bootstrap)?;
		let state = State::load(dir.path(), "scope")?;
		let generation = state.generation(&month).unwrap();
		assert!(generation.complete);
		assert_eq!(generation.covered_end(), None);
		let chain = Chain::from_generations(&state.generations);
		assert_eq!(chain.covered_until, None);
		assert!(state.accepted_gaps.is_empty());
		// The completed generation is not downloaded again.
		assert!(select(&[month], &state.generations, false, MonthMode::Bootstrap)?.is_none());
		Ok(())
	}

	#[test]
	fn observed_range_inside_the_nominal_window_bounds_coverage() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let month = artifact(ArtifactKind::Month, 0);
		let nominal = cutoff(month.coverage_end);
		let start = nominal - TimeDelta::days(21);
		let end = nominal - TimeDelta::hours(30);
		let progress = Progress {
			scope_hash: "scope".into(),
			ordinal: 2,
			observation_scan_start: Some(1),
			observed_data_cutoff: Some(end),
			month_observations: Some(MonthObservations { start: Some(start) }),
			complete: true,
			..Progress::default()
		};
		record(dir.path(), &month, &progress, MonthMode::Bootstrap)?;
		let state = State::load(dir.path(), "scope")?;
		let chain = Chain::from_generations(&state.generations);
		assert_eq!(
			(chain.continuous_since, chain.covered_until),
			(Some(start), Some(end))
		);
		assert_eq!(state.accepted_gaps[0].end, start);
		let status = state.status();
		assert_eq!(status["nominal_covered_until"], json!(nominal));
		assert_eq!(status["chain"]["covered_until"], json!(end));
		// The next day's nominal window starts after the observed end.
		let day = artifact(ArtifactKind::Day, 1);
		assert!(
			select(&[day], &state.generations, false, MonthMode::Normal)
				.unwrap_err()
				.is::<BrokenChain>()
		);
		Ok(())
	}

	#[test]
	fn partial_scan_cannot_publish_an_observed_cutoff() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let full = artifact(ArtifactKind::Full, 0);
		let nominal = cutoff(full.coverage_end);
		let progress = Progress {
			scope_hash: "scope".into(),
			ordinal: 5,
			observation_scan_start: Some(3),
			observed_data_cutoff: Some(nominal - TimeDelta::days(1)),
			..Progress::default()
		};
		record(dir.path(), &full, &progress, MonthMode::Normal)?;
		let state = State::load(dir.path(), "scope")?;
		assert!(
			Chain::from_generations(&state.generations)
				.covered_until
				.is_none()
		);
		record(
			dir.path(),
			&full,
			&Progress {
				complete: true,
				..progress
			},
			MonthMode::Normal,
		)?;
		let state = State::load(dir.path(), "scope")?;
		let generation = state.generation(&full).unwrap();
		assert!(generation.observed_data_cutoff.is_none());
		assert_eq!(generation.covered_end(), Some(nominal));
		Ok(())
	}

	#[test]
	fn loads_old_accepted_gap_and_records_recovery_only_once() -> Result<()> {
		let root = tempfile::tempdir()?;
		let initial = artifact(ArtifactKind::Month, 0);
		let gap = json!({
			"start": DateTime::UNIX_EPOCH,
			"end": window_start(ArtifactKind::Month, cutoff(initial.coverage_end)),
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
		let recovery = artifact(ArtifactKind::Month, 40);
		let nominal = cutoff(recovery.coverage_end);
		let measured_start = nominal - TimeDelta::days(25);
		let progress = Progress {
			scope_hash: "scope".into(),
			ordinal: 9,
			observed_data_cutoff: Some(nominal - TimeDelta::minutes(1)),
			observation_scan_start: Some(1),
			month_observations: Some(MonthObservations {
				start: Some(measured_start),
			}),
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
		assert_eq!(status["accepted_gaps"][1]["end"], json!(measured_start));
		// Older binaries still read the first gap.
		let raw: Value = load(&root.path().join(FILE))?;
		assert_eq!(raw["accepted_gap"], gap);
		Ok(())
	}

	#[test]
	fn status_lists_recent_generations_and_superseded_bootstraps() {
		let mut state = State {
			scope_hash: "scope".into(),
			..State::default()
		};
		for day in 0..300 {
			state
				.generations
				.push(generation(&artifact(ArtifactKind::Day, day), true));
		}
		let abandoned = generation(&artifact(ArtifactKind::Month, 2), false);
		state
			.superseded_bootstraps
			.insert(abandoned.artifact.clone());
		state.generations.push(abandoned);
		let status = state.status();
		let listed = status["generations"].as_array().unwrap();
		assert_eq!(listed.len(), STATUS_GENERATIONS);
		assert_eq!(status["generations_truncated"], true);
		// The newest cutoffs survive, listed oldest first.
		assert_eq!(
			listed.last().unwrap()["nominal_cutoff"],
			json!(cutoff(publication(299)))
		);
		assert!(listed.windows(2).all(|pair| {
			pair[0]["nominal_cutoff"].as_str() <= pair[1]["nominal_cutoff"].as_str()
		}));
		assert_eq!(listed[0]["etag"], "\"44\"");
		assert_eq!(
			status["superseded_bootstraps"],
			json!([artifact(ArtifactKind::Month, 2).id()])
		);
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
				cutoff - window_start(ArtifactKind::Day, cutoff).unwrap(),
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
