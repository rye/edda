//! Which details are proposed for removal when space is short, and when such a plan is refused.

#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
#[path = "../../edd-cache/tests/support/mod.rs"]
mod cache_support;
#[path = "../../edd-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edd-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use clap::Parser;

#[derive(Parser)]
struct CacheCli {
	#[command(subcommand)]
	command: edd_cache::operator::Command,
}
use edd_cache::{WatermarkSelection, select_watermark_plan};
use edd_catalog::retention::EvictionTier;
use edd_domain::{CoarseInterest, CommanderId, PositionLy, SystemAddress, SystemId};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::collections::BTreeMap;

struct Fixture {
	admin: PgConnection,
	cache: PgConnection,
	ids: BTreeMap<u64, SystemId>,
	policy: edd_cache::Policy,
	resource: resources::ResourceFixture,
	cluster: IsolatedPostgres,
}
fn limits() -> WatermarkSelection {
	WatermarkSelection {
		after_system_id: 0,
		max_examined_systems: 100,
		max_selected_systems: 2,
		max_selected_rows: 100,
		max_probe_rows: 1000,
		max_logical_tuple_bytes: 1024 * 1024,
		minimum_source_age_seconds: 86400,
	}
}
async fn interest(db: &mut PgConnection, revision: u64, x: f64) -> Result<()> {
	let now: String = sqlx::query_scalar(
		"SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC',\
		'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
	)
	.fetch_one(&mut *db)
	.await?;
	edd_cache::update_interest(
		db,
		&CoarseInterest {
			schema_version: 1,
			commander_id: CommanderId::new("synthetic")?,
			source_generation: "a".repeat(64),
			source_revision: revision,
			confirmed_position: Some(PositionLy { x, y: 0.0, z: 0.0 }),
			observed_at: Some(now),
			received_at_unix: None,
			transport_gap: false,
		},
	)
	.await?;
	Ok(())
}
impl Fixture {
	async fn new(allow_eviction: bool) -> Result<Self> {
		let cluster = IsolatedPostgres::start().await?;
		let database = cluster.create_database().await?;
		let mut admin = database.connect().await?;
		edd_runtime::migrate(&mut admin).await?;
		// Profiles as old as these migrations have owners with this prefix.
		let roles =
			edd_runtime::RoleSet::with_prefix(&database.name().replacen("edd_", "edda_", 1));
		edd_runtime::configure_roles(&mut admin, &roles).await?;
		let resource = resources::ResourceFixture::install(&mut admin).await?;
		let mut policy = cache_support::policy();
		policy.allow_eviction = allow_eviction;
		edd_cache::configure(&mut admin, &policy, None).await?;
		let mut systems = vec![];
		for (address, x, time) in [
			(100, Some(0.0), Some("2020-01-01T00:00:00Z")),
			(101, Some(1000.0), Some("2020-01-01T00:00:00Z")),
			(102, Some(2000.0), Some("2020-01-01T00:00:00Z")),
			(103, Some(3000.0), Some("2025-01-01T00:00:00Z")),
			(104, Some(4000.0), None),
			(105, None, Some("2020-01-01T00:00:00Z")),
			(106, Some(5000.0), Some("2020-01-01T00:00:00Z")),
			(107, Some(6000.0), Some("2020-01-01T00:00:00Z")),
			(108, Some(7000.0), Some("2099-01-01T00:00:00Z")),
		] {
			let mut body = common::body(
				1,
				&format!("Public {address} 1"),
				json!([]),
				json!({"polonium":1}),
			);
			body["observed_at"] = json!(time);
			systems.push(json!({
				"system_address":address.to_string(),
				"name":format!("Public {address}"),
				"provider":"edsm",
				"position_ly":x.map(|x|PositionLy{x,y:0.0,z:0.0}),
				"observed_at":"2020-01-01T00:00:00Z",
				"bodies":[body]
			}));
		}
		let source = common::Extract::from_systems(&systems, "watermark-selection-v1")?;
		edd_catalog::load_extract(&mut admin, &source.0).await?;
		let ids = sqlx::query_as::<_, (String, i64)>(
			"SELECT system_address::text,id FROM edda_catalog.system_catalog",
		)
		.fetch_all(&mut admin)
		.await?
		.into_iter()
		.map(|(a, id)| Ok((a.parse()?, SystemId::new(id)?)))
		.collect::<Result<BTreeMap<_, _>>>()?;
		interest(&mut admin, 1, 0.0).await?;
		edd_cache::set_pin(&mut admin, ids[&106], true).await?;
		let prepared = edd_prepared_source::PreparedSource::inspect(&source.0)?;
		edd_ingestion::register_prepared_source(&mut admin, &prepared).await?;
		let request = edd_ingestion::Request {
			systems: [SystemAddress::new(107)].into_iter().collect(),
			tier: edd_domain::DetailTier::BodyMaterials,
			priority: 1,
			reasons: ["lease-protection-control".into()].into_iter().collect(),
			policy_version: "lease-control-v1".into(),
			required_generation: 0,
			required_revision: 2,
			required_observed_after: None,
			retry_seconds: 3600,
			max_attempts: 2,
			max_bytes: 1_048_576,
			max_bodies: 100,
		};
		edd_ingestion::enqueue(&mut admin, &request).await?;
		edd_ingestion::claim(&mut admin, "watermark-lease", 300)
			.await?
			.context("active lease control missing")?;
		let login = format!("{}_cache_login", database.name());
		edd_runtime::authorize_login(&mut admin, &login, edd_runtime::ServiceCapability::Cache)
			.await?;
		let mut cache = PgConnection::connect_with(&database.options().username(&login)).await?;
		edd_runtime::verify_cache_service(&mut cache).await?;
		Ok(Self {
			admin,
			cache,
			ids,
			policy,
			resource,
			cluster,
		})
	}
	async fn pressure(&mut self) -> Result<()> {
		let mut p = self.resource.policy.clone();
		p.max_database_bytes = 1_048_576;
		edd_ingestion::configure_resource_policy(&mut self.admin, &p).await?;
		ensure!(
			edd_ingestion::observe_resources(&mut self.admin)
				.await?
				.pressure_latched
				.known()
				== Some(&true)
		);
		Ok(())
	}
	async fn plan(&mut self) -> Result<Value> {
		select_watermark_plan(&mut self.cache, EvictionTier::BodyMaterials, &limits()).await
	}
	async fn execute(&mut self, plan: &Value) -> Result<edd_catalog::retention::Eviction> {
		edd_cache::execute_eviction(
			&mut self.cache,
			plan["plan"]["plan_id"]
				.as_str()
				.context("plan missing")?
				.parse()?,
			plan["plan"]["catalog_generation"].as_i64().unwrap(),
		)
		.await
	}
	async fn counts(&mut self) -> Result<(i64, i64, i64)> {
		Ok(sqlx::query_as(
			"SELECT (SELECT count(*) FROM edda_catalog.system_catalog),(SELECT count(*) FROM \
			edda_catalog.body_catalog),(SELECT count(*) FROM \
			edda_catalog.body_material_observation)",
		)
		.fetch_one(&mut self.admin)
		.await?)
	}
}

#[tokio::test]
#[ignore = "owned isolated restricted cache bounded watermark selection, ranking/cost/protection and dry-run proof"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn restricted_selector_ranks_only_eligible_bounded_detail_without_deletion() -> Result<()> {
	let mut f = Fixture::new(false).await?;
	ensure!(f.plan().await?["status"] == "no_database_reclaim_target");
	f.pressure().await?;
	let before = f.counts().await?;
	let generation = edd_catalog::catalog_generation(&mut f.admin).await?;
	let plan = f.plan().await?;
	ensure!(plan["status"] == "planned", "selector failed: {plan}");
	ensure!(
		plan["ranking_version"] == "source-age-distance-v1"
			&& plan["automatic_execution"] == false
			&& plan["physical_reclaim_bytes"].is_null()
	);
	let candidates = plan["candidates"].as_array().unwrap();
	ensure!(
		candidates.len() == 2
			&& candidates[0]["system_id"] == f.ids[&102].get()
			&& candidates[1]["system_id"] == f.ids[&101].get(),
		"ranking mismatch: {plan}"
	);
	ensure!(
		plan["skipped_protected"] == 3
			&& plan["skipped_unknown_coordinates"] == 1
			&& plan["skipped_unknown_or_recent_source_time"] == 2
	);
	ensure!(
		f.counts().await? == before
			&& edd_catalog::catalog_generation(&mut f.admin).await? == generation
	);
	ensure!(
		f.execute(&plan).await.is_err(),
		"disabled policy executed selector plan"
	);
	let limits_path = f.cluster.root().join("watermark-limits.json");
	std::fs::write(&limits_path, serde_json::to_vec(&limits())?)?;
	let command = CacheCli::try_parse_from([
		"cache",
		"watermark-select",
		"--tier",
		"body-materials",
		"--limits-file",
		limits_path.to_str().unwrap(),
	])?
	.command;
	let cli = edd_cache::operator::execute(&mut f.cache, command).await?;
	ensure!(
		cli["status"] == "planned" && cli["dry_run"] == true && cli["automatic_execution"] == false
	);
	for sql in [
		"SELECT * FROM edda_cache.watermark_plan",
		"SELECT edda_ingestion.watermark_resource_snapshot()",
		"DELETE FROM edda_retention.eviction_item",
	] {
		ensure!(
			sqlx::query(sql).fetch_all(&mut f.cache).await.is_err(),
			"unexpected private mutation/read capability"
		);
	}
	let mut small = limits();
	small.max_examined_systems = 1;
	let page = select_watermark_plan(&mut f.cache, EvictionTier::BodyMaterials, &small).await?;
	ensure!(
		page["status"] == "no_eligible_within_budget"
			&& page["examined_systems"] == 1
			&& page["more_systems"] == true
			&& page["next_after_system_id"] == f.ids[&100].get()
	);
	let mut bytes = limits();
	bytes.max_logical_tuple_bytes = 1;
	let exhausted =
		select_watermark_plan(&mut f.cache, EvictionTier::BodyMaterials, &bytes).await?;
	ensure!(
		exhausted["status"] == "no_eligible_within_budget"
			&& exhausted["probe_exhausted"] == true
			&& exhausted["probed_rows"] == 1
	);
	let mut rows = limits();
	rows.max_selected_rows = 1;
	rows.max_probe_rows = 2;
	let exhausted = select_watermark_plan(&mut f.cache, EvictionTier::BodyMaterials, &rows).await?;
	ensure!(
		exhausted["status"] == "no_eligible_within_budget"
			&& exhausted["probed_rows"].as_u64().unwrap() <= 3
	);
	let error = sqlx::query_scalar::<_, Value>(
		"SELECT edda_cache.select_watermark_plan('body_materials',0,1001,1,1,1,1024,0)",
	)
	.fetch_one(&mut f.cache)
	.await
	.unwrap_err();
	ensure!(error.to_string().contains("invalid bounded watermark"));
	sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=false")
		.execute(&mut f.admin)
		.await?;
	ensure!(f.plan().await?["reason"] == "resource_observation_unknown");
	edd_ingestion::observe_resources(&mut f.admin).await?;
	sqlx::query(
		"UPDATE edda_cache.interest \
		SET projection=jsonb_set(projection,'{observed_at}',\
		'\"2000-01-01T00:00:00Z\"'::jsonb)",
	)
	.execute(&mut f.admin)
	.await?;
	ensure!(f.plan().await?["status"] == "protection_unavailable");
	interest(&mut f.admin, 2, 0.0).await?;
	sqlx::query(
		"UPDATE edda_cache.interest \
		SET projection=jsonb_set(projection,'{confirmed_position}','null'::jsonb)",
	)
	.execute(&mut f.admin)
	.await?;
	ensure!(f.plan().await?["reason"] == "confirmed_interest_unknown");
	interest(&mut f.admin, 3, 0.0).await?;
	sqlx::query(
		"UPDATE edda_cache.interest \
		SET projection=jsonb_set(projection,'{transport_gap}','true'::jsonb)",
	)
	.execute(&mut f.admin)
	.await?;
	ensure!(f.plan().await?["reason"] == "confirmed_interest_stale_or_gapped");
	interest(&mut f.admin, 4, 0.0).await?;
	ensure!(f.counts().await? == before);
	Ok(())
}

#[tokio::test]
#[ignore = "owned isolated frozen watermark stale resource/policy/movement/pin/guard rejection and explicit guarded eviction"]
async fn frozen_evidence_and_existing_guards_are_rechecked_before_explicit_execution() -> Result<()>
{
	let mut f = Fixture::new(true).await?;
	f.pressure().await?;
	let before = f.counts().await?;
	let plan = f.plan().await?;
	interest(&mut f.admin, 2, 2000.0).await?;
	ensure!(f.execute(&plan).await.is_err());
	interest(&mut f.admin, 3, 0.0).await?;
	let plan = f.plan().await?;
	edd_cache::set_pin(&mut f.admin, f.ids[&102], true).await?;
	ensure!(f.execute(&plan).await.is_err());
	edd_cache::set_pin(&mut f.admin, f.ids[&102], false).await?;
	let plan = f.plan().await?;
	sqlx::query(
		"UPDATE edda_retention.guard_snapshot \
		SET valid_until=clock_timestamp()-interval '1 second'",
	)
	.execute(&mut f.admin)
	.await?;
	ensure!(f.execute(&plan).await.is_err());
	let plan = f.plan().await?;
	sqlx::query(
		"UPDATE edda_ingestion.resource_observation \
		SET observed_at=clock_timestamp()-interval '301 seconds'",
	)
	.execute(&mut f.admin)
	.await?;
	ensure!(f.execute(&plan).await.is_err());
	ensure!(f.plan().await?["status"] == "resource_unavailable");
	edd_ingestion::observe_resources(&mut f.admin).await?;
	let plan = f.plan().await?;
	edd_ingestion::observe_resources(&mut f.admin).await?;
	ensure!(
		f.execute(&plan).await.is_err(),
		"new resource observation did not fence plan"
	);
	let plan = f.plan().await?;
	let mut policy = f.policy.clone();
	policy.version = "cache-watermark-v2".into();
	edd_cache::configure(&mut f.admin, &policy, Some(1)).await?;
	ensure!(f.execute(&plan).await.is_err());
	ensure!(f.counts().await? == before);
	let plan = f.plan().await?;
	let result = f.execute(&plan).await?;
	ensure!(result.permanent_identities_preserved == Some(true) && result.affected_rows > 0);
	let after = f.counts().await?;
	ensure!(after.0 == before.0 && after.1 == before.1 && after.2 == before.2 - 2);
	let frozen: Value =
		sqlx::query_scalar("SELECT frozen FROM edda_cache.watermark_plan WHERE plan_id=$1")
			.bind(plan["plan"]["plan_id"].as_str().unwrap())
			.fetch_one(&mut f.admin)
			.await?;
	ensure!(frozen["interest_revision"] == 3 && !frozen["resources"]["observed_at"].is_null());
	// History saturation is an operator-owned isolated fault fixture. No new
	// plan/metadata or detail mutation may escape the capacity refusal.
	sqlx::query(
		"INSERT INTO edda_retention.eviction_plan(id,catalog_generation,\
		protection_revision,policy_version,tier,max_rows,estimated_rows,expires_at) \
		SELECT gen_random_uuid()::text,0,0,'capacity-fixture','body_materials',1,0,\
		clock_timestamp()+interval '60 seconds' \
		FROM generate_series(1,1024-(SELECT count(*)::integer FROM \
		edda_retention.eviction_plan))",
	)
	.execute(&mut f.admin)
	.await?;
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.watermark_plan")
		.fetch_one(&mut f.admin)
		.await?;
	let error = f.plan().await.unwrap_err();
	ensure!(error.to_string().contains("history capacity"));
	ensure!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_cache.watermark_plan")
			.fetch_one(&mut f.admin)
			.await?
			== count
			&& f.counts().await? == after
	);
	Ok(())
}

#[tokio::test]
#[ignore = "owned isolated bound pre33 migration preserves old ACLs and installs only narrow new owner/runtime ports"]
async fn standalone_bound_upgrade_preserves_old_permissions_and_new_role_isolation() -> Result<()> {
	let mut f = Fixture::new(false).await?;
	let old = include_str!("../../migrations/0019_cache_pending_generation.sql");
	let begin = old
		.find("CREATE OR REPLACE FUNCTION edda_cache.execute_saved_plan")
		.unwrap();
	let end = old[begin..]
		.find("CREATE OR REPLACE FUNCTION edda_cache.refresh_protection")
		.unwrap()
		+ begin;
	let mut tx = f.admin.begin().await?;
	sqlx::raw_sql(&old[begin..end]).execute(&mut *tx).await?;
	sqlx::raw_sql("DROP FUNCTION edda_cache.select_watermark_plan(text,bigint,integer,integer,integer,integer,bigint,integer);DROP FUNCTION edda_retention.select_watermark_plan(text,bigint,integer,integer,integer,integer,bigint,bigint,integer,float8[],bigint,bigint,text);DROP FUNCTION edda_retention.completed_eviction(uuid,bigint);DROP FUNCTION edda_ingestion.watermark_resource_snapshot();DROP TABLE edda_cache.watermark_plan;DELETE FROM edda_catalog.schema_migration WHERE version=33;").execute(&mut *tx).await?;
	// An unsafe old grant must remain visible to the startup audit, rather than
	// being silently removed by the migration's new-object-only setup.
	sqlx::query(
		"GRANT EXECUTE ON FUNCTION edda_cache.reconcile_interest(jsonb,bigint,bigint,\
		text,text,text,text) TO PUBLIC",
	)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	edd_cache::migrate(&mut f.admin).await?;
	let old_public: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_proc p CROSS JOIN LATERAL aclexplode(p.proacl) a \
		WHERE p.oid='edda_cache.reconcile_interest(jsonb,bigint,bigint,text,text,text,\
		text)'::regprocedure AND a.grantee=0 AND a.privilege_type='EXECUTE')",
	)
	.fetch_one(&mut f.admin)
	.await?;
	ensure!(
		old_public
			&& edd_runtime::verify_cache_service(&mut f.cache)
				.await
				.is_err()
	);
	sqlx::query(
		"REVOKE EXECUTE ON FUNCTION edda_cache.reconcile_interest(jsonb,bigint,bigint,\
		text,text,text,text) FROM PUBLIC",
	)
	.execute(&mut f.admin)
	.await?;
	edd_runtime::verify_cache_service(&mut f.cache).await?;
	f.pressure().await?;
	ensure!(f.plan().await?["status"] == "planned");
	ensure!(
		sqlx::query("SELECT edda_ingestion.watermark_resource_snapshot()")
			.execute(&mut f.cache)
			.await
			.is_err()
	);
	Ok(())
}

#[tokio::test]
#[ignore = "owned actual pg_dump/restore frozen watermark metadata, closed CONNECT and post-restore resource fence refusal"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn offline_backup_retains_frozen_metadata_but_never_activates_restored_plan() -> Result<()> {
	use edd_runtime::backup::{self, BackupLimits, BackupOptions, LocalTools, RestoreOptions};
	use std::{
		fs,
		io::Write,
		os::unix::fs::{DirBuilderExt, OpenOptionsExt},
	};
	let mut f = Fixture::new(true).await?;
	// Backup requires source quiescence. Expiring this isolated lease does not
	// discard its attempt/source/fence; restore performs normal fenced recovery.
	sqlx::query(
		"UPDATE edda_ingestion.work \
		SET lease_until=clock_timestamp()-interval '1 second' \
		WHERE state='leased'",
	)
	.execute(&mut f.admin)
	.await?;
	f.pressure().await?;
	let plan = f.plan().await?;
	ensure!(plan["status"] == "planned");
	let counts = f.counts().await?;
	let id = plan["plan"]["plan_id"].as_str().unwrap();
	let frozen: Value =
		sqlx::query_scalar("SELECT frozen FROM edda_cache.watermark_plan WHERE plan_id=$1")
			.bind(id)
			.fetch_one(&mut f.admin)
			.await?;
	f.cache.close().await?;
	let archive = f.cluster.root().join("watermark-archive");
	fs::DirBuilder::new().mode(0o700).create(&archive)?;
	for name in ["records", "batches"] {
		fs::DirBuilder::new()
			.mode(0o700)
			.create(archive.join(name))?;
	}
	for (name, bytes) in [
		("store.lock", b"".as_slice()),
		("processing.jsonl", b"".as_slice()),
		(
			"enrollment.json",
			br#"{"collector_id":"watermark-backup","stream_id":"watermark-stream"}"#.as_slice(),
		),
	] {
		let mut file = fs::OpenOptions::new()
			.write(true)
			.create_new(true)
			.mode(0o600)
			.open(archive.join(name))?;
		file.write_all(bytes)?;
		file.sync_all()?;
	}
	let bundle = f.cluster.root().join("watermark-bundle");
	let local = |cluster: &IsolatedPostgres| LocalTools {
		bin_dir: cluster.bin_dir().into(),
		socket_dir: cluster.socket_dir(),
		same_host_untunneled_unix_socket: true,
	};
	ensure!(
		backup::backup(
			&mut f.admin,
			&BackupOptions {
				further: Vec::new(),
				local: local(&f.cluster),
				archive_dir: archive,
				output_dir: bundle.clone(),
				limits: BackupLimits::default(),
				service_connect: Vec::new(),
			}
		)
		.await?["status"]
			== "backed_up"
	);
	let target = IsolatedPostgres::start().await?;
	let database = target.create_database().await?;
	let mut restored = database.connect().await?;
	let result = backup::restore(
		&mut restored,
		&RestoreOptions {
			further: Vec::new(),
			local: local(&target),
			bundle_dir: bundle,
			archive_dir: target.root().join("restored-watermark-archive"),
			limits: BackupLimits::default(),
		},
	)
	.await?;
	ensure!(result["status"] == "restored_offline");
	let restored_frozen: Value =
		sqlx::query_scalar("SELECT frozen FROM edda_cache.watermark_plan WHERE plan_id=$1")
			.bind(id)
			.fetch_one(&mut restored)
			.await?;
	ensure!(frozen == restored_frozen);
	let error = edd_cache::execute_eviction(
		&mut restored,
		id.parse()?,
		plan["plan"]["catalog_generation"].as_i64().unwrap(),
	)
	.await
	.unwrap_err();
	ensure!(
		error
			.to_string()
			.contains("frozen watermark resource evidence"),
		"wrong restored refusal: {error:#}"
	);
	let after: (i64, i64, i64) = sqlx::query_as(
		"SELECT (SELECT count(*) FROM edda_catalog.system_catalog),(SELECT count(*) FROM \
		edda_catalog.body_catalog),(SELECT count(*) FROM \
		edda_catalog.body_material_observation)",
	)
	.fetch_one(&mut restored)
	.await?;
	ensure!(counts == after);
	let binding: Value =
		sqlx::query_scalar("SELECT roles FROM edda_runtime.role_binding WHERE singleton")
			.fetch_one(&mut restored)
			.await?;
	for role in binding
		.as_object()
		.unwrap()
		.values()
		.filter_map(Value::as_str)
	{
		let closed: bool = sqlx::query_scalar(
			"SELECT NOT rolcanlogin \
			AND NOT has_database_privilege(rolname,current_database(),'CONNECT') \
			FROM pg_roles WHERE rolname=$1",
		)
		.bind(role)
		.fetch_one(&mut restored)
		.await?;
		ensure!(closed, "restored role activated");
	}
	target.assert_storage_bound()?;
	f.cluster.assert_storage_bound()?;
	Ok(())
}
