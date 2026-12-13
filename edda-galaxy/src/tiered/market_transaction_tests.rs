use super::*;
use serde_json::json;

fn input(id: u64, now: &str) -> Result<CanonicalInput> {
	crate::tiered::spansh_record(
		&json!({"id64":id,"name":format!("Synthetic {id}"),"date":now,"coords":{"x":0,"y":0,"z":0},"stations":[{"id":id+100,"name":"Port","updateTime":now,"market":{"updateTime":now,"commodities":[{"name":"Gold","supply":10}]}}]}),
		World::Live,
		None,
	)
}
async fn counts(db: &mut PgConnection) -> Result<(i64, i64, i64)> {
	Ok(sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.system_index),(SELECT count(*) FROM edda_market.head),(SELECT count(*) FROM public.import_checkpoint)")
		.fetch_one(db).await?)
}
#[tokio::test]
#[ignore = "explicit owned PostgreSQL market/import transaction proof; 256 MiB/120 seconds"]
async fn market_index_detail_checkpoint_commit_or_rollback_together() -> Result<()> {
	tokio::time::timeout(std::time::Duration::from_secs(120), proof()).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut observer = database.connect().await?;
	crate::tiered::migrate_tiered(&mut db).await?;
	sqlx::query("CREATE TABLE public.import_checkpoint(ordinal integer PRIMARY KEY)")
		.execute(&mut db)
		.await?;
	sqlx::raw_sql("CREATE TABLE public.unrelated_parent(id integer PRIMARY KEY); CREATE TABLE public.unrelated_child(id integer REFERENCES public.unrelated_parent DEFERRABLE INITIALLY DEFERRED)")
		.execute(&mut db).await?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut db)
		.await?;
	let charges = VerifiedCharges {
		measured_at: now.clone(),
		valid_until: (DateTime::parse_from_rfc3339(&now)? + TimeDelta::seconds(60))
			.to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024),
		free_bytes: Some(100 * 1024 * 1024 * 1024),
	};
	let first = input(1, &now)?;
	let original_clock: String =
		sqlx::query_scalar("SELECT clock_high_water FROM edda_market.control")
			.fetch_one(&mut db)
			.await?;
	let mut readonly = db.begin().await?;
	sqlx::query("SET TRANSACTION READ ONLY")
		.execute(&mut *readonly)
		.await?;
	let audited = audit_allocation(&mut readonly, &charges).await?;
	assert_eq!(
		audited.relation_bytes,
		allocated_bytes(&mut readonly).await?
	);
	readonly.commit().await?;
	let unchanged_clock: String =
		sqlx::query_scalar("SELECT clock_high_water FROM edda_market.control")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(original_clock, unchanged_clock);
	// The rejected old contract wrote commerce before a new directory existed.
	// Its validation probe correctly detects the unresolved source-system FK.
	let mut unresolved = db.begin().await?;
	let error = ingest_tx(&mut unresolved, &first.commerce, &now, &charges, None)
		.await
		.unwrap_err();
	assert_eq!(
		error
			.downcast_ref::<sqlx::Error>()
			.and_then(|e| e.as_database_error())
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("23503")
	);
	unresolved.rollback().await?;
	assert_eq!(counts(&mut observer).await?, (0, 0, 0));
	for commit in [false, true] {
		let mut tx = db.begin().await?;
		let prepared = ingest_tx(&mut tx, &[], &now, &charges, None).await?;
		assert_eq!(
			prepared.dispositions,
			[] as [edda_galaxy_contract::MarketDisposition; 0]
		);
		let details = crate::tiered::ingest_source_batch_tx(
			&mut tx,
			&[crate::tiered::SourceWrite::Details(&first)],
		)
		.await?;
		assert!(details[0].detail_written);
		let report = ingest_tx(&mut tx, &details[0].pending_commerce, &now, &charges, None).await?;
		assert_eq!(report.dispositions.len(), 1);
		// R13: successful market validation/release must preserve the caller's
		// initially deferred mode for unrelated constraints.
		sqlx::query("INSERT INTO public.unrelated_child VALUES(1)")
			.execute(&mut *tx)
			.await?;
		sqlx::query("INSERT INTO public.unrelated_parent VALUES(1)")
			.execute(&mut *tx)
			.await?;
		sqlx::query("INSERT INTO public.import_checkpoint VALUES(1)")
			.execute(&mut *tx)
			.await?;
		assert_eq!(counts(&mut observer).await?, (0, 0, 0));
		if commit {
			tx.commit().await?;
		} else {
			tx.rollback().await?;
		}
		assert_eq!(
			counts(&mut observer).await?,
			if commit { (1, 1, 1) } else { (0, 0, 0) }
		);
	}
	// Nor may the probe broaden an explicitly immediate caller mode.
	let mut immediate = db.begin().await?;
	sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
		.execute(&mut *immediate)
		.await?;
	ingest_tx(&mut immediate, &[], &now, &charges, None).await?;
	let mut negative = sqlx::Acquire::begin(&mut immediate).await?;
	let error = sqlx::query("INSERT INTO public.unrelated_child VALUES(999)")
		.execute(&mut *negative)
		.await
		.unwrap_err();
	assert_eq!(
		error
			.as_database_error()
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("23503")
	);
	negative.rollback().await?;
	immediate.rollback().await?;
	let second = input(2, &now)?;
	let mut tx = db.begin().await?;
	crate::tiered::ingest_index_tx(&mut tx, &second.directory, &second.directory_evidence).await?;
	let error = ingest_tx(&mut tx, &second.commerce, &now, &charges, None)
		.await
		.unwrap_err();
	assert!(
		error
			.to_string()
			.contains("market lock must precede directory")
	);
	tx.rollback().await?;
	assert_eq!(counts(&mut observer).await?, (1, 1, 1));
	// Cancel after the released market savepoint but before the outer checkpoint
	// commit. A separate reader sees only the previous committed batch throughout.
	let mut writer = database.connect().await?;
	let cancelled = input(3, &now)?;
	let (ready, wait) = tokio::sync::oneshot::channel();
	let task = tokio::spawn(async move {
		let mut tx = writer.begin().await?;
		sqlx::query("SELECT pg_advisory_xact_lock($1)")
			.bind(MARKET_ADVISORY_LOCK)
			.execute(&mut *tx)
			.await?;
		crate::tiered::ingest_details_tx(&mut tx, &cancelled).await?;
		ingest_tx(&mut tx, &cancelled.commerce, &now, &charges, None).await?;
		sqlx::query("INSERT INTO public.import_checkpoint VALUES(3)")
			.execute(&mut *tx)
			.await?;
		let _ = ready.send(());
		std::future::pending::<()>().await;
		Ok::<_, anyhow::Error>(())
	});
	wait.await?;
	assert_eq!(counts(&mut observer).await?, (1, 1, 1));
	task.abort();
	assert!(task.await.unwrap_err().is_cancelled());
	// Waiting for the owned writer's lock also waits for its rollback to finish.
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(MARKET_ADVISORY_LOCK)
		.execute(&mut observer)
		.await?;
	assert_eq!(counts(&mut observer).await?, (1, 1, 1));
	let memberships: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.membership")
		.fetch_one(&mut observer)
		.await?;
	assert_eq!(memberships, 1);
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"atomic_import_market_composition","index_details_market_checkpoint_atomic":true,"rollback_and_cancellation":true,"reversed_lock_order_refused":true,"outer_constraint_modes_preserved":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	db.close().await?;
	observer.close().await?;
	pg.stop().await?;
	Ok(())
}
