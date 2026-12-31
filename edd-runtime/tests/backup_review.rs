//! A restore copies no access rights to the database, and a failed restore is marked.

#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edd_runtime::{
	RoleSet,
	backup::{self, BackupLimits, BackupOptions, LocalTools, RestoreOptions},
	configure_roles,
};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::Row;
use std::{fs, path::Path};
fn directory(path: &Path) -> Result<()> {
	use std::os::unix::fs::DirBuilderExt;
	fs::DirBuilder::new().mode(0o700).create(path)?;
	Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
	use std::{io::Write, os::unix::fs::OpenOptionsExt};
	let mut file = fs::OpenOptions::new()
		.create_new(true)
		.write(true)
		.mode(0o600)
		.open(path)?;
	file.write_all(bytes)?;
	file.sync_all()?;
	Ok(())
}
fn local(cluster: &IsolatedPostgres) -> LocalTools {
	LocalTools {
		bin_dir: cluster.bin_dir().into(),
		socket_dir: cluster.socket_dir(),
		same_host_untunneled_unix_socket: true,
	}
}
fn duplicate_bundle(source: &Path, target: &Path) -> Result<()> {
	directory(target)?;
	directory(&target.join("archive"))?;
	directory(&target.join("archive/records"))?;
	directory(&target.join("archive/batches"))?;
	for name in [
		"manifest.json",
		"database.dump",
		"archive/enrollment.json",
		"archive/processing.jsonl",
	] {
		fs::copy(source.join(name), target.join(name))?;
	}
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated backup TOC/database-ACL and failed-postflight quarantine review"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn restore_excludes_database_access_and_durably_marks_failed_postflight() -> Result<()> {
	let source = IsolatedPostgres::start().await?;
	let source_db = source.create_database().await?;
	let mut db = source_db.connect().await?;
	edd_runtime::migrate(&mut db).await?;
	let roles = RoleSet::with_prefix(source_db.name());
	configure_roles(&mut db, &roles).await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"ALTER ROLE {} LOGIN",
		roles.public_reader
	)))
	.execute(&mut db)
	.await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"GRANT CONNECT ON DATABASE {} TO {}",
		source_db.name(),
		roles.public_reader
	)))
	.execute(&mut db)
	.await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"ALTER DATABASE {} CONNECTION LIMIT 7",
		source_db.name()
	)))
	.execute(&mut db)
	.await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"ALTER DATABASE {} SET application_name='SOURCE-ONLY-BACKUP-PROPERTY'",
		source_db.name()
	)))
	.execute(&mut db)
	.await?;
	// Statement statistics are installed by some other superuser, who also lets a
	// collector outside the role manifest reset them. None of it is dumped.
	sqlx::raw_sql(
		"CREATE ROLE statistics_owner SUPERUSER; CREATE ROLE statistics_collector LOGIN;
		SET ROLE statistics_owner; CREATE EXTENSION pg_stat_statements SCHEMA public; RESET ROLE;
		REVOKE ALL ON public.pg_stat_statements, public.pg_stat_statements_info FROM PUBLIC;
		GRANT EXECUTE ON FUNCTION public.pg_stat_statements_reset(oid, oid, bigint, boolean) TO statistics_collector",
	)
	.execute(&mut db)
	.await?;
	let archive = source.root().join("archive");
	directory(&archive)?;
	directory(&archive.join("records"))?;
	directory(&archive.join("batches"))?;
	write(&archive.join("store.lock"), b"")?;
	write(&archive.join("processing.jsonl"), b"")?;
	write(
		&archive.join("enrollment.json"),
		&serde_json::to_vec(
			&json!({"collector_id":"review-collector","stream_id":"review-stream"}),
		)?,
	)?;
	// A table added to the extension would silently be missing from the dump.
	sqlx::raw_sql(
		"CREATE TABLE public.kept(); ALTER EXTENSION pg_stat_statements ADD TABLE \
		public.kept",
	)
	.execute(&mut db)
	.await?;
	let refused = backup::backup(
		&mut db,
		&BackupOptions {
			further: Vec::new(),
			local: local(&source),
			archive_dir: archive.clone(),
			output_dir: source.root().join("refused"),
			limits: BackupLimits::default(),
			service_connect: Vec::new(),
		},
	)
	.await
	.unwrap_err();
	ensure!(
		refused
			.to_string()
			.contains("unsupported non-core backup objects"),
		"{refused:#}"
	);
	sqlx::raw_sql(
		"ALTER EXTENSION pg_stat_statements DROP TABLE public.kept; DROP TABLE \
		public.kept",
	)
	.execute(&mut db)
	.await?;
	let bundle = source.root().join("bundle");
	let result = backup::backup(
		&mut db,
		&BackupOptions {
			further: Vec::new(),
			local: local(&source),
			archive_dir: archive,
			output_dir: bundle.clone(),
			limits: BackupLimits::default(),
			service_connect: Vec::new(),
		},
	)
	.await?;
	ensure!(result["status"] == "backed_up");
	let target = IsolatedPostgres::start().await?;
	let target_db = target.create_database().await?;
	let mut restored = target_db.connect().await?;
	let raw = target.root().join("restored-archive");
	let result = backup::restore(
		&mut restored,
		&RestoreOptions {
			further: Vec::new(),
			local: local(&target),
			bundle_dir: bundle.clone(),
			archive_dir: raw.clone(),
			limits: BackupLimits::default(),
		},
	)
	.await?;
	ensure!(result["status"] == "restored_offline" && !raw.join(".restore-incomplete").exists());
	let acl = sqlx::query(
		"SELECT datconnlimit,pg_catalog.has_database_privilege($1,oid,'CONNECT') \
		AS reader_connect,coalesce((SELECT array_to_string(setconfig,',') FROM \
		pg_catalog.pg_db_role_setting WHERE setdatabase=d.oid AND setrole=0),'') \
		AS defaults FROM pg_catalog.pg_database d \
		WHERE datname=current_database()",
	)
	.bind(&roles.public_reader)
	.fetch_one(&mut restored)
	.await?;
	ensure!(
		acl.get::<i32, _>("datconnlimit") == -1
			&& !acl.get::<bool, _>("reader_connect")
			&& !acl.get::<String, _>("defaults").contains("SOURCE-ONLY"),
		"source database properties/access escaped TOC filtering"
	);
	let extension: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_extension WHERE \
		extname='pg_stat_statements')",
	)
	.fetch_one(&mut restored)
	.await?;
	ensure!(!extension, "restore needs the statistics library");
	ensure!(
		!edd_runtime::verify_bound_configuration(&mut restored, &roles)
			.await?
			.reader_can_log_in,
		"source reader LOGIN escaped separate role manifest"
	);
	// Corrupt only a declared postflight invariant, retaining valid dump/archive
	// hashes. Restore SQL completes, then the generation check must quarantine it.
	let bad = source.root().join("postflight-mismatch");
	duplicate_bundle(&bundle, &bad)?;
	let mut manifest: Value = serde_json::from_slice(&fs::read(bad.join("manifest.json"))?)?;
	manifest["catalog_generation"] = json!(manifest["catalog_generation"].as_i64().unwrap() + 1);
	fs::write(bad.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
	let failed_db = target.create_database().await?;
	let mut failed = failed_db.connect().await?;
	let failed_raw = target.root().join("failed-archive");
	let error = backup::restore(
		&mut failed,
		&RestoreOptions {
			further: Vec::new(),
			local: local(&target),
			bundle_dir: bad,
			archive_dir: failed_raw.clone(),
			limits: BackupLimits::default(),
		},
	)
	.await
	.err()
	.context("postflight mismatch was accepted")?;
	ensure!(
		format!("{error:#}").contains("checkpoint mismatch"),
		"wrong postflight failure: {error:#}"
	);
	ensure!(
		failed_raw.join(".restore-incomplete").is_file(),
		"failed restore raw authority lacks durable quarantine marker"
	);
	let unavailable = edd_private_journal::ArchiveIndex::scan(&failed_raw, 100)
		.err()
		.context("raw replay reader accepted quarantined restore")?;
	ensure!(
		unavailable
			.to_string()
			.contains("restore archive is incomplete")
	);
	let closed: bool = sqlx::query_scalar(
		"SELECT NOT pg_catalog.has_database_privilege($1,current_database(),'CONNECT')",
	)
	.bind(&roles.public_reader)
	.fetch_one(&mut failed)
	.await?;
	ensure!(closed);
	source.assert_storage_bound()?;
	target.assert_storage_bound()?;
	Ok(())
}
