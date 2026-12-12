use crate::{Artifact, Progress, scope::Scope, storage::load};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use edda_galaxy::spansh_coverage::{self as coverage, Chain, Generation};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::path::Path;

fn legacy(root: &Path) -> Result<Option<DateTime<Utc>>> {
	let path = root.join("coverage.json");
	path.try_exists()?.then(|| load(&path)).transpose()
}

pub async fn import_legacy(root: &Path, db: &mut PgConnection, scope: &str) -> Result<()> {
	if let Some(cutoff) = legacy(root)? {
		coverage::record(
			db,
			scope,
			&Generation {
				kind: "legacy".into(),
				source_url: String::new(),
				etag: String::new(),
				artifact: String::new(),
				cutoff,
				observed_data_cutoff: None,
				complete: false,
			},
		)
		.await?;
	}
	Ok(())
}

pub async fn record(
	db: &mut PgConnection,
	scope: &str,
	a: &Artifact,
	progress: &Progress,
) -> Result<()> {
	coverage::record(
		db,
		scope,
		&Generation {
			kind: a.kind.clone(),
			source_url: a.url.clone(),
			etag: a.etag.clone(),
			artifact: a.id(),
			cutoff: coverage::cutoff(a.coverage_end),
			observed_data_cutoff: progress
				.observed_data_cutoff
				.filter(|_| progress.observation_scan_start == Some(1)),
			complete: progress.complete,
		},
	)
	.await
	.context("record Spansh coverage (requires galaxy migration 0047)")?;
	Ok(())
}

pub async fn status(root: &Path, db: &mut PgConnection, scope: &str) -> Result<Value> {
	let local_legacy = legacy(root)?;
	if !coverage::available(db).await? {
		return Ok(json!({"status":"migration_required","legacy_watermark":local_legacy}));
	}
	let scopes = coverage::read(db, Some(scope)).await?;
	let mut chain = Chain::from_generations(scopes.get(scope).map_or(&[], Vec::as_slice));
	chain.legacy_watermark = chain.legacy_watermark.max(local_legacy);
	Ok(serde_json::to_value(chain)?)
}

pub async fn choose<'a>(
	root: &Path,
	db: &mut PgConnection,
	artifacts: &'a [Artifact],
	allow_full: bool,
) -> Result<Option<&'a Artifact>> {
	let scope = Scope::load(root)?.id();
	import_legacy(root, db, &scope).await?;
	let scopes = coverage::read(db, Some(&scope))
		.await
		.context("read Spansh coverage (requires galaxy migration 0047)")?;
	select(
		artifacts,
		scopes.get(&scope).map_or(&[], Vec::as_slice),
		allow_full,
	)
}

fn select<'a>(
	artifacts: &'a [Artifact],
	generations: &[Generation],
	allow_full: bool,
) -> Result<Option<&'a Artifact>> {
	let end = Chain::from_generations(generations).covered_until;
	let mut has_newer = false;
	let mut full: Option<&Artifact> = None;
	let mut rolling: Option<(&Artifact, i64, DateTime<Utc>)> = None;
	for a in artifacts {
		let cutoff = coverage::cutoff(a.coverage_end);
		let Some(start) = coverage::window_start(&a.kind, cutoff) else {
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
		let days = (cutoff - start).num_days();
		if end.is_some_and(|t| coverage::joins(start, t))
			&& rolling
				.is_none_or(|(_, best, latest)| days < best || (days == best && cutoff > latest))
		{
			rolling = Some((a, days, cutoff));
		}
	}
	if !has_newer {
		return Ok(None);
	}
	if let Some((a, _, _)) = rolling {
		return Ok(Some(a));
	}
	if allow_full && full.is_some() {
		return Ok(full);
	}
	bail!(
		"broken Spansh coverage chain; no rolling tier bridges it. Provide a full baseline explicitly or pass --allow-full to maintain"
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use chrono::TimeDelta;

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
			cutoff: coverage::cutoff(artifact.coverage_end),
			observed_data_cutoff: None,
			complete,
		}
	}

	#[test]
	fn spansh_chain_selects_smallest_tier_and_rejects_broken_chain() -> Result<()> {
		let mut generations = vec![generation(&artifact("full", 0), true)];
		for day in 1..=3 {
			let list = ["full", "month", "week", "day"].map(|tier| artifact(tier, day));
			let selected = select(&list, &generations, false)?.unwrap();
			assert_eq!(selected.kind, "day");
			generations.push(generation(selected, true));
			assert!(select(&list, &generations, false)?.is_none());
		}
		let chain = Chain::from_generations(&generations);
		assert_eq!(
			chain.continuous_since,
			Some(coverage::cutoff(publication(0)))
		);
		assert_eq!(chain.covered_until, Some(coverage::cutoff(publication(3))));
		assert!(chain.gaps.is_empty());
		assert_eq!(chain.baseline_status, "anchored");

		for (new_day, tier) in [(5, "week"), (13, "month")] {
			let list = ["full", "month", "week", "day"].map(|kind| artifact(kind, new_day));
			assert_eq!(select(&list, &generations, false)?.unwrap().kind, tier);
		}
		let list = ["full", "day", "week", "month"].map(|kind| artifact(kind, 43));
		assert!(
			select(&list, &generations, false)
				.unwrap_err()
				.to_string()
				.contains("broken Spansh coverage chain")
		);
		assert_eq!(select(&list, &generations, true)?.unwrap().kind, "full");

		let mut repeated = artifact("day", 4);
		repeated.etag = artifact("day", 1).etag;
		assert!(select(&[repeated], &generations, false)?.is_none());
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
		assert_eq!(
			partial.covered_until,
			Some(coverage::cutoff(publication(1)))
		);

		generations[0] = generation(&full, true);
		generations.push(generation(&artifact("day", 3), true));
		let broken = Chain::from_generations(&generations);
		assert_eq!(broken.baseline_status, "unanchored");
		assert_eq!(broken.gaps.len(), 1);
		assert_eq!(broken.gaps[0].from, coverage::cutoff(publication(1)));
		assert_eq!(broken.gaps[0].until, coverage::cutoff(publication(2)));

		generations.push(generation(&artifact("week", 3), true));
		let repaired = Chain::from_generations(&generations);
		assert_eq!(repaired.baseline_status, "anchored");
		assert!(repaired.gaps.is_empty());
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
			let cutoff = coverage::cutoff(modified.parse()?);
			assert_eq!(cutoff, expected.parse::<DateTime<Utc>>()?);
			assert_eq!(
				cutoff - coverage::window_start("day", cutoff).unwrap(),
				TimeDelta::hours(24)
			);
		}
		assert!(!coverage::joins(publication(1), publication(0)));
		assert!(coverage::joins(
			publication(0) + TimeDelta::minutes(15),
			publication(0)
		));
		Ok(())
	}

	#[tokio::test]
	#[ignore = "explicit isolated PostgreSQL coverage and migration proof"]
	async fn spansh_chain_postgres_migration_and_receipt() -> Result<()> {
		let pg = edda_test_support::IsolatedPostgres::start().await?;
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate_online(&mut db).await?;
		edda_galaxy::migrate_online(&mut db).await?;

		let root = tempfile::tempdir()?;
		let scope = "fixture";
		crate::storage::atomic(&root.path().join("coverage.json"), &publication(0))?;
		import_legacy(root.path(), &mut db, scope).await?;
		let full = artifact("full", 0);
		record(&mut db, scope, &full, &Progress::default()).await?;
		let day = artifact("day", 1);
		let receipt = Progress {
			complete: true,
			observed_data_cutoff: Some("2026-12-12T21:59:00Z".parse()?),
			observation_scan_start: Some(1),
			..Progress::default()
		};
		record(&mut db, scope, &day, &receipt).await?;
		record(&mut db, scope, &day, &Progress::default()).await?;
		let scopes = coverage::read(&mut db, None).await?;
		assert_eq!(scopes[scope].len(), 3);
		let imported = scopes[scope].iter().find(|g| g.kind == "day").unwrap();
		assert!(imported.complete);
		assert_eq!(imported.observed_data_cutoff, receipt.observed_data_cutoff);
		assert_eq!(
			status(root.path(), &mut db, scope).await?["baseline_status"],
			"baseline incomplete"
		);
		record(&mut db, scope, &full, &receipt).await?;
		assert_eq!(
			status(root.path(), &mut db, scope).await?["baseline_status"],
			"anchored"
		);

		sqlx::query("ALTER TABLE edda_galaxy.spansh_coverage ADD COLUMN drift text")
			.execute(&mut db)
			.await?;
		assert!(
			edda_galaxy::migrate(&mut db)
				.await
				.unwrap_err()
				.to_string()
				.contains("schema drift: Spansh coverage")
		);
		Ok(())
	}
}
