//! Several commanders in one database: the upgrade, their independence, the
//! limits that the database itself enforces, and backup and restore.
#![cfg(unix)]
#[path = "../../edd-cache/tests/support/mod.rs"]
mod cache_fixture;
#[path = "../../edd-private-journal/tests/support/mod.rs"]
mod private;
#[path = "several_commanders_support/fixture.rs"]
mod support;
use anyhow::{Context, Result, ensure};
use edd_commander::*;
use edd_commander_state::MaterialCategory::Raw;
use edd_journal_archive::StoredRecord;
use edd_runtime::{
	CommanderCapability,
	backup::{
		BackupOptions, CommanderArchive, CommanderServiceConnect, RestoreOptions,
		ServiceConnectLogin, backup, restore,
	},
	commander_operator::{Command, execute, rebind_commander_physical},
	commander_parser::{
		commander_plan_parser_upgrade, commander_setup_parser_upgrade, commander_upgrade_parser,
	},
	verify_commander_service,
};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{fs, os::unix::fs::PermissionsExt};
use support::{Fixture, Pilot, limits, local};
use uuid::Uuid;

/// Everything that the database holds or answers for its present commander.
async fn answers(db: &mut PgConnection, pilot: &Pilot) -> Result<Value> {
	let tables: Vec<(String, Value)> = {
		let mut tables = vec![];
		for name in [
			"profile",
			"progress",
			"role_binding",
			"api_authority",
			"artifact",
			"raw_index",
			"receipt_extent",
			"generation",
			"checkpoint",
			"pending_receipt",
			"physical_rebind",
			"generation_policy",
			"parser_upgrade",
			"authority_anchor",
			"authority_transition",
			"active_context",
			"active_interest",
		] {
			let rows: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
				"SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]') \
				FROM edda_commander.{name} t"
			)))
			.fetch_one(&mut *db)
			.await
			.with_context(|| format!("read {name}"))?;
			tables.push((name.into(), rows));
		}
		tables
	};
	let functions: Value = sqlx::query_scalar(
		"SELECT jsonb_build_array(edda_commander.configuration_status(),\
		edda_commander.ingest_profile(),edda_commander.receipt_status(),(SELECT \
		jsonb_agg(to_jsonb(p)) FROM edda_commander.raw_page(0,100) p))",
	)
	.fetch_one(&mut *db)
	.await?;
	let context = read_runtime_context(&mut *db, &pilot.profile.checkpoint)
		.await?
		.context("no context")?;
	Ok(json!({
		"tables": tables,
		"functions": functions,
		"context": serde_json::to_value(&context.checkpoint)?,
		"policy": serde_json::to_value(generation_policy(&mut *db).await?)?,
		"usage": serde_json::to_value(generation_usage(&mut *db).await?)?,
	}))
}

async fn polonium(db: &mut PgConnection, pilot: &Pilot) -> Result<Option<u64>> {
	use_commander(db, pilot.profile.profile_id).await?;
	Ok(read_runtime_context(db, &pilot.profile.checkpoint)
		.await?
		.context("no context")?
		.checkpoint
		.materials()
		.count(Raw, "polonium"))
}

fn collected(sequence: u64, count: u32) -> StoredRecord {
	private::record(
		sequence,
		json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":count}),
	)
}

#[tokio::test]
#[ignore = "isolated PostgreSQL: upgrade of an existing commander database"]
async fn an_upgrade_keeps_the_history_and_every_answer() -> Result<()> {
	let mut f = Fixture::one().await?;
	// A second generation, a parser upgrade and a retired checkpoint.
	let next = f.upgraded_parser().await?;
	let before = answers(&mut f.db, &f.first).await?;
	ensure!(before["tables"][5][1].as_array().map(Vec::len) == Some(4));
	let files = f.first.archive().hashes()?;
	let marker = fs::read(f.first.root.join(".commander-authority"))?;

	let outcome = f.setup_several().await?;
	ensure!(outcome["changed"] == true);
	ensure!(answers(&mut f.db, &f.first).await? == before);
	ensure!(f.first.archive().hashes()? == files);
	ensure!(fs::read(f.first.root.join(".commander-authority"))? == marker);
	ensure!(f.setup_several().await?["changed"] == false);
	// The earlier setup steps still recognize their own migrations.
	commander_setup_parser_upgrade(&mut f.db, &f.first.root, &limits()).await?;
	edd_runtime::audit_commander_profile(&mut f.db).await?;

	let online = OnlineArchive::open(&mut f.db, &f.first.root, &next).await?;
	online.append(&mut f.db, &[collected(5, 4)]).await?;
	online.tick(&mut f.db).await?;
	online.close(&mut f.db).await?;
	ensure!(polonium(&mut f.db, &f.first).await? == Some(19));

	// A program from before the upgrade holds the earlier writer lock.
	sqlx::query("SELECT pg_advisory_lock(734781944)")
		.execute(&mut f.db)
		.await?;
	let error =
		sqlx::query("SELECT edda_commander.abort_receipt(gen_random_uuid(),gen_random_uuid())")
			.execute(&mut f.db)
			.await
			.err()
			.context("a writer with the earlier lock")?;
	ensure!(error.to_string().contains("writer session"), "{error}");
	Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL: a refused upgrade leaves the database as it was"]
async fn an_upgrade_needs_the_earlier_steps_and_no_writer() -> Result<()> {
	let mut f = Fixture::before_setup().await?;
	let error = f.setup_several().await.err().context("incomplete setup")?;
	ensure!(error.to_string().contains("parser upgrades first"));
	f.finish_setup().await?;
	let before = answers(&mut f.db, &f.first).await?;

	let mut writer = f.database.connect().await?;
	let online = OnlineArchive::open(&mut writer, &f.first.root, &f.first.authority).await?;
	ensure!(f.setup_several().await.is_err());
	online.close(&mut writer).await?;

	let profile = f.first.profile.another("second")?;
	let roles = edd_runtime::default_commander_roles(&mut f.db, profile.profile_id).await?;
	let error = edd_runtime::configure_commander_profile(&mut f.db, &profile, &roles)
		.await
		.err()
		.context("second commander before the upgrade")?;
	ensure!(error.to_string().contains("setup-several"), "{error}");
	ensure!(answers(&mut f.db, &f.first).await? == before);
	Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL: two commanders write at the same time"]
async fn an_error_in_one_journal_does_not_stop_the_other() -> Result<()> {
	let mut f = Fixture::two().await?;
	let mut first_db = f.database.connect().await?;
	let mut second_db = f.database.connect().await?;
	use_commander(&mut first_db, f.first.profile.profile_id).await?;
	use_commander(&mut second_db, f.second().profile.profile_id).await?;
	// Both writers are open at once, and neither can open the other's archive.
	let first = OnlineArchive::open(&mut first_db, &f.first.root, &f.first.authority).await?;
	let second =
		OnlineArchive::open(&mut second_db, &f.second().root, &f.second().authority).await?;
	let mut third_db = f.database.connect().await?;
	use_commander(&mut third_db, f.first.profile.profile_id).await?;
	ensure!(
		OnlineArchive::open(&mut third_db, &f.second().root, &f.second().authority)
			.await
			.is_err()
	);
	ensure!(prepare_api(&mut third_db, &f.first.root, 60).await.is_err());

	// Another record already has sequence 4, so the first journal refuses this one.
	ensure!(
		first
			.append(&mut first_db, &[collected(4, 1)])
			.await
			.is_err()
	);
	second.append(&mut second_db, &[collected(5, 7)]).await?;
	second.tick(&mut second_db).await?;
	second.close(&mut second_db).await?;
	ensure!(first.close(&mut first_db).await.is_ok());
	ensure!(polonium(&mut f.db, &f.first).await? == Some(15));
	let second = f.second.take().context("second commander")?;
	ensure!(polonium(&mut f.db, &second).await? == Some(22));

	// A damaged archive stops only its own commander.
	fs::remove_file(f.first.archive().legacy_path(2))?;
	let rebuild = new_generation(&mut first_db, 1, 1).await?;
	ensure!(
		replay_generation(&mut first_db, &f.first.root, rebuild, 60)
			.await
			.is_err()
	);
	let online = OnlineArchive::open(&mut second_db, &second.root, &second.authority).await?;
	online.append(&mut second_db, &[collected(6, 1)]).await?;
	online.tick(&mut second_db).await?;
	online.close(&mut second_db).await?;
	ensure!(polonium(&mut f.db, &second).await? == Some(23));
	Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL: rebuild, parser upgrade and rebind of one of two commanders"]
async fn maintenance_of_one_commander_leaves_the_other_alone() -> Result<()> {
	let mut f = Fixture::two().await?;
	let second = f.second.take().context("second commander")?;
	use_commander(&mut f.db, second.profile.profile_id).await?;
	let other = answers(&mut f.db, &second).await?;

	// Its writer stays open while the first one is rebuilt, upgraded and rebound.
	let mut second_db = f.database.connect().await?;
	use_commander(&mut second_db, second.profile.profile_id).await?;
	let online = OnlineArchive::open(&mut second_db, &second.root, &second.authority).await?;
	use_commander(&mut f.db, f.first.profile.profile_id).await?;
	let upgraded = f.upgraded_parser().await?;
	let q = format!("edda-restore-v1:{}\n", Uuid::new_v4()).into_bytes();
	let moved = f.first.copied(f.cluster.root(), "moved", &q)?;
	rebind_commander_physical(&mut f.db, &moved, &upgraded, &q, &limits()).await?;
	ensure!(generation_usage(&mut f.db).await?.total_metadata == 3);
	use_commander(&mut f.db, second.profile.profile_id).await?;
	ensure!(answers(&mut f.db, &second).await? == other);
	online.append(&mut second_db, &[collected(5, 7)]).await?;
	online.tick(&mut second_db).await?;
	online.close(&mut second_db).await?;
	second_db.close().await?;
	ensure!(polonium(&mut f.db, &second).await? == Some(22));

	// The other one has its own history: the same steps start from its beginning.
	let target = new_generation(&mut f.db, 2, 1).await?;
	replay_generation(&mut f.db, &second.root, target, 60).await?;
	let plan = commander_plan_parser_upgrade(&mut f.db, &second.root, &limits(), target).await?;
	let upgraded = commander_upgrade_parser(&mut f.db, &second.root, &limits(), &plan).await?;
	let moved = second.copied(f.cluster.root(), "moved-second", &q)?;
	rebind_commander_physical(&mut f.db, &moved, &upgraded.authority, &q, &limits()).await?;
	let ordinals: Vec<i64> = sqlx::query_scalar(
		"SELECT ordinal::int8 FROM edda_commander.authority_transition ORDER BY ordinal",
	)
	.fetch_all(&mut f.db)
	.await?;
	ensure!(ordinals == [1, 2], "{ordinals:?}");
	ensure!(polonium(&mut f.db, &second).await? == Some(22));
	Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL: keys and checks between two commanders"]
async fn the_database_refuses_a_row_that_names_another_commander() -> Result<()> {
	let mut f = Fixture::two().await?;
	let first = f.first.profile.profile_id;
	let second = f.second().profile.profile_id;
	let ours = f.first.authority.generation_id;
	let theirs = f.second().authority.generation_id;
	// The history of the first commander, with this authority and generation in it.
	let transition = |authority: Uuid, previous: &Uuid, generation: &Uuid| {
		format!(
			"INSERT INTO edda_commander.authority_transition_all(profile_id,ordinal,\
			operation_id,kind,previous,next,previous_generation,next_generation,through,\
			prefix_sha256,previous_state_sha256,target_state_sha256,previous_parser,\
			previous_reducer,target_parser,target_reducer,receipt,receipt_sha256) \
			SELECT '{first}',1,gen_random_uuid(),'physical',authority,authority,\
			'{previous}','{generation}',1,h,h,h,1,1,1,1,'{{}}',h \
			FROM edda_commander.authority_anchor_all,repeat('a',64) h \
			WHERE profile_id='{authority}'"
		)
	};
	// The key of this batch is random, so only the second commander has it.
	use_commander(&mut f.db, second).await?;
	let pilot = f.second.take().context("second commander")?;
	let online = OnlineArchive::open(&mut f.db, &pilot.root, &pilot.authority).await?;
	online.append(&mut f.db, &[collected(5, 1)]).await?;
	online.close(&mut f.db).await?;
	use_commander(&mut f.db, first).await?;
	for (rule, sql) in [
		(
			"23503",
			format!(
				"UPDATE edda_commander.progress_all \
				SET active_generation='{theirs}' WHERE profile_id='{first}'"
			),
		),
		(
			"23503",
			format!(
				"UPDATE edda_commander.api_authority_all \
				SET generation_id='{theirs}' WHERE profile_id='{first}'"
			),
		),
		(
			"23503",
			format!(
				"UPDATE edda_commander.checkpoint_all \
				SET profile_id='{first}' WHERE generation_id='{theirs}'"
			),
		),
		(
			"23503",
			format!(
				"UPDATE edda_commander.raw_index_all \
				SET profile_id='{first}',source_sequence=99,event_id=repeat('a',64),\
				record_index=99 WHERE profile_id='{second}' \
				AND source_sequence=5"
			),
		),
		("23503", transition(first, &theirs, &ours)),
		("23503", transition(first, &ours, &theirs)),
		("23514", transition(second, &ours, &ours)),
		(
			"23514",
			format!(
				"UPDATE edda_commander.authority_anchor_all \
				SET authority=(SELECT authority FROM edda_commander.authority_anchor_all \
				WHERE profile_id='{second}') WHERE profile_id='{first}'"
			),
		),
		(
			"44000",
			"UPDATE edda_commander.progress SET profile_id=gen_random_uuid()".into(),
		),
	] {
		let mut tx = f.db.begin().await?;
		// Triggers refuse some of these rows too. The keys must do it alone.
		sqlx::raw_sql("DO $$ DECLARE t regclass; BEGIN FOR t IN SELECT oid FROM pg_class WHERE relnamespace='edda_commander'::regnamespace AND relkind='r' LOOP EXECUTE format('ALTER TABLE %s DISABLE TRIGGER USER',t); END LOOP; END $$")
			.execute(&mut *tx)
			.await?;
		let error = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
			.execute(&mut *tx)
			.await
			.err()
			.with_context(|| format!("accepted: {sql}"))?;
		let code = error
			.as_database_error()
			.and_then(sqlx::error::DatabaseError::code)
			.unwrap_or_default();
		ensure!(code == rule, "{sql}: {error}");
		tx.rollback().await?;
	}
	Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL: a login that belongs to one of two commanders"]
async fn a_service_login_reaches_only_its_own_commander() -> Result<()> {
	let mut f = Fixture::two().await?;
	let first = f.first.profile.profile_id;
	let second = f.second().profile.profile_id;
	for capability in [CommanderCapability::Ingest, CommanderCapability::Reader] {
		let login = format!("{}_pilot_{capability:?}", f.database.name()).to_lowercase();
		use_commander(&mut f.db, first).await?;
		edd_runtime::authorize_commander_login(&mut f.db, &login, capability, first).await?;
		// A login belongs to one commander.
		use_commander(&mut f.db, second).await?;
		ensure!(
			edd_runtime::authorize_commander_login(&mut f.db, &login, capability, second)
				.await
				.is_err()
		);

		let mut service =
			PgConnection::connect_with(&f.database.options().username(&login)).await?;
		let error = sqlx::query("SELECT edda_commander.configuration_status()")
			.execute(&mut service)
			.await
			.err()
			.context("no commander chosen")?;
		ensure!(error.to_string().contains("several commanders"), "{error}");
		use_commander(&mut service, first).await?;
		let status = verify_commander_service(&mut service, capability).await?;
		ensure!(status.profile_id == first);

		use_commander(&mut service, second).await?;
		for sql in [
			"SELECT edda_commander.configuration_status()",
			"SELECT * FROM edda_commander.active_context",
			"SELECT edda_commander.raw_page(0,10)",
			"SELECT edda_commander.lock_key(734781944)",
			"SELECT edda_commander.current_commander()",
			"SELECT * FROM edda_commander.raw_index_all",
			"SELECT * FROM edda_commander.raw_index",
		] {
			ensure!(
				sqlx::query(sql).execute(&mut service).await.is_err(),
				"{capability:?} reached another commander: {sql}"
			);
		}
		service.close().await?;
	}
	Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL: operator commands with one commander, with several, and with a wrong name"]
async fn operator_commands_name_one_of_several_commanders() -> Result<()> {
	let mut f = Fixture::one().await?;
	execute(&mut f.db, None, Command::Audit).await?;
	f.setup_several().await?;
	execute(&mut f.db, None, Command::Audit).await?;
	f.enroll_second().await?;

	let error = execute(&mut f.db, None, Command::Audit)
		.await
		.err()
		.context("no commander named")?;
	ensure!(error.to_string().contains("--commander: first, second"));
	ensure!(
		execute(&mut f.db, Some("third"), Command::Audit)
			.await
			.is_err()
	);
	for pilot in [&f.first, f.second.as_ref().context("second commander")?] {
		let name = pilot.profile.commander_id.as_str();
		let status = execute(&mut f.db, Some(name), Command::Audit).await?;
		ensure!(status["profile_id"] == json!(pilot.profile.profile_id));
	}
	let list = execute(&mut f.db, None, Command::List).await?;
	ensure!(list["commanders"].as_array().map(Vec::len) == Some(2));
	Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL: pg_dump, pg_restore and rebind of two commanders"]
async fn a_backup_restores_every_commander() -> Result<()> {
	let mut f = Fixture::two().await?;
	let second = f.second.take().context("second commander")?;
	let mut before = vec![];
	for pilot in [&f.first, &second] {
		use_commander(&mut f.db, pilot.profile.profile_id).await?;
		before.push(answers(&mut f.db, pilot).await?);
	}
	let bundle = f.cluster.root().join("bundle");
	let further = |root| CommanderArchive {
		commander_id: second.profile.commander_id.clone(),
		archive_dir: root,
	};
	let mut options = BackupOptions {
		further: Vec::new(),
		local: local(&f.cluster),
		archive_dir: f.first.root.clone(),
		output_dir: bundle.clone(),
		limits: edd_runtime::backup::BackupLimits::default(),
		service_connect: Vec::new(),
	};
	// A backup without the other commander would look complete and isn't.
	let error = backup(&mut f.db, &options)
		.await
		.err()
		.context("incomplete backup")?;
	ensure!(error.to_string().contains("second"), "{error}");
	ensure!(!bundle.exists());
	options.further = vec![further(second.root.clone())];
	let twice = CommanderServiceConnect {
		version: 1,
		profile_id: second.profile.profile_id,
		logins: vec![ServiceConnectLogin {
			login: "edd_second_reader".into(),
			capability: CommanderCapability::Reader,
		}],
	};
	options.service_connect = vec![twice.clone(), twice];
	let error = backup(&mut f.db, &options)
		.await
		.err()
		.context("two authorizations for one commander")?;
	ensure!(error.to_string().contains("more than one"), "{error}");
	options.service_connect = Vec::new();
	// An error in one archive says whose it is.
	fs::set_permissions(&second.root, fs::Permissions::from_mode(0o755))?;
	let error = backup(&mut f.db, &options)
		.await
		.err()
		.context("an archive that others can read")?;
	ensure!(
		format!("{error:#}").contains("commander second"),
		"{error:#}"
	);
	fs::set_permissions(&second.root, fs::Permissions::from_mode(0o700))?;
	backup(&mut f.db, &options).await?;

	let target = IsolatedPostgres::start().await?;
	let target_database = target.create_database().await?;
	let mut db = target_database.connect().await?;
	let roots = [target.root().join("first"), target.root().join("second")];
	restore(
		&mut db,
		&RestoreOptions {
			further: vec![further(roots[1].clone())],
			local: local(&target),
			bundle_dir: bundle,
			archive_dir: roots[0].clone(),
			limits: edd_runtime::backup::BackupLimits::default(),
		},
	)
	.await?;
	for ((pilot, root), before) in [&f.first, &second].into_iter().zip(&roots).zip(before) {
		use_commander(&mut db, pilot.profile.profile_id).await?;
		ensure!(answers(&mut db, pilot).await? == before);
		let q = fs::read(root.join(".restore-incomplete"))?;
		let rebound =
			rebind_commander_physical(&mut db, root, &pilot.authority, &q, &limits()).await?;
		let online = OnlineArchive::open(&mut db, root, &rebound.authority).await?;
		online.append(&mut db, &[collected(5, 2)]).await?;
		online.tick(&mut db).await?;
		online.close(&mut db).await?;
		ensure!(polonium(&mut db, pilot).await? == Some(17));
	}
	Ok(())
}
