use super::*;
use chrono::Utc;
use edda_test_support::IsolatedPostgres;
use sha2::Digest;
use std::{
	collections::BTreeMap,
	os::unix::fs::{MetadataExt, PermissionsExt, symlink},
};
#[allow(dead_code)]
#[path = "../../tests/tiered_measurement/footprint.rs"]
mod footprint;
fn args(root: &Path) -> Result<Args> {
	let source = root.join("source");
	fs::create_dir_all(&source)?;
	Ok(Args {
		database_url: "explicit-unused-synthetic".into(),
		sync_root: None,
		overall_root: vec![root.into()],
		source_root: vec![source],
		latest_root: vec![],
		no_latest: true,
		history_root: vec![],
		no_history: true,
		staging_root: vec![],
		no_staging: true,
		backup_root: vec![],
		no_backups: true,
		remaining_download_bytes: 0,
		output: root.join("charges.json"),
		max_entries: 100_000,
		scan_seconds: 30,
		freshness_seconds: 60,
		report_bound: 64 * 1024,
		interval_seconds: 0,
		runs: 1,
	})
}
fn guard() -> Guard {
	Guard {
		cancel: Cancel::default(),
		deadline: Instant::now() + Duration::from_secs(10),
		max_entries: 100_000,
	}
}
#[test]
fn epoch_marker_blocks_acquisition_staging_and_commit_without_refund() -> Result<()> {
	let owned = tempfile::tempdir()?;
	let a = args(owned.path())?;
	let roots = a.roots()?;
	fs::write(&a.output, b"prior synthetic ledger")?;
	let publisher = Publisher::acquire(&a.output, &roots)?;
	let pending = publisher.stage_legacy(b"replacement synthetic ledger")?;
	let epoch = publisher.context_epoch_path()?;
	// A cooperative future epoch creator must hold this same producer lock.
	// Also refuse unexpected/restored entries introduced after acquisition.
	fs::write(&epoch, b"synthetic durable stop marker; not ownership")?;
	ensure!(
		publisher.commit_legacy(&pending).is_err(),
		"epoch permitted rename"
	);
	ensure!(
		fs::read(&a.output)? == b"prior synthetic ledger",
		"prior ledger changed"
	);
	drop(pending);
	ensure!(!publisher.pending.exists(), "owned pending file retained");
	ensure!(
		publisher.stage_legacy(b"lower charge").is_err(),
		"epoch permitted staging"
	);
	drop(publisher);
	ensure!(epoch.exists(), "owner drop refunded epoch");
	ensure!(
		Publisher::acquire(&a.output, &roots).is_err(),
		"free lock authorized takeover"
	);
	ensure!(
		fs::read(&a.output)? == b"prior synthetic ledger",
		"reacquisition changed ledger"
	);
	// Only this fixture removes its marker. Production has no removal/recovery API.
	fs::remove_file(&epoch)?;
	let publisher = Publisher::acquire(&a.output, &roots)?;
	let pending = publisher.stage_legacy(b"absent-marker compatibility")?;
	publisher.commit_legacy(&pending)?;
	drop(pending);
	ensure!(
		fs::read(&a.output)? == b"absent-marker compatibility",
		"legacy publication failed"
	);
	Ok(())
}
#[test]
fn every_epoch_entry_fails_closed_without_parsing_or_cleanup() -> Result<()> {
	for kind in [
		"empty",
		"malformed",
		"directory",
		"dangling-symlink",
		"hardlink",
	] {
		let owned = tempfile::tempdir()?;
		let a = args(owned.path())?;
		let roots = a.roots()?;
		fs::write(&a.output, b"unchanged")?;
		let publisher = Publisher::acquire(&a.output, &roots)?;
		let epoch = publisher.context_epoch_path()?;
		match kind {
			"empty" => fs::write(&epoch, b"")?,
			"malformed" => fs::write(&epoch, b"{not a receipt")?,
			"directory" => fs::create_dir(&epoch)?,
			"dangling-symlink" => symlink(owned.path().join("absent"), &epoch)?,
			"hardlink" => fs::hard_link(&a.output, &epoch)?,
			_ => unreachable!(),
		}
		let before = fs::symlink_metadata(&epoch)?;
		ensure!(
			publisher.stage_legacy(b"replacement").is_err(),
			"entry permitted staging"
		);
		ensure!(!publisher.pending.exists(), "refusal created pending file");
		drop(publisher);
		ensure!(
			Publisher::acquire(&a.output, &roots).is_err(),
			"entry permitted acquisition"
		);
		let after = fs::symlink_metadata(&epoch)?;
		ensure!(
			(before.dev(), before.ino(), before.len()) == (after.dev(), after.ino(), after.len()),
			"marker altered"
		);
		ensure!(fs::read(&a.output)? == b"unchanged", "entry changed ledger");
	}
	Ok(())
}
fn root(path: &Path, category: Category, postgres: bool) -> Root {
	Root {
		path: path.into(),
		category,
		postgres,
	}
}
#[test]
fn aliases_categories_directories_sparse_and_physical_relation_priority() -> Result<()> {
	let owned = tempfile::tempdir()?;
	let path = owned.path();
	let source = path.join("source");
	let history = path.join("history");
	let backup = path.join("backup");
	let staging = path.join("staging");
	for p in [&source, &history, &backup, &staging] {
		fs::create_dir(p)?;
	}
	let file = source.join("synthetic");
	fs::write(&file, vec![7; 8192])?;
	for p in [&history, &backup, &staging] {
		fs::hard_link(&file, p.join("alias"))?;
	}
	let sparse = source.join("sparse");
	File::create(&sparse)?.set_len(16 * 1024 * 1024)?;
	let roots = vec![
		root(path, Category::Overall, false),
		root(&source, Category::Overall, false),
		root(&history, Category::History, false),
		root(&backup, Category::Backup, false),
		root(&staging, Category::Staging, false),
	];
	let inventory = inventory::walk(&roots, &guard())?;
	let a = inventory::account(&inventory, &BTreeSet::new())?;
	let unique: BTreeMap<_, _> = inventory
		.entries
		.iter()
		.map(|e| (e.inode, e.bytes))
		.collect();
	ensure!(
		a.filesystem_f == unique.values().sum::<u64>(),
		"overall inode deduplication"
	);
	ensure!(
		a.backup == fs::metadata(&backup)?.blocks() * 512 + fs::metadata(&file)?.blocks() * 512,
		"backup alias priority"
	);
	ensure!(
		a.history == fs::metadata(&history)?.blocks() * 512
			&& a.staging == fs::metadata(&staging)?.blocks() * 512,
		"directory allocation/category alias dedup"
	);
	ensure!(
		fs::metadata(&sparse)?.blocks() * 512 < fs::metadata(&sparse)?.len(),
		"fixture file is not sparse"
	);
	let relations = BTreeSet::from([file.clone()]);
	let a = inventory::account(&inventory, &relations)?;
	ensure!(
		a.physical_market_d == fs::metadata(file)?.blocks() * 512
			&& a.physical_relation_external_aliases == 1,
		"D/E relation alias priority"
	);
	ensure!(
		a.external_market_e
			== [&history, &backup, &staging]
				.iter()
				.map(|p| fs::metadata(p).unwrap().blocks() * 512)
				.sum::<u64>(),
		"physical market inode charged twice"
	);
	Ok(())
}
#[test]
fn wal_tablespace_symlinks_and_query_temp_are_counted_once() -> Result<()> {
	let owned = tempfile::tempdir()?;
	let pg = owned.path().join("pg");
	let wal = owned.path().join("external-wal");
	let ts = owned.path().join("tablespace");
	for p in [&pg, &wal, &ts] {
		fs::create_dir(p)?;
	}
	fs::write(wal.join("00000001"), vec![7; 8192])?;
	let temp = ts.join("PG_synthetic").join("pgsql_tmp");
	fs::create_dir_all(&temp)?;
	fs::write(temp.join("pgsql_tmp_synthetic"), vec![9; 4096])?;
	symlink(&wal, pg.join("pg_wal"))?;
	fs::create_dir(pg.join("pg_tblspc"))?;
	symlink(&ts, pg.join("pg_tblspc/123"))?;
	let mut roots = storage_roots(&pg, vec![ts.to_str().unwrap().into()])?;
	roots.push(root(owned.path(), Category::Overall, false));
	let observed = inventory::walk(&roots, &guard())?;
	let a = inventory::account(&observed, &BTreeSet::new())?;
	let unique: BTreeMap<_, _> = observed
		.entries
		.iter()
		.map(|e| (e.inode, e.bytes))
		.collect();
	ensure!(
		a.filesystem_f == unique.values().sum::<u64>(),
		"WAL/tablespaces double counted"
	);
	let directories: BTreeMap<_, _> = observed
		.entries
		.iter()
		.filter(|e| e.pg_directory)
		.map(|e| (e.inode, e.bytes))
		.collect();
	// The pgsql_tmp directory's own blocks count as query temp too. APFS reports
	// zero blocks for directories; ext4 does not.
	let query_temp: BTreeMap<_, _> = observed
		.entries
		.iter()
		.filter(|e| e.query_temp)
		.map(|e| (e.inode, e.bytes))
		.collect();
	let temp_file = fs::metadata(temp.join("pgsql_tmp_synthetic"))?;
	ensure!(
		query_temp.contains_key(&(temp_file.dev(), temp_file.ino()))
			&& a.query_temp_bytes == query_temp.values().sum::<u64>()
			&& a.query_temp_bytes >= temp_file.blocks() * 512
			&& a.pg_directory_bytes == directories.values().sum::<u64>(),
		"PG temp/directory allocated blocks missing"
	);
	let outside = tempfile::tempdir()?;
	symlink(outside.path(), pg.join("unexpected"))?;
	ensure!(
		inventory::walk(&roots, &guard()).is_err(),
		"unaccounted symlink accepted"
	);
	Ok(())
}
#[test]
fn bounds_missing_costs_inaccessible_cancellation_and_category_declarations() -> Result<()> {
	let owned = tempfile::tempdir()?;
	let mut a = args(owned.path())?;
	a.validate()?;
	a.no_history = false;
	ensure!(a.validate().is_err(), "unknown category silently zero");
	a.no_history = true;
	a.max_entries = 0;
	ensure!(a.validate().is_err(), "unbounded entries accepted");
	a.max_entries = 100;
	a.freshness_seconds = 61;
	ensure!(a.validate().is_err(), "freshness exceeds 60 seconds");
	let missing = root(&owned.path().join("missing"), Category::Backup, false);
	ensure!(
		inventory::walk(&[missing], &guard()).is_err(),
		"missing declared charge accepted"
	);
	let locked = owned.path().join("inaccessible");
	fs::create_dir(&locked)?;
	fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
	let result = inventory::walk(&[root(&locked, Category::Overall, false)], &guard());
	fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
	ensure!(result.is_err(), "inaccessible directory accepted");
	let roots = [root(owned.path(), Category::Overall, false)];
	let g = guard();
	g.cancel.cancel();
	ensure!(
		inventory::walk(&roots, &g).is_err(),
		"cancelled walk accepted"
	);
	let mut g = guard();
	g.max_entries = 1;
	ensure!(inventory::walk(&roots, &g).is_err(), "entry bound ignored");
	let mut g = guard();
	g.deadline = Instant::now();
	ensure!(
		inventory::walk(&roots, &g).is_err(),
		"expired traversal accepted"
	);
	let g = guard();
	let cancel = g.cancel.clone();
	let mut calls = 0;
	ensure!(
		inventory::walk_hook(&roots, &g, || {
			calls += 1;
			if calls == 2 {
				cancel.cancel();
			}
		})
		.is_err(),
		"mid-walk cancellation ignored"
	);
	Ok(())
}
#[test]
fn exact_formula_sparse_sql_delta_fixed_caps_and_bounded_serialization() -> Result<()> {
	let a = inventory::Allocation {
		filesystem_f: 100_000,
		physical_market_d: 40_000,
		external_market_e: 10_000,
		history: 4_000,
		staging: 3_000,
		backup: 3_000,
		..Default::default()
	};
	let c = calculate(
		&a,
		20_000,
		30_000,
		777,
		100 * 1024 * 1024 * 1024,
		"2026-01-01T00:00:00.000000000Z",
		"2026-01-01T00:01:00.000000000Z",
	)?;
	ensure!(
		c.charges.staging_bytes == Some(23_000)
			&& c.charges.overall_other_bytes == Some(50_000 + 777 + MARGIN),
		"frozen F-D-E/delta formula changed"
	);
	let mut sparse = a;
	sparse.physical_market_d = 1_000;
	let c = calculate(
		&sparse,
		20_000,
		30_000,
		0,
		100 * 1024 * 1024 * 1024,
		"a",
		"b",
	)?;
	ensure!(
		c.charges.staging_bytes == Some(3_000)
			&& c.charges.overall_other_bytes == Some(89_000 + MARGIN),
		"sparse relation SQL must not be understated"
	);
	ensure!(
		calculate(&sparse, MARKET_BUDGET_BYTES, 1, 0, u64::MAX, "a", "b").is_err(),
		"market reserve ignored"
	);
	ensure!(
		calculate(&sparse, 1, 1, OVERALL_CEILING_BYTES, u64::MAX, "a", "b").is_err(),
		"overall cap ignored"
	);
	let raised = StorageLimit {
		ceiling_bytes: Some(300_000_000_000),
		disk_floor: None,
	};
	let measured = calculate_with_context(
		&sparse,
		1,
		1,
		Reservations {
			limit: &raised,
			remaining_download: 240_000_000_000,
			context_prepaid: Some(0),
		},
		u64::MAX,
		"a",
		"b",
	)?;
	assert_eq!(measured.audit["overall_cap"], 300_000_000_000u64);
	ensure!(
		calculate(&sparse, 1, 1, 0, MARGIN, "a", "b").is_err(),
		"free margin/reserve ignored"
	);
	ensure!(
		calculate(&sparse, 1, 1, u64::MAX, u64::MAX, "a", "b").is_err(),
		"overflow accepted"
	);
	ensure!(
		encode(&c.charges, 10).is_err(),
		"oversized charge output accepted"
	);
	let _: VerifiedCharges = serde_json::from_slice(&encode(&c.charges, 1024)?)?;
	ensure!(
		fresh("b", "c", "a", &guard()).is_err() && fresh("a", "b", "b", &guard()).is_err(),
		"clock rollback/stale publication accepted"
	);
	Ok(())
}
#[test]
fn producer_lock_and_private_publication_parent() -> Result<()> {
	let owned = tempfile::tempdir()?;
	let a = args(owned.path())?;
	let roots = a.roots()?;
	let first = Publisher::acquire(&a.output, &roots)?;
	ensure!(
		Publisher::acquire(&a.output, &roots).is_err(),
		"producer lock is not exclusive"
	);
	drop(first);
	let second = Publisher::acquire(&a.output, &roots)?;
	drop(second);
	let path = owned.path().join("unsafe");
	fs::create_dir(&path)?;
	fs::set_permissions(&path, fs::Permissions::from_mode(0o777))?;
	ensure!(
		Publisher::acquire(&path.join("out"), &roots).is_err(),
		"world-writable publication accepted"
	);
	let alias = owned.path().join("alias");
	symlink(&a.output, &alias)?;
	ensure!(
		Publisher::acquire(&alias, &[]).is_err(),
		"unaccounted publication parent accepted"
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned synthetic PostgreSQL ledger proof; 256 MiB / 180 seconds"]
async fn ledger_owned_postgres() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), pg_proof()).await??;
	Ok(())
}
async fn pg_proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=pg_body(&pg,&monitor)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("owned cluster allocation bound"))};
	drop(monitor);
	pg.stop().await?;
	result
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn pg_body(pg: &IsolatedPostgres, monitor: &footprint::Monitor) -> Result<()> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::tiered::migrate_tiered(&mut db).await?;
	let owned = tempfile::tempdir()?;
	let mut a = args(owned.path())?;
	// Declare the complete owned cluster too, covering its log/socket/parent costs.
	a.overall_root.push(pg.root().into());
	let publisher = Publisher::acquire(&a.output, &a.roots()?)?;
	let (empty, g) = measure(&mut db, &a, Cancel::default()).await?;
	publisher
		.publish(&mut db, &empty, &g, a.report_bound)
		.await?;
	let old = fs::read(&a.output)?;
	let charges: VerifiedCharges = serde_json::from_slice(&old)?;
	let now = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
	// A backend operation proves the exact published strict type is consumable.
	markets::ingest(&mut db, &[], &now, &charges).await?;
	let mut noise = String::with_capacity(1024 * 64);
	for n in 0..1024_u64 {
		std::fmt::Write::write_fmt(
			&mut noise,
			format_args!("{:x}", sha2::Sha256::digest(n.to_be_bytes())),
		)?;
	}
	let source = json!({"id64":1,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"stations":[{"id":1,"name":"Synthetic","market":{"updateTime":now,"commodities":[{"name":"gold","supply":1,"syntheticValue":noise}]}}]});
	let input =
		edda_galaxy::tiered::spansh_record(&source, edda_galaxy_contract::World::Live, None)?;
	edda_galaxy::tiered::ingest_index(&mut db, &input.directory, &input.directory_evidence).await?;
	markets::ingest(&mut db, &input.commerce, &now, &charges).await?;
	for command in ["VACUUM edda_market.observation", "CHECKPOINT"] {
		sqlx::query(command).execute(&mut db).await?;
	}
	let ts = pg.root().join("owned-tablespace");
	fs::create_dir(&ts)?;
	// Only this disposable fixture's relation placement is changed, then restored.
	let quoted = ts.to_str().unwrap().replace('\'', "''");
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"CREATE TABLESPACE ledger_fixture_space LOCATION '{quoted}'"
	)))
	.execute(&mut db)
	.await?;
	sqlx::query("ALTER TABLE edda_market.observation SET TABLESPACE ledger_fixture_space")
		.execute(&mut db)
		.await?;
	let mut temp = database.connect().await?;
	sqlx::raw_sql("BEGIN; SET LOCAL work_mem='64kB'; DECLARE ledger_fixture_cursor SCROLL CURSOR FOR SELECT repeat(md5(n::text),32) FROM generate_series(1,3000)n ORDER BY 1; FETCH 1 FROM ledger_fixture_cursor").execute(&mut temp).await?;
	let (full, g) = measure(&mut db, &a, Cancel::default()).await?;
	ensure!(
		full.audit["allocation"]["physical_market_d"]
			.as_u64()
			.unwrap()
			> empty.audit["allocation"]["physical_market_d"]
				.as_u64()
				.unwrap(),
		"actual relation/TOAST/index allocation not measured"
	);
	ensure!(
		full.audit["allocation"]["query_temp_bytes"]
			.as_u64()
			.unwrap()
			> 0,
		"actual query-temp files not charged"
	);
	let cat = catalog(&mut db, a.max_entries).await?;
	ensure!(
		cat.relations.iter().any(|p| p.starts_with(&ts)),
		"market tablespace relation paths missing"
	);
	let mut roots = a.roots()?;
	roots.extend(cat.roots);
	let inv = inventory::walk(&roots, &guard())?;
	let unique: BTreeMap<_, _> = inv.entries.iter().map(|e| (e.inode, e.bytes)).collect();
	ensure!(
		inventory::account(&inv, &cat.relations)?.filesystem_f == unique.values().sum::<u64>(),
		"WAL/tablespace overlap double count"
	);
	publisher
		.publish(&mut db, &full, &g, a.report_bound)
		.await?;
	let saved = fs::read(&a.output)?;
	ensure!(
		publisher.publish(&mut db, &full, &g, 10).await.is_err() && fs::read(&a.output)? == saved,
		"oversized publication changed prior charges"
	);
	let expired = Guard {
		deadline: Instant::now(),
		..guard()
	};
	ensure!(
		publisher
			.publish(&mut db, &full, &expired, a.report_bound)
			.await
			.is_err()
			&& fs::read(&a.output)? == saved,
		"stale publication changed prior charges"
	);
	let stale = Computed {
		charges: VerifiedCharges {
			valid_until: full.charges.measured_at.clone(),
			..full.charges.clone()
		},
		audit: json!({}),
	};
	ensure!(
		publisher
			.publish(&mut db, &stale, &g, a.report_bound)
			.await
			.is_err()
			&& fs::read(&a.output)? == saved,
		"database-clock stale window changed ledger"
	);
	let mut past = full.charges.clone();
	past.measured_at = (DateTime::parse_from_rfc3339(&past.measured_at)? - TimeDelta::seconds(120))
		.to_rfc3339_opts(SecondsFormat::Nanos, true);
	past.valid_until = (DateTime::parse_from_rfc3339(&past.valid_until)? - TimeDelta::seconds(120))
		.to_rfc3339_opts(SecondsFormat::Nanos, true);
	let stale = Computed {
		charges: past,
		audit: json!({}),
	};
	ensure!(
		publisher
			.publish(&mut db, &stale, &g, a.report_bound)
			.await
			.is_err()
			&& fs::read(&a.output)? == saved,
		"expired server clock publication changed ledger"
	);
	let cancelled_guard = guard();
	cancelled_guard.cancel.cancel();
	ensure!(
		publisher
			.publish(&mut db, &full, &cancelled_guard, a.report_bound)
			.await
			.is_err(),
		"cancelled publication accepted"
	);
	sqlx::raw_sql("CLOSE ledger_fixture_cursor; ROLLBACK")
		.execute(&mut temp)
		.await?;
	for command in [
		"ALTER TABLE edda_market.observation SET TABLESPACE pg_default",
		"DROP TABLESPACE ledger_fixture_space",
	] {
		sqlx::query(command).execute(&mut db).await?;
	}
	let mut producer = database.connect().await?;
	let saved = fs::read(&a.output)?;
	a.report_bound = 1024;
	ensure!(
		refresh(&mut producer, &a, &publisher, &Cancel::default())
			.await
			.is_err()
			&& fs::read(&a.output)? == saved,
		"oversized audit published charges"
	);
	a.report_bound = 64 * 1024;
	a.interval_seconds = 1;
	a.runs = 2;
	refresh(&mut producer, &a, &publisher, &Cancel::default()).await?;
	let cancel = Cancel::default();
	let trigger = cancel.clone();
	let output = a.output.clone();
	let original_inode = fs::metadata(&output)?.ino();
	let watch = tokio::spawn(async move {
		for _ in 0..200 {
			if fs::metadata(&output).is_ok_and(|m| m.ino() != original_inode) {
				trigger.cancel();
				return;
			}
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		trigger.cancel();
	});
	a.interval_seconds = 60;
	tokio::time::timeout(
		Duration::from_secs(2),
		refresh(&mut producer, &a, &publisher, &cancel),
	)
	.await??;
	watch.await?;
	monitor.check()?;
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"test":"ledger-owned-synthetic","charges":full.charges,"audit":full.audit,"cluster":monitor.summary()})
	);
	Ok(())
}

#[tokio::test]
async fn interval_wait_is_cancellable_and_cli_requires_explicit_zero_costs() -> Result<()> {
	let cancel = Cancel::default();
	let copy = cancel.clone();
	let waiter = tokio::spawn(async move {
		cancelled(&copy).await;
	});
	cancel.cancel();
	tokio::time::timeout(Duration::from_millis(100), waiter).await??;
	let owned = tempfile::tempdir()?;
	let mut a = args(owned.path())?;
	a.interval_seconds = 1;
	a.runs = 2;
	a.validate()?;
	a.runs = 129;
	ensure!(a.validate().is_err(), "unbounded interval run count");
	a.runs = 2;
	a.report_bound = MAX_OUTPUT + 1;
	ensure!(a.validate().is_err(), "unbounded cumulative stdout");
	ensure!(
		Args::try_parse_from(["galaxy-ledger", "--database-url", "synthetic"]).is_err(),
		"implicit paths/categories/reservation accepted"
	);
	Ok(())
}
#[test]
fn publication_rejects_replaced_parent_and_unlinked_lock() -> Result<()> {
	let owned = tempfile::tempdir()?;
	let mut a = args(owned.path())?;
	let dir = owned.path().join("protected");
	fs::create_dir(&dir)?;
	a.output = dir.join("charges.json");
	let publisher = Publisher::acquire(&a.output, &a.roots()?)?;
	fs::rename(&dir, owned.path().join("moved"))?;
	fs::create_dir(&dir)?;
	ensure!(
		publisher.check_identity().is_err(),
		"replaced publication parent accepted"
	);
	drop(publisher);
	let publisher = Publisher::acquire(&a.output, &a.roots()?)?;
	fs::remove_file(&publisher.lock_path)?;
	File::create(&publisher.lock_path)?;
	ensure!(
		publisher.check_identity().is_err(),
		"unlinked producer lock accepted"
	);
	Ok(())
}
