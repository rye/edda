//! Actual format3 recovery with pruned derived payloads and retained lineage.
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
#[path = "../../edd-cache/tests/support/mod.rs"]
mod cache_fixture;
#[path = "../../edd-private-journal/tests/support/mod.rs"]
mod private;
use anyhow::{Context, Result, ensure};
use edd_commander::{
	BackupSnapshot, CommanderProfile, CommanderRoles, GenerationPolicyRequest, OnlineArchive,
	RebindLimits,
};
use edd_commander_state::{CheckpointBounds, MaterialCategory::Raw};
use edd_domain::{CoarseInterest, CollectorId, CommanderId, PositionLy};
use edd_journal_archive::StoredRecord;
use edd_journal_protocol::{JournalRecord, event_id};
use edd_runtime::{
	RoleSet,
	backup::{BackupLimits, BackupOptions, LocalTools, RestoreOptions, backup, restore},
	commander_lifecycle::{
		commander_configure_generation_policy, commander_generation_lifecycle_status,
		commander_plan_generation_reclaim, commander_reclaim_generation_checkpoints,
		commander_setup_generation_lifecycle,
	},
	commander_operator::rebind_commander_physical,
};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	collections::{BTreeMap, BTreeSet},
	fs,
	os::unix::fs::PermissionsExt,
	path::{Path, PathBuf},
};
struct Current {
	cluster: IsolatedPostgres,
	db: PgConnection,
	root: PathBuf,
}
fn local(cluster: &IsolatedPostgres) -> LocalTools {
	LocalTools {
		bin_dir: cluster.bin_dir().to_owned(),
		socket_dir: cluster.socket_dir(),
		same_host_untunneled_unix_socket: true,
	}
}
fn raw_hashes(root: &Path) -> Result<BTreeMap<String, String>> {
	private::Archive {
		path: root.to_owned(),
		collector: "lifecycle-backup".into(),
		stream: "lifecycle-backup-stream".into(),
	}
	.hashes()
}
fn record(sequence: u64, event: &Value) -> StoredRecord {
	let raw_line = format!("{}\r\n", serde_json::to_string(&event).unwrap());
	let file_id = "private\0lifecycle-backup".to_owned();
	let byte_offset = sequence * 4096;
	StoredRecord {
		record: JournalRecord {
			sequence,
			event_id: event_id(&file_id, byte_offset, &raw_line),
			file_id,
			byte_offset,
			raw_line,
		},
		received_at_unix: 946_684_800 + sequence,
	}
}
async fn raw_state(db: &mut PgConnection) -> Result<Value> {
	Ok(sqlx::query_scalar(
		"SELECT pg_catalog.jsonb_build_object('raw',(SELECT \
		pg_catalog.jsonb_agg(pg_catalog.to_jsonb(r) ORDER BY source_sequence) FROM \
		edda_commander.raw_index r),'artifacts',(SELECT \
		pg_catalog.jsonb_agg(pg_catalog.to_jsonb(a) ORDER BY kind,key) FROM \
		edda_commander.artifact a),'extents',(SELECT \
		pg_catalog.jsonb_agg(pg_catalog.to_jsonb(e) ORDER BY first_sequence) FROM \
		edda_commander.receipt_extent e),'progress',(SELECT \
		pg_catalog.to_jsonb(p)-'active_generation' FROM edda_commander.progress p))",
	)
	.fetch_one(db)
	.await?)
}
async fn history(db: &mut PgConnection, ids: &[uuid::Uuid]) -> Result<Value> {
	Ok(sqlx::query_scalar(
		"SELECT pg_catalog.jsonb_build_object('generations',(SELECT \
		pg_catalog.jsonb_agg(pg_catalog.to_jsonb(g)-'state' ORDER BY id) FROM \
		edda_commander.generation g WHERE \
		id=ANY(($1::pg_catalog.text[])::pg_catalog.uuid[])),'checkpoints',(SELECT \
		pg_catalog.jsonb_agg(pg_catalog.to_jsonb(c) ORDER BY generation_id) FROM \
		edda_commander.checkpoint c WHERE \
		generation_id=ANY(($1::pg_catalog.text[])::pg_catalog.uuid[])))",
	)
	.bind(ids.iter().map(ToString::to_string).collect::<Vec<_>>())
	.fetch_one(db)
	.await?)
}
async fn source_generation(db: &mut PgConnection) -> Result<String> {
	Ok(
		sqlx::query_scalar("SELECT source_generation FROM edda_commander.active_interest")
			.fetch_one(db)
			.await?,
	)
}
#[tokio::test]
#[ignore = "explicit isolated five pg_dump/restore cycles retain pruned lifecycle30 lineage and exact later reduction"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn pruned_payload_history_survives_backup_restore_and_new_authorities_beyond_four_rows()
-> Result<()> {
	let cluster = IsolatedPostgres::start().await?;
	let database = cluster.create_database().await?;
	let mut db = database.connect().await?;
	edd_runtime::migrate(&mut db).await?;
	let public = RoleSet::with_prefix(database.name());
	edd_runtime::configure_roles(&mut db, &public).await?;
	edd_cache::configure(&mut db, &cache_fixture::policy(), None).await?;
	let roles = CommanderRoles::with_prefix(database.name());
	let profile = CommanderProfile {
		profile_id: uuid::Uuid::new_v4(),
		commander_id: CommanderId::new("synthetic")?,
		collector_id: CollectorId::new("lifecycle-backup")?,
		stream_id: "lifecycle-backup-stream".into(),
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
			max_warning_codes: 64,
		},
	};
	edd_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
	let archive = private::Archive::new(
		cluster.root(),
		"source",
		"lifecycle-backup",
		"lifecycle-backup-stream",
	)?;
	for path in [
		&archive.path,
		&archive.path.join("records"),
		&archive.path.join("batches"),
	] {
		fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
	}
	private::private_write(&archive.path.join("store.lock"), b"")?;
	for stored in [
		record(
			1,
			&json!({
				"timestamp":"2000-01-01T00:00:00Z",
				"event":"Location",
				"SystemAddress":u64::MAX,
				"StarSystem":"PRIVATE lifecycle origin",
				"StarPos":[1,2,3]
			}),
		),
		record(
			2,
			&json!({
				"event":"Materials",
				"Raw":[{"Name":"polonium","Count":13}],
				"Manufactured":[],
				"Encoded":[]
			}),
		),
	] {
		private::private_write(
			&archive.legacy_path(stored.record.sequence),
			&serde_json::to_vec(&stored)?,
		)?;
	}
	edd_commander::bootstrap_archive(&mut db, &archive.path, 60).await?;
	let generation = edd_commander::new_generation(&mut db, 1, 1).await?;
	edd_commander::replay_generation(&mut db, &archive.path, generation, 60).await?;
	edd_commander::activate_runtime_generation(&mut db, generation, None).await?;
	edd_commander::prepare_api(&mut db, &archive.path, 60).await?;
	let old_interest = CoarseInterest {
		schema_version: 1,
		commander_id: profile.commander_id.clone(),
		source_generation: source_generation(&mut db).await?,
		source_revision: 2,
		confirmed_position: Some(PositionLy {
			x: 1.0,
			y: 2.0,
			z: 3.0,
		}),
		observed_at: Some("2000-01-01T00:00:00Z".into()),
		received_at_unix: Some(946_684_801),
		transport_gap: false,
	};
	edd_cache::update_interest(&mut db, &old_interest).await?;
	let limits = RebindLimits {
		max_files: 100,
		max_records: 100,
		max_archive_bytes: 2_097_152,
		max_seconds: 60,
	};
	let policy = commander_setup_generation_lifecycle(&mut db, &archive.path, &limits).await?;
	ensure!(!policy.configured && policy.resident_limit == 4 && policy.metadata_limit == 4);
	let mut current = Current {
		cluster,
		db,
		root: archive.path,
	};
	let mut ids = vec![generation];
	let mut epochs = BTreeSet::from([old_interest.source_generation.clone()]);
	for round in 0..5 {
		if round == 3 {
			let status =
				commander_generation_lifecycle_status(&mut current.db, &current.root, &limits)
					.await?;
			ensure!(status.usage.total_metadata == 4 && status.usage.resident_generations == 4);
			let policy = commander_configure_generation_policy(
				&mut current.db,
				&current.root,
				&limits,
				&GenerationPolicyRequest {
					version: 1,
					fence: status.fence,
					resident_limit: 4,
					metadata_limit: 8,
				},
			)
			.await?;
			ensure!(policy.configured && policy.metadata_limit == 8);
			let selected = ids[..2].to_vec();
			let before: Vec<Value> = sqlx::query_scalar(
				"SELECT pg_catalog.to_jsonb(c)-'state_bytes'-'payload_state' \
				FROM edda_commander.checkpoint c \
				WHERE generation_id=ANY(($1::pg_catalog.text[])::pg_catalog.uuid[]) \
				ORDER BY generation_id",
			)
			.bind(selected.iter().map(ToString::to_string).collect::<Vec<_>>())
			.fetch_all(&mut current.db)
			.await?;
			let plan = commander_plan_generation_reclaim(
				&mut current.db,
				&current.root,
				&limits,
				&selected,
			)
			.await?;
			ensure!(plan.candidates.len() == 2);
			commander_reclaim_generation_checkpoints(
				&mut current.db,
				&current.root,
				&limits,
				&plan,
			)
			.await?;
			let after: Vec<Value> = sqlx::query_scalar(
				"SELECT pg_catalog.to_jsonb(c)-'state_bytes'-'payload_state' \
				FROM edda_commander.checkpoint c \
				WHERE generation_id=ANY(($1::pg_catalog.text[])::pg_catalog.uuid[]) \
				ORDER BY generation_id",
			)
			.bind(selected.iter().map(ToString::to_string).collect::<Vec<_>>())
			.fetch_all(&mut current.db)
			.await?;
			ensure!(
				before == after,
				"reclaim altered retained checkpoint metadata"
			);
		}
		let status =
			commander_generation_lifecycle_status(&mut current.db, &current.root, &limits).await?;
		ensure!(
			status.usage.total_metadata == u32::try_from(ids.len())?
				&& status.usage.resident_generations <= 4
		);
		let raw = raw_state(&mut current.db).await?;
		let old_history = history(&mut current.db, &ids).await?;
		let files = raw_hashes(&current.root)?;
		let bundle = current.cluster.root().join("bundle");
		backup(
			&mut current.db,
			&BackupOptions {
				further: Vec::new(),
				local: local(&current.cluster),
				archive_dir: current.root.clone(),
				output_dir: bundle.clone(),
				limits: BackupLimits::default(),
				service_connect: Vec::new(),
			},
		)
		.await?;
		let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
		let snapshot: BackupSnapshot = serde_json::from_value(manifest["commander"].clone())?;
		ensure!(
			manifest["format_version"] == 3
				&& snapshot.version == 2
				&& snapshot.generation_count == u32::try_from(ids.len())?
				&& snapshot.resident_generation_count == Some(status.usage.resident_generations)
				&& snapshot.pruned_checkpoint_count == Some(if round >= 3 { 2 } else { 0 })
		);
		let target = IsolatedPostgres::start().await?;
		let database = target.create_database().await?;
		let mut restored = database.connect().await?;
		let root = target.root().join("restored");
		let report = restore(
			&mut restored,
			&RestoreOptions {
				further: Vec::new(),
				local: local(&target),
				bundle_dir: bundle,
				archive_dir: root.clone(),
				limits: BackupLimits::default(),
			},
		)
		.await?;
		ensure!(
			report["status"] == "restored_commander_quarantined" && report["activated"] == false
		);
		ensure!(
			raw_state(&mut restored).await? == raw
				&& history(&mut restored, &ids).await? == old_history
		);
		ensure!(
			raw_hashes(&root)? == files,
			"restore changed canonical filesystem input bytes"
		);
		let quarantine = fs::read(root.join(".restore-incomplete"))?;
		ensure!(
			OnlineArchive::open(&mut restored, &root, &snapshot.authority)
				.await
				.is_err()
		);
		let acl: Option<String> = sqlx::query_scalar(
			"SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database \
			WHERE datname=pg_catalog.current_database()",
		)
		.fetch_one(&mut restored)
		.await?;
		let rebound = rebind_commander_physical(
			&mut restored,
			&root,
			&snapshot.authority,
			&quarantine,
			&limits,
		)
		.await?;
		ensure!(
			rebound.quarantine_cleared
				&& !rebound.services_activated
				&& rebound.authority.generation_id != snapshot.authority.generation_id
				&& rebound.authority.authority_id != snapshot.authority.authority_id
		);
		ensure!(
			raw_state(&mut restored).await? == raw
				&& history(&mut restored, &ids).await? == old_history,
			"rebind changed retained source/lineage facts"
		);
		ensure!(
			raw_hashes(&root)? == files,
			"rebind changed canonical filesystem input bytes"
		);
		let retired: bool = sqlx::query_scalar(
			"SELECT pg_catalog.bool_and(state='retired') \
			FROM edda_commander.generation \
			WHERE id=ANY(($1::pg_catalog.text[])::pg_catalog.uuid[])",
		)
		.bind(ids.iter().map(ToString::to_string).collect::<Vec<_>>())
		.fetch_one(&mut restored)
		.await?;
		ensure!(
			retired,
			"a retained old generation changed to an unexpected lifecycle state"
		);
		ensure!(epochs.insert(source_generation(&mut restored).await?));
		ids.push(rebound.authority.generation_id);
		ensure!(
			sqlx::query_scalar::<_, Option<String>>(
				"SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database \
				WHERE datname=pg_catalog.current_database()"
			)
			.fetch_one(&mut restored)
			.await?
				== acl
		);
		for role in public
			.names()
			.into_iter()
			.chain(roles.names().map(str::to_owned))
		{
			ensure!(
				sqlx::query_scalar::<_, bool>(
					"SELECT NOT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1"
				)
				.bind(&role)
				.fetch_one(&mut restored)
				.await?
			);
			ensure!(
				!sqlx::query_scalar::<_, bool>(
					"SELECT pg_catalog.has_database_privilege($1,\
					pg_catalog.current_database(),'CONNECT')"
				)
				.bind(&role)
				.fetch_one(&mut restored)
				.await?
			);
		}
		let online = OnlineArchive::open(&mut restored, &root, &rebound.authority).await?;
		if round >= 3 {
			let delta = record(
				if round == 3 { 3 } else { 4 },
				&json!({
					"event":"MaterialCollected",
					"Category":"Raw",
					"Name":"polonium",
					"Count":if round==3 {2}else{3}
				}),
			);
			online
				.append(&mut restored, std::slice::from_ref(&delta))
				.await?;
			online.tick(&mut restored).await?;
			online.tick(&mut restored).await?;
			ensure!(
				serde_json::to_value(
					edd_commander::lookup_receipts(&mut restored, &[delta.record.sequence]).await?
				)? == serde_json::to_value(vec![edd_commander::record_metadata(&delta, 0)?])?
			);
		}
		online.close(&mut restored).await?;
		let context = edd_commander::read_runtime_context(&mut restored, &profile.checkpoint)
			.await?
			.context("active context missing")?;
		ensure!(
			context.checkpoint.materials().count(Raw, "polonium")
				== Some(match round.cmp(&3) {
					std::cmp::Ordering::Less => 13,
					std::cmp::Ordering::Equal => 15,
					std::cmp::Ordering::Greater => 18,
				})
		);
		let usage = edd_commander::generation_usage(&mut restored).await?;
		ensure!(
			usage.total_metadata == u32::try_from(ids.len())?
				&& usage.resident_generations <= 4
				&& usage.pruned_checkpoints == if round >= 3 { 2 } else { 0 }
		);
		current.cluster.assert_storage_bound()?;
		target.assert_storage_bound()?;
		current = Current {
			cluster: target,
			db: restored,
			root,
		};
	}
	ensure!(ids.len() == 6 && epochs.len() == 6);
	let mut latest = old_interest.clone();
	latest.source_generation = source_generation(&mut current.db).await?;
	latest.source_revision = 4;
	ensure!(
		edd_cache::update_interest(&mut current.db, &latest).await?["status"]
			== "reconciliation_required"
	);
	let retained: Value = sqlx::query_scalar(
		"SELECT pg_catalog.jsonb_build_object('projection',projection,'pending',\
		pending_generation) FROM edda_cache.interest \
		WHERE commander_id='synthetic'",
	)
	.fetch_one(&mut current.db)
	.await?;
	ensure!(
		retained["projection"] == serde_json::to_value(&old_interest)?
			&& retained["pending"] == latest.source_generation
	);
	ensure!(
		!edd_cache::refresh_protection(&mut current.db)
			.await?
			.complete
	);
	current.db.close().await?;
	current.cluster.assert_storage_bound()?;
	Ok(())
}
