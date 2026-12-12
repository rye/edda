//! Coverage of imported Spansh generations, scoped to the configured admission.
use chrono::{DateTime, Days, NaiveTime, TimeDelta, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, Row};
use std::collections::BTreeMap;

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

#[derive(Debug, Serialize)]
pub struct Generation {
	pub kind: String,
	#[serde(skip_serializing)]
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

pub async fn available(db: &mut PgConnection) -> sqlx::Result<bool> {
	sqlx::query_scalar("SELECT to_regclass('edda_galaxy.spansh_coverage') IS NOT NULL")
		.fetch_one(db)
		.await
}

pub async fn read(
	db: &mut PgConnection,
	scope_hash: Option<&str>,
) -> sqlx::Result<BTreeMap<String, Vec<Generation>>> {
	let rows = sqlx::query(
		"SELECT scope_hash, kind, source_url, etag, artifact, cutoff, observed_data_cutoff, complete
		FROM edda_galaxy.spansh_coverage WHERE $1::text IS NULL OR scope_hash=$1
		ORDER BY scope_hash, cutoff, kind, source_url, etag"
	).bind(scope_hash).fetch_all(db).await?;
	let mut scopes: BTreeMap<String, Vec<Generation>> = BTreeMap::new();
	for row in rows {
		scopes
			.entry(row.try_get("scope_hash")?)
			.or_default()
			.push(Generation {
				kind: row.try_get("kind")?,
				source_url: row.try_get("source_url")?,
				etag: row.try_get("etag")?,
				artifact: row.try_get("artifact")?,
				cutoff: row.try_get("cutoff")?,
				observed_data_cutoff: row.try_get("observed_data_cutoff")?,
				complete: row.try_get("complete")?,
			});
	}
	Ok(scopes)
}

/// Observe record clocks independently of the publisher's generation cutoff.
pub fn newest_observation(value: &Value) -> Option<Instant> {
	match value {
		Value::Object(fields) => fields
			.iter()
			.filter_map(|(key, value)| {
				if matches!(key.as_str(), "date" | "updateTime") {
					super::parse_timestamp(value).ok()
				} else {
					newest_observation(value)
				}
			})
			.max(),
		Value::Array(items) => items.iter().filter_map(newest_observation).max(),
		_ => None,
	}
}

pub async fn record(
	db: &mut PgConnection,
	scope_hash: &str,
	generation: &Generation,
) -> sqlx::Result<()> {
	sqlx::query(
		"INSERT INTO edda_galaxy.spansh_coverage
			(scope_hash, kind, source_url, etag, artifact, cutoff, observed_data_cutoff, complete)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
		ON CONFLICT (scope_hash, kind, source_url, etag) DO UPDATE
		SET complete = spansh_coverage.complete OR excluded.complete,
			observed_data_cutoff = greatest(spansh_coverage.observed_data_cutoff, excluded.observed_data_cutoff),
			cutoff = CASE WHEN excluded.kind = 'legacy'
				THEN greatest(spansh_coverage.cutoff, excluded.cutoff) ELSE spansh_coverage.cutoff END
		WHERE (excluded.complete AND NOT spansh_coverage.complete)
			OR greatest(spansh_coverage.observed_data_cutoff, excluded.observed_data_cutoff)
				IS DISTINCT FROM spansh_coverage.observed_data_cutoff
			OR (excluded.kind = 'legacy' AND excluded.cutoff > spansh_coverage.cutoff)"
	).bind(scope_hash).bind(&generation.kind).bind(&generation.source_url).bind(&generation.etag)
		.bind(&generation.artifact).bind(generation.cutoff).bind(generation.observed_data_cutoff)
		.bind(generation.complete).execute(db).await?;
	Ok(())
}
