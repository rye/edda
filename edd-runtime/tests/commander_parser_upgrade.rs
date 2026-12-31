//! Changing the parser version of an index, also with a crash at each step.

#![cfg(unix)]
#[path = "../../edd-cache/tests/support/mod.rs"]
mod cache_fixture;
#[path = "commander_parser_upgrade_support/review.rs"]
mod independent_review;
#[path = "../../edd-private-journal/tests/support/mod.rs"]
mod private;
use anyhow::{Context, Result, ensure};
use edd_commander::*;
use edd_commander_state::MaterialCategory::{Encoded, Manufactured, Raw};
use edd_commander_state::{
	CORRECTED_PARSER_VERSION, CheckpointBounds, EXPANDED_PARSER_VERSION,
	MATERIAL_NEUTRAL_PARSER_VERSION, MATERIAL_SPEND_PARSER_VERSION,
};
use edd_domain::{CollectorId, CommanderId};
use edd_runtime::{
	RoleSet,
	commander_lifecycle::{
		commander_configure_generation_policy, commander_generation_lifecycle_status,
		commander_setup_generation_abort, commander_setup_generation_lifecycle,
	},
	commander_parser::{
		commander_plan_parser_upgrade, commander_setup_parser_upgrade, commander_upgrade_parser,
		commander_upgrade_parser_with_hook,
	},
};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::json;
use sqlx::{
	Connection, PgConnection,
	postgres::{PgConnectOptions, PgSslMode},
};
use std::{
	fs,
	os::unix::fs::PermissionsExt,
	path::{Path, PathBuf},
	time::Duration,
};
use uuid::Uuid;
fn limits() -> RebindLimits {
	RebindLimits {
		max_files: 100,
		max_records: 100,
		max_archive_bytes: 2_097_152,
		max_seconds: 60,
	}
}
struct Fixture {
	cluster: IsolatedPostgres,
	database: IsolatedDatabase,
	db: PgConnection,
	root: PathBuf,
	profile: CommanderProfile,
	authority: ApiAuthority,
}
impl Fixture {
	async fn new() -> Result<Self> {
		Self::with_upgrade(true).await
	}
	#[expect(
		clippy::too_many_lines,
		reason = "Each step of this scenario needs the state that the steps before it left"
	)]
	async fn with_upgrade(install_upgrade: bool) -> Result<Self> {
		let cluster = IsolatedPostgres::start().await?;
		let database = cluster.create_database().await?;
		let mut db = database.connect().await?;
		edd_runtime::migrate(&mut db)
			.await
			.context("base public migration fixture")?;
		edd_runtime::configure_roles(&mut db, &RoleSet::with_prefix(database.name()))
			.await
			.context("public role fixture")?;
		edd_cache::configure(&mut db, &cache_fixture::policy(), None)
			.await
			.context("cache fixture")?;
		let profile = CommanderProfile {
			profile_id: Uuid::new_v4(),
			commander_id: CommanderId::new("synthetic")?,
			collector_id: CollectorId::new("upgrade")?,
			stream_id: "upgrade-stream".into(),
			max_history_records: 100,
			max_raw_bytes: 1_048_576,
			max_archive_bytes: 2_097_152,
			max_artifacts: 100,
			checkpoint: CheckpointBounds {
				max_bytes: 1_048_576,
				max_material_items_per_category: 32,
				max_material_name_bytes: 128,
				max_exploration_systems: 32,
				max_exploration_bodies_per_system: 32,
				max_warning_codes: 32,
			},
		};
		edd_runtime::configure_commander_profile(
			&mut db,
			&profile,
			&CommanderRoles::with_prefix(database.name()),
		)
		.await?;
		let archive = private::Archive::new(cluster.root(), "raw", "upgrade", "upgrade-stream")?;
		for path in [
			&archive.path,
			&archive.path.join("records"),
			&archive.path.join("batches"),
		] {
			fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
		}
		private::private_write(&archive.path.join("store.lock"), b"")?;
		for (sequence, event) in [
			json!({
				"event":"Location",
				"timestamp":"2000-01-01T00:00:00Z",
				"SystemAddress":u64::MAX,
				"StarPos":[-1,2,3]
			}),
			json!({
				"event":"Materials",
				"Raw":[{"Name":"polonium","Count":13}],
				"Manufactured":[],
				"Encoded":[]
			}),
			json!({"event":"Materials","Raw":false}),
			json!({
				"event":"Scan",
				"timestamp":"2000-01-01T00:00:00Z\u{0}",
				"BodyID":9_007_199_254_740_993_u64,
				"Landable":false
			}),
			json!({
				"event":"ApproachBody",
				"timestamp":"x".repeat(129),
				"BodyID":9_007_199_254_740_993_u64
			}),
			json!({
				"event":"MaterialCollected",
				"Category":"Raw",
				"Name":"polonium",
				"Count":2
			}),
		]
		.into_iter()
		.enumerate()
		{
			archive.legacy(&private::record(sequence as u64 + 1, event))?;
		}
		bootstrap_archive(&mut db, &archive.path, 60).await?;
		let active = new_generation(&mut db, 1, 1).await?;
		replay_generation(&mut db, &archive.path, active, 60).await?;
		activate_runtime_generation(&mut db, active, None).await?;
		let authority = prepare_api(&mut db, &archive.path, 60).await?;
		commander_setup_generation_lifecycle(&mut db, &archive.path, &limits()).await?;
		let status =
			commander_generation_lifecycle_status(&mut db, &archive.path, &limits()).await?;
		commander_configure_generation_policy(
			&mut db,
			&archive.path,
			&limits(),
			&GenerationPolicyRequest {
				version: 1,
				fence: status.fence,
				resident_limit: 4,
				metadata_limit: 12,
			},
		)
		.await?;
		commander_setup_generation_abort(&mut db, &archive.path, &limits()).await?;
		if install_upgrade {
			commander_setup_parser_upgrade(&mut db, &archive.path, &limits())
				.await
				.context("private32 setup fixture")?;
		}
		Ok(Self {
			cluster,
			database,
			db,
			root: archive.path,
			profile,
			authority,
		})
	}
	async fn plan(&mut self) -> Result<ParserUpgradePlan> {
		self.plan_version(2).await
	}
	async fn plan_version(&mut self, parser: u32) -> Result<ParserUpgradePlan> {
		let target = new_generation(&mut self.db, parser, 1).await?;
		replay_generation(&mut self.db, &self.root, target, 60).await?;
		commander_plan_parser_upgrade(&mut self.db, &self.root, &limits(), target).await
	}
	fn raw_hashes(&self) -> Result<std::collections::BTreeMap<String, String>> {
		private::Archive {
			path: self.root.clone(),
			collector: "upgrade".into(),
			stream: "upgrade-stream".into(),
		}
		.hashes()
	}
}
#[tokio::test]
#[ignore = "explicit32 installation anchors an older verified physical transition after later journal progress under non-UTC metadata"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn upgrade_setup_preserves_a_preexisting_physical_receipt_as_exact_history() -> Result<()> {
	let mut f = Fixture::with_upgrade(false).await?;
	let archive = private::Archive::new(
		f.cluster.root(),
		"pre32-physical",
		"upgrade",
		"upgrade-stream",
	)?;
	for path in [
		&archive.path,
		&archive.path.join("records"),
		&archive.path.join("batches"),
	] {
		fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
	}
	for folder in ["records", "batches"] {
		for entry in fs::read_dir(f.root.join(folder))? {
			let entry = entry?;
			fs::copy(
				entry.path(),
				archive.path.join(folder).join(entry.file_name()),
			)?;
		}
	}
	private::private_write(&archive.path.join("store.lock"), b"")?;
	private::private_write(
		&archive.path.join(".commander-authority"),
		&fs::read(f.root.join(".commander-authority"))?,
	)?;
	let q = format!("edda-restore-v1:{}\n", Uuid::new_v4()).into_bytes();
	private::private_write(&archive.path.join(".restore-incomplete"), &q)?;
	let physical = edd_runtime::commander_operator::rebind_commander_physical(
		&mut f.db,
		&archive.path,
		&f.authority,
		&q,
		&limits(),
	)
	.await?;
	let online = OnlineArchive::open(&mut f.db, &archive.path, &physical.authority).await?;
	online
		.append(
			&mut f.db,
			&[private::record(
				7,
				json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":1}),
			)],
		)
		.await?;
	online.tick(&mut f.db).await?;
	online.close(&mut f.db).await?;
	sqlx::query("SET TimeZone='America/Chicago'")
		.execute(&mut f.db)
		.await?;
	let ready = commander_setup_parser_upgrade(&mut f.db, &archive.path, &limits()).await?;
	ensure!(ready["authority_transition_count"] == 1);
	ensure!(
		sqlx::query_scalar::<_, String>("SHOW TimeZone")
			.fetch_one(&mut f.db)
			.await?
			== "America/Chicago"
	);
	let target = new_generation(&mut f.db, 2, 1).await?;
	replay_generation(&mut f.db, &archive.path, target, 60).await?;
	let plan = commander_plan_parser_upgrade(&mut f.db, &archive.path, &limits(), target).await?;
	let upgraded = commander_upgrade_parser(&mut f.db, &archive.path, &limits(), &plan).await?;
	let prune = edd_runtime::commander_lifecycle::commander_plan_generation_reclaim(
		&mut f.db,
		&archive.path,
		&limits(),
		&[f.authority.generation_id],
	)
	.await?;
	edd_runtime::commander_lifecycle::commander_reclaim_generation_checkpoints(
		&mut f.db,
		&archive.path,
		&limits(),
		&prune,
	)
	.await?;
	let held = fs::OpenOptions::new()
		.read(true)
		.write(true)
		.open(archive.path.join("store.lock"))?;
	held.try_lock()?;
	let snapshot = verify_backup_archive(
		&mut f.db,
		&archive.path,
		&held,
		&RebindLimits {
			max_files: 100,
			max_records: 100,
			max_archive_bytes: 2_097_152,
			max_seconds: 60,
		},
		None,
	)
	.await?;
	ensure!(
		snapshot.authority == upgraded.authority
			&& snapshot.authority_transition_count == Some(2)
			&& snapshot.pruned_checkpoint_count == Some(1)
	);
	drop(held);
	let saved: bool = sqlx::query_scalar(
		"SELECT receipt=(SELECT pg_catalog.to_jsonb(r) FROM \
		edda_commander.physical_rebind r WHERE singleton) \
		FROM edda_commander.authority_transition \
		WHERE kind='physical'",
	)
	.fetch_one(&mut f.db)
	.await?;
	// Negative control: caller textual rendering differs while the UTC-pinned
	// owning audit above still proves exact canonical receipt equality.
	ensure!(
		!saved,
		"non-UTC fixture did not exercise timestamp rendering differences"
	);
	f.cluster.assert_storage_bound()?;
	Ok(())
}
#[tokio::test]
#[ignore = "explicit owned corrected parser rebuild and prepared-authority activation proof"]
async fn corrected_parser_rebuilds_inactive_state_and_rotates_only_reviewed_authority() -> Result<()>
{
	let mut f = Fixture::new().await?;
	let raw = f.raw_hashes()?;
	let old = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.context("legacy absent")?;
	ensure!(
		old.checkpoint.parser_version() == 1
			&& old.checkpoint.materials().is_complete(Raw) == Some(true)
			&& old.checkpoint.materials().count(Raw, "polonium") == Some(15)
	);
	sqlx::query("SET TimeZone='Pacific/Honolulu'")
		.execute(&mut f.db)
		.await?;
	let plan = f.plan().await?;
	let target = read_generation(&mut f.db, plan.next.generation_id)
		.await?
		.context("target absent")?;
	ensure!(
		target.checkpoint.parser_version() == 2
			&& target.checkpoint.materials().is_complete(Raw) == Some(false)
			&& target.checkpoint.materials().count(Raw, "polonium") == Some(15)
	);
	let legacy = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.context("legacy disappeared")?;
	ensure!(legacy.checkpoint.materials().is_complete(Raw) == Some(true));
	let outcome = commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan).await?;
	ensure!(
		outcome.authority == plan.next
			&& outcome.authority.authority_id != f.authority.authority_id
			&& !outcome.services_activated
	);
	let current = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.context("corrected absent")?;
	ensure!(
		current.checkpoint.parser_version() == 2
			&& current.checkpoint.materials().is_complete(Raw) == Some(false)
			&& current.checkpoint.materials().count(Raw, "polonium") == Some(15)
	);
	let body = json!(current.checkpoint.situation().body_context().snapshot());
	ensure!(
		body["last_scanned_body"]["dossier"]["scan"]["evidence"]["observed_at"].is_null()
			&& body["last_scanned_body"]["dossier"]["scan"]["landable"] == false
	);
	ensure!(
		f.raw_hashes()? == raw
			&& commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan)
				.await?
				.coalesced
	);
	ensure!(
		OnlineArchive::open(&mut f.db, &f.root, &f.authority)
			.await
			.is_err()
	);
	let held = fs::OpenOptions::new()
		.read(true)
		.write(true)
		.open(f.root.join("store.lock"))?;
	held.try_lock()?;
	let snapshot = verify_backup_archive(
		&mut f.db,
		&f.root,
		&held,
		&RebindLimits {
			max_files: 100,
			max_records: 100,
			max_archive_bytes: 2_097_152,
			max_seconds: 60,
		},
		None,
	)
	.await?;
	ensure!(snapshot.version == 4 && snapshot.authority_transition_count == Some(1));
	drop(held);
	f.cluster.assert_storage_bound()?;
	Ok(())
}
/// Names the sessions of the worker processes that a test kills.
const CRASH_WORKER: &str = "edd-crash-worker";

#[tokio::test]
#[ignore = "owned subprocess worker for32 durable crash windows"]
async fn parser_upgrade_crash_worker() -> Result<()> {
	let Ok(root) = std::env::var("EDDINGTON_UPGRADE_ROOT") else {
		return Ok(());
	};
	let socket = std::env::var("EDDINGTON_UPGRADE_SOCKET")?;
	let options = PgConnectOptions::new_without_pgpass()
		.host(&socket)
		.socket(&socket)
		.port(std::env::var("EDDINGTON_UPGRADE_PORT")?.parse()?)
		.username(&std::env::var("EDDINGTON_UPGRADE_USER")?)
		.password("")
		.database(&std::env::var("EDDINGTON_UPGRADE_DATABASE")?)
		.ssl_mode(PgSslMode::Disable)
		.application_name(CRASH_WORKER)
		.options([
			("search_path", "pg_catalog,public"),
			("statement_timeout", "5000"),
			("lock_timeout", "500"),
		]);
	let mut db = PgConnection::connect_with(&options).await?;
	let plan: ParserUpgradePlan =
		serde_json::from_slice(&fs::read(std::env::var("EDDINGTON_UPGRADE_PLAN")?)?)?;
	let stop = std::env::var("EDDINGTON_UPGRADE_STAGE")?;
	commander_upgrade_parser_with_hook(&mut db, Path::new(&root), &limits(), &plan, |stage| {
		if format!("{stage:?}") == stop {
			std::process::exit(79)
		}
		Ok(())
	})
	.await?;
	anyhow::bail!("worker missed requested32 durable boundary")
}
#[tokio::test]
#[ignore = "explicit six owned process exits preserve one frozen parser upgrade and exact journal deltas"]
async fn parser_upgrade_recovers_each_real_process_exit_with_the_same_reviewed_tokens() -> Result<()>
{
	let mut f = Fixture::new().await?;
	let plan = f.plan_version(3).await?;
	let raw = f.raw_hashes()?;
	let plan_file = f.cluster.root().join("reviewed-upgrade.json");
	private::private_write(&plan_file, &serde_json::to_vec(&plan)?)?;
	for stage in [
		ParserUpgradeStage::IntentSynced,
		ParserUpgradeStage::Prepared,
		ParserUpgradeStage::Applied,
		ParserUpgradeStage::AuthoritySynced,
		ParserUpgradeStage::Verified,
		ParserUpgradeStage::IntentCleared,
	] {
		let output = tokio::time::timeout(
			Duration::from_secs(10),
			tokio::process::Command::new(std::env::current_exe()?)
				.args([
					"--ignored",
					"--exact",
					"parser_upgrade_crash_worker",
					"--nocapture",
				])
				.env_clear()
				.env("EDDINGTON_UPGRADE_ROOT", &f.root)
				.env("EDDINGTON_UPGRADE_SOCKET", f.cluster.socket_dir())
				.env(
					"EDDINGTON_UPGRADE_PORT",
					f.database.options().get_port().to_string(),
				)
				.env(
					"EDDINGTON_UPGRADE_USER",
					f.database.options().get_username(),
				)
				.env("EDDINGTON_UPGRADE_DATABASE", f.database.name())
				.env("EDDINGTON_UPGRADE_PLAN", &plan_file)
				.env("EDDINGTON_UPGRADE_STAGE", format!("{stage:?}"))
				.kill_on_drop(true)
				.output(),
		)
		.await??;
		ensure!(
			output.status.code() == Some(79) && output.stderr.len() < 16384,
			"worker failed before {stage:?}: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		f.database.wait_until_gone(CRASH_WORKER).await?;
		if stage == ParserUpgradeStage::IntentCleared {
			ensure!(!f.root.join(".commander-upgrade-intent").exists());
		} else {
			ensure!(f.root.join(".commander-upgrade-intent").exists());
			ensure!(
				OnlineArchive::open(&mut f.db, &f.root, &plan.next)
					.await
					.is_err()
			);
		}
		ensure!(f.raw_hashes()? == raw);
	}
	let outcome = commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan).await?;
	ensure!(outcome.coalesced && outcome.authority == plan.next);
	ensure!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_commander.authority_transition")
			.fetch_one(&mut f.db)
			.await?
			== 1
	);
	let context = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.context("active absent")?;
	ensure!(
		context.checkpoint.materials().count(Raw, "polonium") == Some(15)
			&& context.checkpoint.materials().is_complete(Raw) == Some(false)
	);
	f.cluster.assert_storage_bound()?;
	Ok(())
}
#[tokio::test]
#[ignore = "explicit stale/pending/malformed parser intents and operator/session/rawBEGIN safety"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn parser_upgrade_refuses_stale_or_untrusted_work_before_publication() -> Result<()> {
	let mut f = Fixture::new().await?;
	let stale = f.plan().await?;
	let online = OnlineArchive::open(&mut f.db, &f.root, &f.authority).await?;
	online
		.append(
			&mut f.db,
			&[private::record(
				7,
				json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":1}),
			)],
		)
		.await?;
	online.tick(&mut f.db).await?;
	online.close(&mut f.db).await?;
	ensure!(
		commander_upgrade_parser(&mut f.db, &f.root, &limits(), &stale)
			.await
			.is_err()
			&& !f.root.join(".commander-upgrade-intent").exists()
	);
	let wrong = new_generation(&mut f.db, 1, 1).await?;
	replay_generation(&mut f.db, &f.root, wrong, 60).await?;
	ensure!(
		commander_plan_parser_upgrade(&mut f.db, &f.root, &limits(), wrong)
			.await
			.is_err()
	);
	replay_generation(&mut f.db, &f.root, stale.next.generation_id, 60).await?;
	let plan =
		commander_plan_parser_upgrade(&mut f.db, &f.root, &limits(), stale.next.generation_id)
			.await?;
	let mut tampered = plan.clone();
	tampered.sha256 = "0".repeat(64);
	ensure!(
		commander_upgrade_parser(&mut f.db, &f.root, &limits(), &tampered)
			.await
			.is_err()
			&& !f.root.join(".commander-upgrade-intent").exists()
	);
	let online = OnlineArchive::open(&mut f.db, &f.root, &f.authority).await?;
	ensure!(
		online
			.append_with_hook(
				&mut f.db,
				&[private::record(
					8,
					json!({
						"event":"MaterialCollected",
						"Category":"Raw",
						"Name":"polonium",
						"Count":1
					})
				)],
				|stage| {
					ensure!(
						stage != ReceiptStage::Prepared,
						"owned pending receipt stop"
					);
					Ok(())
				}
			)
			.await
			.is_err()
	);
	online.close(&mut f.db).await?;
	ensure!(
		commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan)
			.await
			.is_err()
			&& !f.root.join(".commander-upgrade-intent").exists()
	);
	let online = OnlineArchive::open(&mut f.db, &f.root, &f.authority).await?;
	online.recover(&mut f.db).await?;
	online.close(&mut f.db).await?;
	for invalid in [b"{}".to_vec(), vec![b' '; 16385]] {
		private::private_write(&f.root.join(".commander-upgrade-intent"), &invalid)?;
		ensure!(
			commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan)
				.await
				.is_err()
		);
		ensure!(fs::read(f.root.join(".commander-upgrade-intent"))? == invalid);
		fs::remove_file(f.root.join(".commander-upgrade-intent"))?;
		fs::File::open(&f.root)?.sync_all()?;
	}
	let raw = f.raw_hashes()?;
	let marker = fs::read(f.root.join(".commander-authority"))?;
	sqlx::query("CREATE TEMP TABLE upgrade_sentinel(value integer) ON COMMIT PRESERVE ROWS")
		.execute(&mut f.db)
		.await?;
	sqlx::query("BEGIN").execute(&mut f.db).await?;
	sqlx::query("INSERT INTO upgrade_sentinel VALUES(1)")
		.execute(&mut f.db)
		.await?;
	ensure!(
		commander_setup_parser_upgrade(&mut f.db, &f.root, &limits())
			.await
			.is_err()
			&& commander_plan_parser_upgrade(
				&mut f.db,
				&f.root,
				&limits(),
				plan.next.generation_id
			)
			.await
			.is_err()
			&& commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan)
				.await
				.is_err()
	);
	sqlx::query("ROLLBACK").execute(&mut f.db).await?;
	ensure!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM upgrade_sentinel")
			.fetch_one(&mut f.db)
			.await?
			== 0
	);
	let roles = CommanderRoles::with_prefix(f.database.name());
	let login = format!("{}_parser_reader", f.database.name());
	edd_runtime::authorize_commander_login(
		&mut f.db,
		&login,
		edd_runtime::CommanderCapability::Reader,
		f.profile.profile_id,
	)
	.await?;
	let mut service = PgConnection::connect_with(&f.database.options().username(&login)).await?;
	ensure!(
		commander_plan_parser_upgrade(
			&mut service,
			&f.root.join("absent-private-path"),
			&limits(),
			plan.next.generation_id
		)
		.await
		.is_err()
	);
	ensure!(
		sqlx::query("SELECT edda_commander.parser_upgrade_prepare($1)")
			.bind(serde_json::to_value(&plan)?)
			.execute(&mut service)
			.await
			.is_err()
	);
	sqlx::query(sqlx::AssertSqlSafe(format!("SET ROLE {}", roles.owner)))
		.execute(&mut f.db)
		.await?;
	ensure!(
		commander_upgrade_parser(
			&mut f.db,
			&f.root.join("absent-private-path"),
			&limits(),
			&plan
		)
		.await
		.is_err()
	);
	let refused = sqlx::query("SELECT edda_commander.parser_upgrade_prepare($1)")
		.bind(serde_json::to_value(&plan)?)
		.execute(&mut f.db)
		.await
		.err()
		.context("downscoped operator current identity was accepted")?;
	ensure!(
		refused
			.to_string()
			.contains("current and session operator authority")
	);
	sqlx::query("RESET ROLE").execute(&mut f.db).await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"CREATE SCHEMA upgrade_review;CREATE FUNCTION upgrade_review.invoke(p jsonb) \
		RETURNS jsonb LANGUAGE sql SECURITY DEFINER \
		SET search_path=pg_catalog,pg_temp AS $$ \
		SELECT edda_commander.parser_upgrade_prepare(p) $$;REVOKE ALL ON FUNCTION \
		upgrade_review.invoke(jsonb) \
		FROM PUBLIC;GRANT USAGE ON SCHEMA upgrade_review TO {login};GRANT EXECUTE ON \
		FUNCTION upgrade_review.invoke(jsonb) TO {login}"
	)))
	.execute(&mut f.db)
	.await?;
	let refused = sqlx::query("SELECT upgrade_review.invoke($1)")
		.bind(serde_json::to_value(&plan)?)
		.execute(&mut service)
		.await
		.err()
		.context("untrusted session used operator definer")?;
	ensure!(
		refused
			.to_string()
			.contains("current and session operator authority")
	);
	service.close().await?;
	sqlx::query("DROP SCHEMA upgrade_review CASCADE")
		.execute(&mut f.db)
		.await?;
	ensure!(
		f.raw_hashes()? == raw
			&& fs::read(f.root.join(".commander-authority"))? == marker
			&& !f.root.join(".commander-upgrade-intent").exists()
	);
	ensure!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_commander.parser_upgrade")
			.fetch_one(&mut f.db)
			.await?
			== 0
	);
	f.cluster.assert_storage_bound()?;
	Ok(())
}
#[tokio::test]
#[ignore = "explicit repeated corrected rebuilds, historical payload pruning and real backup/physical rebind beyond four identities"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn authority_history_survives_repeated_upgrade_append_prune_and_physical_restore()
-> Result<()> {
	use edd_domain::{CoarseInterest, PositionLy};
	use edd_runtime::backup::{
		BackupLimits, BackupOptions, LocalTools, RestoreOptions, backup, restore,
	};
	let mut f = Fixture::new().await?;
	let initial = f.raw_hashes()?;
	let old_context = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.context("old context absent")?;
	let location = old_context.checkpoint.situation().location().unwrap();
	let old_interest = CoarseInterest {
		schema_version: 1,
		commander_id: f.profile.commander_id.clone(),
		source_generation: sqlx::query_scalar(
			"SELECT source_generation FROM edda_commander.active_interest",
		)
		.fetch_one(&mut f.db)
		.await?,
		source_revision: 6,
		confirmed_position: Some(PositionLy {
			x: location.star_pos_ly[0],
			y: location.star_pos_ly[1],
			z: location.star_pos_ly[2],
		}),
		observed_at: location.observed_at.clone(),
		received_at_unix: Some(location.received_at_unix),
		transport_gap: false,
	};
	edd_cache::update_interest(&mut f.db, &old_interest).await?;
	let mut ids = vec![f.authority.generation_id];
	let mut authority = f.authority.clone();
	for round in 0..4 {
		let parser = match round {
			0 => CORRECTED_PARSER_VERSION,
			1 | 2 => EXPANDED_PARSER_VERSION,
			_ => MATERIAL_NEUTRAL_PARSER_VERSION,
		};
		let plan = f.plan_version(parser).await?;
		let before = read_runtime_context(&mut f.db, &f.profile.checkpoint)
			.await?
			.unwrap()
			.checkpoint
			.materials()
			.count(Raw, "polonium")
			.context("no polonium counted")?;
		authority = commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan)
			.await?
			.authority;
		ids.push(authority.generation_id);
		ensure!(
			read_runtime_context(&mut f.db, &f.profile.checkpoint)
				.await?
				.unwrap()
				.checkpoint
				.materials()
				.count(Raw, "polonium")
				== Some(before),
			"upgrade reapplied retained deltas"
		);
		let online = OnlineArchive::open(&mut f.db, &f.root, &authority).await?;
		online
			.append(
				&mut f.db,
				&[private::record(
					7 + round,
					json!({
						"event":"MaterialCollected",
						"Category":"Raw",
						"Name":"polonium",
						"Count":1
					}),
				)],
			)
			.await?;
		online.tick(&mut f.db).await?;
		online.close(&mut f.db).await?;
		if round > 0 {
			let plan = edd_runtime::commander_lifecycle::commander_plan_generation_reclaim(
				&mut f.db,
				&f.root,
				&limits(),
				&[ids[usize::try_from(round).unwrap() - 1]],
			)
			.await?;
			edd_runtime::commander_lifecycle::commander_reclaim_generation_checkpoints(
				&mut f.db,
				&f.root,
				&limits(),
				&plan,
			)
			.await?;
		}
	}
	ensure!(ids.len() == 5 && generation_usage(&mut f.db).await?.resident_generations == 2);
	let bundle = f.cluster.root().join("bundle");
	let options = BackupOptions {
		further: Vec::new(),
		local: LocalTools {
			bin_dir: f.cluster.bin_dir().into(),
			socket_dir: f.cluster.socket_dir(),
			same_host_untunneled_unix_socket: true,
		},
		archive_dir: f.root.clone(),
		output_dir: bundle.clone(),
		limits: BackupLimits::default(),
		service_connect: Vec::new(),
	};
	backup(&mut f.db, &options).await?;
	let manifest: serde_json::Value =
		serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
	let snapshot: BackupSnapshot = serde_json::from_value(manifest["commander"].clone())?;
	// Setup installed every parser migration, so the backup lists 86 last.
	ensure!(
		snapshot.migrations.last().map(|m| m.version) == Some(86),
		"backup omits migration 86"
	);
	ensure!(
		snapshot.version == 4
			&& snapshot.generation_count == 5
			&& snapshot.pruned_checkpoint_count == Some(3)
			&& snapshot.authority_transition_count == Some(4)
	);
	let target = IsolatedPostgres::start().await?;
	let target_db = target.create_database().await?;
	let mut db = target_db.connect().await?;
	let root = target.root().join("restored");
	let local = LocalTools {
		bin_dir: target.bin_dir().into(),
		socket_dir: target.socket_dir(),
		same_host_untunneled_unix_socket: true,
	};
	restore(
		&mut db,
		&RestoreOptions {
			further: Vec::new(),
			local: local.clone(),
			bundle_dir: bundle,
			archive_dir: root.clone(),
			limits: BackupLimits::default(),
		},
	)
	.await?;
	sqlx::query("SET TimeZone='Asia/Tokyo'")
		.execute(&mut db)
		.await?;
	let q = fs::read(root.join(".restore-incomplete"))?;
	let rebound = edd_runtime::commander_operator::rebind_commander_physical(
		&mut db,
		&root,
		&authority,
		&q,
		&limits(),
	)
	.await?;
	ids.push(rebound.authority.generation_id);
	ensure!(generation_usage(&mut db).await?.total_metadata == 6);
	let building = new_generation(&mut db, MATERIAL_NEUTRAL_PARSER_VERSION, 1).await?;
	replay_generation(&mut db, &root, building, 60).await?;
	let plan = commander_plan_parser_upgrade(&mut db, &root, &limits(), building).await?;
	let next = commander_upgrade_parser(&mut db, &root, &limits(), &plan).await?;
	ids.push(next.authority.generation_id);
	// The retained physical receipt is now historical. Its prior generation may
	// lose only payload while that exact edge remains in the immutable chain.
	let prune = edd_runtime::commander_lifecycle::commander_plan_generation_reclaim(
		&mut db,
		&root,
		&limits(),
		&[authority.generation_id],
	)
	.await?;
	edd_runtime::commander_lifecycle::commander_reclaim_generation_checkpoints(
		&mut db,
		&root,
		&limits(),
		&prune,
	)
	.await?;
	ensure!(
		read_generation(&mut db, authority.generation_id)
			.await
			.is_err()
	);
	let online = OnlineArchive::open(&mut db, &root, &next.authority).await?;
	online
		.append(
			&mut db,
			&[private::record(
				11,
				json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":5}),
			)],
		)
		.await?;
	online.tick(&mut db).await?;
	online.close(&mut db).await?;
	let context = read_runtime_context(&mut db, &f.profile.checkpoint)
		.await?
		.context("restored corrected context absent")?;
	ensure!(
		context.checkpoint.materials().count(Raw, "polonium") == Some(24)
			&& context.checkpoint.materials().is_complete(Raw) == Some(false)
	);
	let final_bundle = target.root().join("bundle-after-upgrade");
	backup(
		&mut db,
		&BackupOptions {
			further: Vec::new(),
			local,
			archive_dir: root.clone(),
			output_dir: final_bundle.clone(),
			limits: BackupLimits::default(),
			service_connect: Vec::new(),
		},
	)
	.await?;
	let manifest: serde_json::Value =
		serde_json::from_slice(&fs::read(final_bundle.join("manifest.json"))?)?;
	let final_snapshot: BackupSnapshot = serde_json::from_value(manifest["commander"].clone())?;
	ensure!(
		final_snapshot.authority_transition_count == Some(6)
			&& final_snapshot.generation_count == 7
			&& final_snapshot.resident_generation_count == Some(3)
	);
	let hashes = private::Archive {
		path: root,
		collector: "upgrade".into(),
		stream: "upgrade-stream".into(),
	}
	.hashes()?;
	for (name, digest) in initial {
		ensure!(hashes.get(&name) == Some(&digest));
	}
	let mut interest = old_interest.clone();
	interest.source_generation = next.source_generation;
	interest.source_revision = 11;
	ensure!(
		edd_cache::update_interest(&mut db, &interest).await?["status"]
			== "reconciliation_required"
	);
	let pending: serde_json::Value = sqlx::query_scalar(
		"SELECT pg_catalog.jsonb_build_object('active',projection->>'source_generation',\
		'pending',pending_generation) FROM edda_cache.interest \
		WHERE commander_id='synthetic'",
	)
	.fetch_one(&mut db)
	.await?;
	ensure!(
		pending["active"] == old_interest.source_generation
			&& pending["pending"] == interest.source_generation
	);
	target.assert_storage_bound()?;
	f.cluster.assert_storage_bound()?;
	Ok(())
}

#[tokio::test]
#[ignore = "owned explicit35 migration from32, v3 consumption/rewards, downgrade refusal and online restart"]
#[expect(
	clippy::too_many_lines,
	reason = "Each step of this scenario needs the state that the steps before it left"
)]
async fn expanded_parser_upgrades_existing32_without_rewriting_history() -> Result<()> {
	let mut f = Fixture::with_upgrade(false).await?;
	// Install the exact historical migration, as an already deployed parser2
	// authority would have it. Setup35 must extend it without replacing it.
	let migration = include_str!("../../migrations/0032_commander_parser_upgrade.sql");
	sqlx::raw_sql(migration).execute(&mut f.db).await?;
	sqlx::query(
		"INSERT INTO edda_commander.schema_migration \
		VALUES(32,encode(sha256(convert_to($1,'UTF8')),'hex'))",
	)
	.bind(migration)
	.execute(&mut f.db)
	.await?;
	let online = OnlineArchive::open(&mut f.db, &f.root, &f.authority).await?;
	let events = [
		json!({
			"event":"Materials",
			"Raw":[{"Name":"polonium","Count":30}],
			"Manufactured":[{"Name":"chemicalprocessors","Count":5}],
			"Encoded":[{"Name":"legacyfirmware","Count":8}]
		}),
		json!({"event":"Synthesis","Materials":[{"Name":"polonium","Count":4}]}),
		json!({
			"event":"EngineerCraft",
			"Ingredients":[{"Name":"polonium","Count":3},{"Name":"legacyfirmware","Count":2}]
		}),
		json!({
			"event":"MissionCompleted",
			"MaterialsReward":[
				{"Name":"polonium","Category":"Raw","Count":2},
				{"Name":"chemicalprocessors","Category":"Manufactured","Count":3}
			]
		}),
		json!({"event":"Music","MusicTrack":"Exploration"}),
	];
	let records = events
		.into_iter()
		.enumerate()
		.map(|(i, e)| private::record(i as u64 + 7, e))
		.collect::<Vec<_>>();
	online.append(&mut f.db, &records).await?;
	online.tick(&mut f.db).await?;
	online.close(&mut f.db).await?;
	let raw = f.raw_hashes()?;
	let legacy = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.unwrap();
	ensure!(
		legacy.checkpoint.materials().count(Raw, "polonium") == Some(30)
			&& legacy.checkpoint.progress().unknown_events() == 4
	);
	let generation = new_generation(&mut f.db, 3, 1).await?;
	replay_generation(&mut f.db, &f.root, generation, 60).await?;
	ensure!(
		commander_plan_parser_upgrade(&mut f.db, &f.root, &limits(), generation)
			.await
			.is_err(),
		"parser3 admitted before explicit35"
	);
	let before = fs::read(f.root.join(".commander-authority"))?;
	let setup = commander_setup_parser_upgrade(&mut f.db, &f.root, &limits()).await?;
	ensure!(
		setup["supported_parser_versions"] == json!([1, 2, 3, 4, 5])
			&& fs::read(f.root.join(".commander-authority"))? == before
	);
	// Repeated setup is checksum-checked and leaves active state untouched.
	commander_setup_parser_upgrade(&mut f.db, &f.root, &limits()).await?;
	let plan = commander_plan_parser_upgrade(&mut f.db, &f.root, &limits(), generation).await?;
	ensure!(plan.previous_parser == 1 && plan.target_parser == 3);
	let outcome = commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan).await?;
	let p = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.unwrap()
		.checkpoint;
	ensure!(
		p.parser_version() == 3
			&& p.progress().unknown_events() == 0
			&& p.materials().completeness().values().all(|v| *v)
	);
	ensure!(
		p.materials().count(Raw, "polonium") == Some(25)
			&& p.materials().count(Encoded, "legacyfirmware") == Some(6)
			&& p.materials().count(Manufactured, "chemicalprocessors") == Some(8)
	);
	ensure!(f.raw_hashes()? == raw);
	let target = new_generation(&mut f.db, 2, 1).await?;
	replay_generation(&mut f.db, &f.root, target, 60).await?;
	ensure!(
		commander_plan_parser_upgrade(&mut f.db, &f.root, &limits(), target)
			.await
			.is_err(),
		"parser downgrade admitted"
	);
	// A fresh actual writer session must resume parser3 and reject the old marker.
	ensure!(
		OnlineArchive::open(&mut f.db, &f.root, &f.authority)
			.await
			.is_err()
	);
	let mut restarted = f.database.connect().await?;
	let online = OnlineArchive::open(&mut restarted, &f.root, &outcome.authority).await?;
	online.recover(&mut restarted).await?;
	online.tick(&mut restarted).await?;
	online.close(&mut restarted).await?;
	let after = read_runtime_context(&mut restarted, &f.profile.checkpoint)
		.await?
		.unwrap()
		.checkpoint;
	ensure!(serde_json::to_value(after)? == serde_json::to_value(p)? && f.raw_hashes()? == raw);
	f.cluster.assert_storage_bound()?;
	Ok(())
}

#[tokio::test]
#[ignore = "owned parser 3 to 4 rebuild with unchanged raw history and frozen legacy checkpoint"]
async fn data_sales_become_neutral_only_after_parser_four_activation() -> Result<()> {
	let mut f = Fixture::new().await?;
	let plan = f.plan_version(EXPANDED_PARSER_VERSION).await?;
	let v3 = commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan).await?;
	let online = OnlineArchive::open(&mut f.db, &f.root, &v3.authority).await?;
	let records = [
		private::record(
			7,
			json!({
				"event":"Materials",
				"Raw":[{"Name":"polonium","Count":15}],
				"Manufactured":[],
				"Encoded":[]
			}),
		),
		private::record(
			8,
			json!({"event":"SellExplorationData","TotalEarnings":100}),
		),
		private::record(
			9,
			json!({"event":"SellOrganicData","MarketID":1,"BioData":[]}),
		),
	];
	online.append(&mut f.db, &records).await?;
	online.tick(&mut f.db).await?;
	online.close(&mut f.db).await?;

	let raw = f.raw_hashes()?;
	let old = read_generation(&mut f.db, v3.authority.generation_id)
		.await?
		.context("parser 3 checkpoint absent")?;
	ensure!(
		old.checkpoint.progress().unknown_events() == 2
			&& old
				.checkpoint
				.materials()
				.completeness()
				.values()
				.all(|v| !*v)
	);
	let plan = f.plan_version(MATERIAL_NEUTRAL_PARSER_VERSION).await?;
	ensure!(plan.previous_parser == EXPANDED_PARSER_VERSION);
	ensure!(plan.target_parser == MATERIAL_NEUTRAL_PARSER_VERSION);
	commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan).await?;
	let active = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.context("parser 4 context absent")?
		.checkpoint;
	ensure!(
		active.progress().unknown_events() == 0
			&& active.materials().completeness().values().all(|v| *v)
			&& active.materials().counts() == old.checkpoint.materials().counts()
	);
	let retired = read_generation(&mut f.db, old.id)
		.await?
		.context("retired parser 3 checkpoint absent")?;
	ensure!(serde_json::to_vec(&retired.checkpoint)? == serde_json::to_vec(&old.checkpoint)?);
	ensure!(f.raw_hashes()? == raw);
	f.cluster.assert_storage_bound()?;
	Ok(())
}

/// Installs one historical migration exactly, as an older binary's `parser
/// setup` would have left it.
async fn install_exact(db: &mut PgConnection, version: i32, migration: &'static str) -> Result<()> {
	sqlx::raw_sql(migration).execute(&mut *db).await?;
	sqlx::query(
		"INSERT INTO edda_commander.schema_migration \
		VALUES($1,encode(sha256(convert_to($2,'UTF8')),'hex'))",
	)
	.bind(version)
	.bind(migration)
	.execute(&mut *db)
	.await?;
	Ok(())
}

async fn migration_rows(db: &mut PgConnection) -> Result<Vec<(i32, String)>> {
	Ok(sqlx::query_as(
		"SELECT version,sha256 FROM edda_commander.schema_migration \
		WHERE version>=32 ORDER BY version",
	)
	.fetch_all(db)
	.await?)
}

#[tokio::test]
#[ignore = "owned migration 86 over an existing parser 4 authority, parser 5 spending, downgrade refusal and restart"]
#[expect(
	clippy::too_many_lines,
	reason = "one owned database carries the proof from parser 4 through migration 86 to parser 5"
)]
async fn material_spending_applies_only_after_migration_86_and_parser_five_activation() -> Result<()>
{
	let mut f = Fixture::with_upgrade(false).await?;
	// A database that an earlier binary set up for parser 4.
	for (version, migration) in [
		(
			32,
			include_str!("../../migrations/0032_commander_parser_upgrade.sql"),
		),
		(
			35,
			include_str!("../../migrations/0035_commander_expanded_parser.sql"),
		),
		(
			55,
			include_str!("../../migrations/0055_commander_material_neutral_parser.sql"),
		),
	] {
		install_exact(&mut f.db, version, migration).await?;
	}
	let earlier = migration_rows(&mut f.db).await?;
	ensure!(earlier.iter().map(|(v, _)| *v).collect::<Vec<_>>() == [32, 35, 55]);
	let plan = f.plan_version(MATERIAL_NEUTRAL_PARSER_VERSION).await?;
	let v4 = commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan).await?;
	let online = OnlineArchive::open(&mut f.db, &f.root, &v4.authority).await?;
	let events = [
		json!({"event":"Materials","Raw":[
			{"Name":"polonium","Count":30},
			{"Name":"vanadium","Count":40}
		],
			"Manufactured":[{"Name":"chemicalprocessors","Count":8}],"Encoded":[{"Name":"legacyfirmware","Count":5}]}),
		json!({"event":"EngineerContribution","Engineer":"Synthetic","EngineerID":1,
			"Type":"Materials","Material":"polonium","Quantity":3,"TotalQuantity":3}),
		json!({"event":"EngineerContribution","Engineer":"Synthetic","EngineerID":1,
			"Type":"Commodity","Commodity":"gold","Quantity":2,"TotalQuantity":2}),
		json!({
			"event":"ScientificResearch",
			"MarketID":7,
			"Name":"legacyfirmware",
			"Category":"Encoded",
			"Count":2
		}),
		json!({"event":"TechnologyBroker","BrokerType":"Human","MarketID":7,"ItemsUnlocked":[],
			"Commodities":[{"Name":"gold","Count":6}],
			"Materials":[{"Name":"vanadium","Count":30,"Category":"Raw"},
				{"Name":"chemicalprocessors","Count":2,"Category":"Manufactured"}]}),
		json!({"event":"BuyMicroResources","TotalCount":2,"Price":10,"MarketID":7,
			"MicroResources":[{"Name":"healthpack","Category":"Consumable","Count":2}]}),
		json!({
			"event":"CrimeBountyPayoff",
			"WasGlobalPayoff":0,
			"MaxTierPaidOff":1,
			"Jurisdictions":[]
		}),
	];
	let records = events
		.into_iter()
		.enumerate()
		.map(|(i, e)| private::record(i as u64 + 7, e))
		.collect::<Vec<_>>();
	online.append(&mut f.db, &records).await?;
	online.tick(&mut f.db).await?;
	online.close(&mut f.db).await?;
	let raw = f.raw_hashes()?;
	let old = read_generation(&mut f.db, v4.authority.generation_id)
		.await?
		.context("parser 4 checkpoint absent")?;
	ensure!(
		old.checkpoint.progress().unknown_events() == 6
			&& old
				.checkpoint
				.materials()
				.completeness()
				.values()
				.all(|v| !*v)
			&& old.checkpoint.materials().count(Raw, "polonium") == Some(30)
	);

	// Parser 5 is refused until migration 86 widens the guards.
	let target = new_generation(&mut f.db, MATERIAL_SPEND_PARSER_VERSION, 1).await?;
	replay_generation(&mut f.db, &f.root, target, 60).await?;
	ensure!(
		commander_plan_parser_upgrade(&mut f.db, &f.root, &limits(), target)
			.await
			.is_err(),
		"parser5 admitted before explicit86"
	);
	let marker = fs::read(f.root.join(".commander-authority"))?;
	let setup = commander_setup_parser_upgrade(&mut f.db, &f.root, &limits()).await?;
	ensure!(
		setup["supported_parser_versions"] == json!([1, 2, 3, 4, 5])
			&& fs::read(f.root.join(".commander-authority"))? == marker
	);
	// Setup keeps the earlier rows and adds only 86, with the checksum of the
	// migration this binary carries.
	let installed = migration_rows(&mut f.db).await?;
	let migration86 = include_str!("../../migrations/0086_commander_material_spend_parser.sql");
	let expected86: String =
		sqlx::query_scalar("SELECT encode(sha256(convert_to($1,'UTF8')),'hex')")
			.bind(migration86)
			.fetch_one(&mut f.db)
			.await?;
	ensure!(installed[..3] == earlier[..] && installed[3..] == [(86, expected86)]);
	commander_setup_parser_upgrade(&mut f.db, &f.root, &limits()).await?;
	ensure!(migration_rows(&mut f.db).await? == installed);

	let plan = commander_plan_parser_upgrade(&mut f.db, &f.root, &limits(), target).await?;
	ensure!(
		plan.previous_parser == MATERIAL_NEUTRAL_PARSER_VERSION
			&& plan.target_parser == MATERIAL_SPEND_PARSER_VERSION
	);
	let v5 = commander_upgrade_parser(&mut f.db, &f.root, &limits(), &plan).await?;
	let p = read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.context("parser 5 context absent")?
		.checkpoint;
	ensure!(
		p.parser_version() == MATERIAL_SPEND_PARSER_VERSION
			&& p.progress().unknown_events() == 0
			&& p.materials().completeness().values().all(|v| *v)
	);
	ensure!(
		p.materials().count(Raw, "polonium") == Some(27)
			&& p.materials().count(Raw, "vanadium") == Some(10)
			&& p.materials().count(Manufactured, "chemicalprocessors") == Some(6)
			&& p.materials().count(Encoded, "legacyfirmware") == Some(3)
	);
	let edges: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_commander.authority_transition \
		WHERE previous_parser=4 AND target_parser=5",
	)
	.fetch_one(&mut f.db)
	.await?;
	ensure!(edges == 1, "parser 4 to 5 edge not recorded");
	let retired = read_generation(&mut f.db, old.id)
		.await?
		.context("retired parser 4 checkpoint absent")?;
	ensure!(serde_json::to_vec(&retired.checkpoint)? == serde_json::to_vec(&old.checkpoint)?);
	ensure!(f.raw_hashes()? == raw);

	let lower = new_generation(&mut f.db, MATERIAL_NEUTRAL_PARSER_VERSION, 1).await?;
	replay_generation(&mut f.db, &f.root, lower, 60).await?;
	ensure!(
		commander_plan_parser_upgrade(&mut f.db, &f.root, &limits(), lower)
			.await
			.is_err(),
		"parser downgrade admitted"
	);
	// A fresh writer session resumes parser 5 under the returned authority.
	let mut restarted = f.database.connect().await?;
	let online = OnlineArchive::open(&mut restarted, &f.root, &v5.authority).await?;
	online.recover(&mut restarted).await?;
	online.tick(&mut restarted).await?;
	online.close(&mut restarted).await?;
	let after = read_runtime_context(&mut restarted, &f.profile.checkpoint)
		.await?
		.context("restarted context absent")?
		.checkpoint;
	ensure!(serde_json::to_value(after)? == serde_json::to_value(p)? && f.raw_hashes()? == raw);
	f.cluster.assert_storage_bound()?;
	Ok(())
}
