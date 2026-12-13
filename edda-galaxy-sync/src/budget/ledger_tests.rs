use super::*;
use chrono::{SecondsFormat, TimeDelta};

fn charges(now: &str, seconds: i64) -> Result<markets::VerifiedCharges> {
	Ok(markets::VerifiedCharges {
		measured_at: now.into(),
		valid_until: (DateTime::parse_from_rfc3339(now)? + TimeDelta::seconds(seconds))
			.to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(OVERALL_MARGIN + 10 * 1024 * 1024),
		free_bytes: Some(40 * 1024 * 1024 * 1024),
	})
}

#[test]
fn bounded_shared_reader_and_binding_fail_closed() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let path = directory.path().join("charges.json");
	let value = charges("2026-11-01T00:00:00.000000000Z", 60)?;
	fs::write(&path, serde_json::to_vec(&value)?)?;
	assert!(!ledger_configured(directory.path())?);
	bind_ledger(directory.path(), &path)?;
	assert!(ledger_configured(directory.path())?);
	assert_eq!(
		load_market_ledger(&path)?.overall_other_bytes,
		value.overall_other_bytes
	);
	fs::write(&path, vec![b' '; 65_537])?;
	assert!(load_market_ledger(&path).is_err());
	fs::write(&path, b"{\"measured_at\":\"x\",\"measured_at\":\"y\"}")?;
	assert!(load_market_ledger(&path).is_err());
	fs::write(&path, b"{\"unlisted_field\":true}")?;
	assert!(load_market_ledger(&path).is_err());
	let link = directory.path().join("linked.json");
	std::os::unix::fs::symlink(&path, &link)?;
	assert!(load_market_ledger(&link).is_err());
	fs::remove_file(directory.path().join(BINDING))?;
	std::os::unix::fs::symlink(&path, directory.path().join(BINDING))?;
	assert!(ledger_configured(directory.path()).is_err());
	assert_eq!(
		next_delay(&json!({"ledger_remaining_ms":100}), Duration::from_secs(30)),
		Duration::from_millis(50)
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL opt-in ledger consumer proof; 256 MiB/120 seconds"]
async fn measured_admission_refresh_and_expiry_without_legacy_recount() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(120), proof()).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	use sqlx::Connection;
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::tiered::migrate_tiered(&mut db).await?;
	let root = pg.root().join("consumer");
	fs::create_dir(&root)?;
	let path = root.join("charges.json");
	let now: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut db)
	.await?;
	let initial_clock: String =
		sqlx::query_scalar("SELECT clock_high_water FROM edda_market.control")
			.fetch_one(&mut db)
			.await?;
	let value = charges(&now, 2)?;
	fs::write(&path, serde_json::to_vec(&value)?)?;
	bind_ledger(&root, &path)?;
	let r = report_inner(&root, &mut db, false, None).await?;
	assert_eq!(r["mode"], "measured-ledger-v1");
	assert_eq!(r["hard_budget_bytes"], OVERALL_CEILING_BYTES);
	let relation = markets::allocated_bytes(&mut db).await?;
	assert_eq!(
		r["accounted_total_bytes"],
		value.overall_other_bytes.unwrap()
			+ relation
			+ edda_galaxy_contract::MARKET_IN_FLIGHT_BYTES
	);
	assert!(r["ledger_remaining_ms"].as_u64().unwrap() <= 2000);
	let mut monitor = Monitor::load(&root)?;
	monitor.check(&mut db).await?;
	assert!(monitor.next <= Instant::now() + Duration::from_secs(2));
	tokio::time::sleep(Duration::from_millis(2100)).await;
	assert!(monitor.check(&mut db).await.is_err());
	let now: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut db)
	.await?;
	let mut value = charges(&now, 60)?;
	fs::write(&path, serde_json::to_vec(&value)?)?;
	monitor.check(&mut db).await?;
	let binding_bytes = fs::read(root.join(BINDING))?;
	fs::remove_file(root.join(BINDING))?;
	assert!(
		monitor.check(&mut db).await.is_err(),
		"a missing binding cannot silently fall back to old accounting"
	);
	fs::write(root.join(BINDING), binding_bytes)?;
	// Reconfiguring source manifests cannot remove the separate ledger binding.
	// This intentionally broken old include path proves the measured report does
	// not add the old filesystem walk or SQL sum to the ledger a second time.
	let old = Config {
		full_manifest: super::super::tests::anchor(1),
		include_paths: vec![root.join("does-not-exist")],
		margin_bytes: OVERALL_MARGIN + 777,
		source: None,
		limit: StorageLimit::default(),
	};
	storage::atomic(&root.join("storage-budget.json"), &old)?;
	let report = report_inner(&root, &mut db, false, None).await?;
	assert_eq!(report["extra_operator_margin_bytes"], 777);
	assert_eq!(
		report["accounted_total_bytes"],
		value.overall_other_bytes.unwrap()
			+ 777
			+ relation
			+ edda_galaxy_contract::MARKET_IN_FLIGHT_BYTES
	);
	let options = database.options();
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(database.name());
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("fixture socket")?)
		.append_pair("port", &options.get_port().to_string())
		.append_pair("user", options.get_username());
	let url = Some(url.to_string());
	assert_eq!(
		background_check(&root, url.as_deref()).await?["mode"],
		"measured-ledger-v1"
	);
	value.staging_bytes = None;
	fs::write(&path, serde_json::to_vec(&value)?)?;
	assert!(report_inner(&root, &mut db, false, None).await.is_err());
	assert!(background_check(&root, url.as_deref()).await.is_err());
	value.staging_bytes = Some(0);
	value.overall_other_bytes = Some(OVERALL_CEILING_BYTES);
	fs::write(&path, serde_json::to_vec(&value)?)?;
	assert!(report_inner(&root, &mut db, false, None).await.is_err());
	let clock: String = sqlx::query_scalar("SELECT clock_high_water FROM edda_market.control")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(initial_clock, clock, "admission audit must be read only");
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"opt_in_sync_ledger","synthetic_external_charges_not_capacity_evidence":true,"no_legacy_recount":true,"freshness_refresh_and_stop":true,"unknown_and_overall_refused":true,"readonly_clock_unchanged":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
async fn capture_refresh_cannot_extend_old_admission() -> Result<()> {
	let now = tokio::time::Instant::now();
	let result = super::super::refresh_before_expiry(
		Some(now + Duration::from_millis(20)),
		std::future::pending(),
	)
	.await;
	assert!(result.is_err());
	assert!(now.elapsed() < Duration::from_secs(1));
	assert_eq!(
		super::super::refresh_before_expiry(
			Some(tokio::time::Instant::now() + Duration::from_secs(1)),
			async { Ok(json!({"refreshed":true})) },
		)
		.await?,
		json!({"refreshed":true})
	);
	Ok(())
}
