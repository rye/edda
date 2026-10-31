//! Independent offline rebind CAS, phase recovery and cache-generation review.
#![cfg(unix)]
#[path = "../../edda-cache/tests/support/mod.rs"]
#[allow(dead_code)]
mod cache_fixture;
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
use anyhow::{Result, bail, ensure};
use edda_commander::{
    ApiAuthority, CheckpointBounds, CommanderProfile, CommanderRoles, OnlineArchive, RebindLimits,
    RebindStage, StoredRecord,
};
use edda_domain::{CoarseInterest, CollectorId, CommanderId, PositionLy};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_runtime::{RoleSet, rebind_commander_physical, rebind_commander_physical_with_hook};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

struct Fixture {
    cluster: IsolatedPostgres,
    database: IsolatedDatabase,
    db: PgConnection,
    roles: CommanderRoles,
    source: PathBuf,
    target: PathBuf,
    authority: ApiAuthority,
    quarantine: Vec<u8>,
}
fn limits() -> RebindLimits {
    RebindLimits {
        max_files: 100,
        max_records: 100,
        max_archive_bytes: 2097152,
        max_seconds: 60,
    }
}
async fn fixture(extra_generations: u32) -> Result<Fixture> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let public = RoleSet::with_prefix(database.name());
    edda_runtime::configure_roles(&mut db, &public).await?;
    edda_cache::configure(&mut db, &cache_fixture::policy(), None).await?;
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("review-collector")?,
        stream_id: "review-stream".into(),
        max_history_records: 100,
        max_raw_bytes: 1048576,
        max_archive_bytes: 2097152,
        max_artifacts: 100,
        checkpoint: CheckpointBounds {
            max_bytes: 1048576,
            max_material_items_per_category: 32,
            max_material_name_bytes: 128,
            max_exploration_systems: 32,
            max_exploration_bodies_per_system: 32,
            max_warning_codes: 64,
        },
    };
    let roles = CommanderRoles::with_prefix(database.name());
    edda_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
    let archive = private::Archive::new(
        cluster.root(),
        "source",
        "review-collector",
        "review-stream",
    )?;
    for path in [
        &archive.path,
        &archive.path.join("records"),
        &archive.path.join("batches"),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    private::private_write(&archive.path.join("store.lock"), b"")?;
    let raw_line="{\"timestamp\":\"2026-10-25T06:00:00Z\",\"event\":\"Location\",\"SystemAddress\":18446744073709551615,\"StarSystem\":\"PRIVATE review location\",\"StarPos\":[1,2,3]}\r\n".to_owned();
    let record = StoredRecord {
        record: JournalRecord {
            sequence: 1,
            event_id: event_id("private\0source", 0, &raw_line),
            file_id: "private\0source".into(),
            byte_offset: 0,
            raw_line,
        },
        received_at_unix: 1792908010,
    };
    private::private_write(&archive.legacy_path(1), &serde_json::to_vec(&record)?)?;
    edda_commander::bootstrap_archive(&mut db, &archive.path, 60).await?;
    let generation = edda_commander::new_generation(&mut db, 1, 1).await?;
    edda_commander::replay_generation(&mut db, &archive.path, generation, 60).await?;
    edda_commander::activate_runtime_generation(&mut db, generation, None).await?;
    for _ in 0..extra_generations {
        edda_commander::new_generation(&mut db, 1, 1).await?;
    }
    let authority = edda_commander::prepare_api(&mut db, &archive.path, 60).await?;
    let target = cluster.root().join("copied-restored-authority");
    fs::create_dir(&target)?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?;
    for directory in ["records", "batches"] {
        fs::create_dir(target.join(directory))?;
        fs::set_permissions(target.join(directory), fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(archive.path.join(directory))? {
            let entry = entry?;
            private::private_write(
                &target.join(directory).join(entry.file_name()),
                &fs::read(entry.path())?,
            )?;
        }
    }
    for name in ["enrollment.json", ".commander-authority"] {
        private::private_write(&target.join(name), &fs::read(archive.path.join(name))?)?;
    }
    private::private_write(&target.join("store.lock"), b"")?;
    let quarantine = format!("edda-restore-v1:{}\n", uuid::Uuid::new_v4()).into_bytes();
    private::private_write(&target.join(".restore-incomplete"), &quarantine)?;
    sqlx::query(&format!(
        "REVOKE CONNECT ON DATABASE {} FROM PUBLIC",
        database.name()
    ))
    .execute(&mut db)
    .await?;
    Ok(Fixture {
        cluster,
        database,
        db,
        roles,
        source: archive.path,
        target,
        authority,
        quarantine,
    })
}
async fn inventory(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('migrations',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(t) ORDER BY version) FROM edda_commander.schema_migration t),'generations',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(t) ORDER BY id) FROM edda_commander.generation t),'checkpoints',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(t) ORDER BY generation_id) FROM edda_commander.checkpoint t),'progress',(SELECT pg_catalog.to_jsonb(t) FROM edda_commander.progress t),'authority',(SELECT pg_catalog.to_jsonb(t) FROM edda_commander.api_authority t),'objects',(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(c.relname,c.relkind,c.relowner,c.relacl) ORDER BY c.relname) FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_commander'),'functions',(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(p.proname,p.proargtypes::pg_catalog.text,p.proowner,p.proacl,p.proconfig,p.prosrc) ORDER BY p.proname,p.oid) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='edda_commander'))").fetch_one(db).await?)
}
async fn coarse(db: &mut PgConnection) -> Result<CoarseInterest> {
    let row=sqlx::query("SELECT commander_id,source_generation,source_revision::pg_catalog.text,confirmed_position,observed_at,received_at_unix::pg_catalog.text,transport_gap FROM edda_commander.active_interest").fetch_one(db).await?;
    let p: Vec<f64> = row.get("confirmed_position");
    let value = CoarseInterest {
        schema_version: 1,
        commander_id: CommanderId::new(row.get::<String, _>("commander_id"))?,
        source_generation: row.get("source_generation"),
        source_revision: row.get::<String, _>("source_revision").parse()?,
        confirmed_position: Some(PositionLy {
            x: p[0],
            y: p[1],
            z: p[2],
        }),
        observed_at: row.get("observed_at"),
        received_at_unix: row
            .get::<Option<String>, _>("received_at_unix")
            .map(|v| v.parse())
            .transpose()?,
        transport_gap: row.get("transport_gap"),
    };
    value.validate()?;
    Ok(value)
}

#[tokio::test]
#[ignore = "explicit isolated rebind wrong-CAS, seven phase retries and cache epoch review"]
async fn rebind_retries_one_frozen_operation_and_forces_new_cache_generation() -> Result<()> {
    let mut f = fixture(0).await?;
    let before = inventory(&mut f.db).await?;
    let marker = fs::read(f.target.join(".commander-authority"))?;
    let raw = fs::read(f.target.join("records/00000000000000000001.json"))?;
    let mut wrong = f.authority.clone();
    wrong.authority_id = uuid::Uuid::new_v4();
    ensure!(
        rebind_commander_physical(&mut f.db, &f.target, &wrong, &f.quarantine, &limits())
            .await
            .is_err()
    );
    ensure!(
        rebind_commander_physical(
            &mut f.db,
            &f.target,
            &f.authority,
            b"wrong quarantine",
            &limits()
        )
        .await
        .is_err()
    );
    ensure!(
        inventory(&mut f.db).await? == before
            && fs::read(f.target.join(".commander-authority"))? == marker
            && fs::read(f.target.join(".restore-incomplete"))? == f.quarantine
    );
    let old = coarse(&mut f.db).await?;
    edda_cache::update_interest(&mut f.db, &old).await?;
    for stage in [
        RebindStage::IntentSynced,
        RebindStage::Prepared,
        RebindStage::Applied,
        RebindStage::AuthoritySynced,
        RebindStage::Verified,
        RebindStage::IntentCleared,
        RebindStage::QuarantineCleared,
    ] {
        let mut reached = false;
        let result = rebind_commander_physical_with_hook(
            &mut f.db,
            &f.target,
            &f.authority,
            &f.quarantine,
            &limits(),
            |at| {
                if at == stage {
                    reached = true;
                    bail!("owned phase interruption");
                }
                Ok(())
            },
        )
        .await;
        ensure!(
            result.is_err() && reached,
            "requested phase was not observed: {stage:?}: {result:?}"
        );
        ensure!(fs::read(f.target.join("records/00000000000000000001.json"))? == raw);
        if stage != RebindStage::QuarantineCleared {
            ensure!(fs::read(f.target.join(".restore-incomplete"))? == f.quarantine);
            ensure!(
                OnlineArchive::open(&mut f.db, &f.target, &f.authority)
                    .await
                    .is_err()
            );
        } else {
            ensure!(!f.target.join(".restore-incomplete").exists());
        }
        if stage == RebindStage::Prepared {
            let intent: Value = sqlx::query_scalar(
                "SELECT intent FROM edda_commander.physical_rebind WHERE singleton",
            )
            .fetch_one(&mut f.db)
            .await?;
            for key in ["top", "previous", "next"] {
                let mut malformed = intent.clone();
                if key == "top" {
                    malformed["version"] = json!(1.0);
                } else {
                    malformed[key]["version"] = json!(1.0);
                }
                ensure!(
                    !sqlx::query_scalar::<_, bool>("SELECT edda_commander.valid_rebind_intent($1)")
                        .bind(malformed)
                        .fetch_one(&mut f.db)
                        .await?,
                    "decimal version passed the SQL DTO validator"
                );
            }
        }
    }
    // A stopped command after Q removal must retry as the same operation.
    rebind_commander_physical(&mut f.db, &f.target, &f.authority, &f.quarantine, &limits()).await?;
    let next: ApiAuthority =
        serde_json::from_slice(&fs::read(f.target.join(".commander-authority"))?)?;
    ensure!(
        next.authority_id != f.authority.authority_id
            && next.generation_id != f.authority.generation_id
            && next.profile_id == f.authority.profile_id
    );
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_commander.generation")
            .fetch_one(&mut f.db)
            .await?
            == 2
    );
    ensure!(
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM edda_commander.physical_rebind WHERE singleton"
        )
        .fetch_one(&mut f.db)
        .await?
            == "verified"
    );
    let new = coarse(&mut f.db).await?;
    ensure!(
        new.source_generation != old.source_generation
            && new.source_revision == old.source_revision
            && new.confirmed_position == old.confirmed_position
    );
    let receipt = edda_cache::update_interest(&mut f.db, &new).await?;
    ensure!(
        receipt["status"] == "reconciliation_required" && receipt["projection_changed"] == false
    );
    let pending:Value=sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('projection',projection,'pending',pending_generation) FROM edda_cache.interest WHERE commander_id='synthetic'").fetch_one(&mut f.db).await?;
    ensure!(
        pending["projection"] == serde_json::to_value(&old)?
            && pending["pending"] == new.source_generation
    );
    ensure!(edda_cache::refresh_protection(&mut f.db).await?["complete"] == false);
    ensure!(
        OnlineArchive::open(&mut f.db, &f.source, &f.authority)
            .await
            .is_err(),
        "old physical root remained authoritative"
    );
    let online = OnlineArchive::open(&mut f.db, &f.target, &next).await?;
    online.close(&mut f.db).await?;
    ensure!(
        rebind_commander_physical(&mut f.db, &f.target, &next, &f.quarantine, &limits())
            .await
            .is_err(),
        "new authority silently reused cleared quarantine"
    );
    ensure!(
        rebind_commander_physical(
            &mut f.db,
            &f.target,
            &f.authority,
            b"wrong quarantine",
            &limits()
        )
        .await
        .is_err(),
        "completed retry ignored quarantine acknowledgement"
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated pre28 scope and full generation bound no-mutation review"]
async fn refusal_preserves_pre28_public_acl_and_full_history_before_any_migration() -> Result<()> {
    let mut f = fixture(0).await?;
    sqlx::query("GRANT EXECUTE ON FUNCTION edda_commander.raw_page(numeric,integer) TO PUBLIC")
        .execute(&mut f.db)
        .await?;
    let before = inventory(&mut f.db).await?;
    ensure!(
        rebind_commander_physical(&mut f.db, &f.target, &f.authority, &f.quarantine, &limits())
            .await
            .is_err()
    );
    ensure!(
        inventory(&mut f.db).await? == before,
        "refusal repaired or migrated the stale PUBLIC grant"
    );
    ensure!(fs::read(f.target.join(".restore-incomplete"))? == f.quarantine);
    ensure!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM edda_commander.schema_migration WHERE version=28)"
        )
        .fetch_one(&mut f.db)
        .await?
    );
    sqlx::query("REVOKE EXECUTE ON FUNCTION edda_commander.raw_page(numeric,integer) FROM PUBLIC")
        .execute(&mut f.db)
        .await?;
    let mut full = fixture(3).await?;
    let before = inventory(&mut full.db).await?;
    let marker = fs::read(full.target.join(".commander-authority"))?;
    ensure!(
        rebind_commander_physical(
            &mut full.db,
            &full.target,
            &full.authority,
            &full.quarantine,
            &limits()
        )
        .await
        .is_err()
    );
    ensure!(
        inventory(&mut full.db).await? == before,
        "full history refusal mutated SQL"
    );
    ensure!(
        fs::read(full.target.join(".commander-authority"))? == marker
            && fs::read(full.target.join(".restore-incomplete"))? == full.quarantine
    );
    ensure!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM edda_commander.schema_migration WHERE version=28)"
        )
        .fetch_one(&mut full.db)
        .await?
    );
    full.cluster.assert_storage_bound()?;
    for root in [&f.target, &full.target] {
        for name in [
            ".commander-rebind-intent",
            "..commander-rebind-intent.pending",
            ".commander-rebind-authority.pending",
        ] {
            ensure!(
                !root.join(name).exists(),
                "refusal left a filesystem rebind publication"
            );
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated actual service and definer-current/operator-session boundary review"]
async fn service_and_untrusted_session_cannot_rebind_or_gain_connect() -> Result<()> {
    let mut f = fixture(0).await?;
    let login = format!("{}_review_reader", f.database.name());
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {} TO {login};GRANT CONNECT ON DATABASE {} TO {login}",f.roles.reader,f.database.name())).execute(&mut f.db).await?;
    let mut reader = PgConnection::connect_with(&f.database.options().username(&login)).await?;
    sqlx::query(&format!(
        "REVOKE CONNECT ON DATABASE {} FROM {login}",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    let before = inventory(&mut f.db).await?;
    sqlx::query(&format!("SET ROLE {}", f.roles.reader))
        .execute(&mut f.db)
        .await?;
    ensure!(
        rebind_commander_physical(&mut f.db, &f.target, &f.authority, &f.quarantine, &limits())
            .await
            .is_err()
    );
    sqlx::query("RESET ROLE").execute(&mut f.db).await?;
    ensure!(inventory(&mut f.db).await? == before);
    let logins: Vec<String> = sqlx::query_scalar(
        "SELECT rolname FROM pg_catalog.pg_roles WHERE rolcanlogin ORDER BY rolname",
    )
    .fetch_all(&mut f.db)
    .await?;
    ensure!(
        rebind_commander_physical(
            &mut reader,
            &f.target,
            &f.authority,
            &f.quarantine,
            &limits()
        )
        .await
        .is_err()
    );
    ensure!(inventory(&mut f.db).await? == before);
    let mut stopped = false;
    let result = rebind_commander_physical_with_hook(
        &mut f.db,
        &f.target,
        &f.authority,
        &f.quarantine,
        &limits(),
        |stage| {
            if stage == RebindStage::Prepared {
                stopped = true;
                bail!("owned prepared pause");
            }
            Ok(())
        },
    )
    .await;
    ensure!(
        result.is_err() && stopped,
        "prepared hook not reached: {result:?}"
    );
    let before = inventory(&mut f.db).await?;
    for sql in [
        "SELECT edda_commander.rebind_prepare('{}'::jsonb)",
        "SELECT edda_commander.rebind_apply('00000000-0000-0000-0000-000000000001'::uuid)",
        "SELECT edda_commander.rebind_verify('00000000-0000-0000-0000-000000000001'::uuid)",
    ] {
        ensure!(sqlx::query(sql).execute(&mut reader).await.is_err());
    }
    ensure!(inventory(&mut f.db).await? == before);
    // A controlled owning fixture wrapper proves current_user can be trusted
    // while session_user is a real untrusted service login.
    sqlx::raw_sql("CREATE SCHEMA rebind_review;CREATE FUNCTION rebind_review.operator_check(enforce boolean) RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$BEGIN IF enforce THEN PERFORM edda_commander.rebind_assert_operator();END IF;RETURN current_user<>session_user;END;$$;REVOKE ALL ON FUNCTION rebind_review.operator_check(boolean) FROM PUBLIC;").execute(&mut f.db).await?;
    sqlx::raw_sql(&format!("GRANT USAGE ON SCHEMA rebind_review TO {login};GRANT EXECUTE ON FUNCTION rebind_review.operator_check(boolean) TO {login}")).execute(&mut f.db).await?;
    ensure!(
        sqlx::query_scalar::<_, bool>("SELECT rebind_review.operator_check(false)")
            .fetch_one(&mut reader)
            .await?
    );
    ensure!(
        sqlx::query("SELECT rebind_review.operator_check(true)")
            .execute(&mut reader)
            .await
            .is_err(),
        "trusted definer current_user bypassed service session_user"
    );
    edda_commander::attach_writer_session(&mut f.db).await?;
    ensure!(
        !sqlx::query_scalar::<_, bool>("SELECT rebind_review.operator_check(true)")
            .fetch_one(&mut f.db)
            .await?
    );
    sqlx::query("SELECT pg_catalog.pg_advisory_unlock(734781944::pg_catalog.int8)")
        .execute(&mut f.db)
        .await?;
    sqlx::query("DROP SCHEMA rebind_review CASCADE")
        .execute(&mut f.db)
        .await?;
    let acl:Option<String>=sqlx::query_scalar("SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut f.db).await?;
    rebind_commander_physical(&mut f.db, &f.target, &f.authority, &f.quarantine, &limits()).await?;
    ensure!(sqlx::query_scalar::<_,Option<String>>("SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut f.db).await?==acl,"rebind changed database access");
    for role in f.roles.names().into_iter().chain([login.as_str()]) {
        ensure!(!sqlx::query_scalar::<_,bool>("SELECT pg_catalog.has_database_privilege($1,pg_catalog.current_database(),'CONNECT')").bind(role).fetch_one(&mut f.db).await?);
    }
    reader.close().await?;
    ensure!(
        sqlx::query_scalar::<_, String>(
            "SELECT rolname FROM pg_catalog.pg_roles WHERE rolcanlogin ORDER BY rolname"
        )
        .fetch_all(&mut f.db)
        .await?
            == logins,
        "rebind created or activated a login"
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated tracked/raw outer transaction integrity review"]
async fn outer_transactions_are_refused_without_committing_callers_work() -> Result<()> {
    let mut f = fixture(0).await?;
    sqlx::query("CREATE TEMP TABLE rebind_outer_sentinel(value integer) ON COMMIT PRESERVE ROWS")
        .execute(&mut f.db)
        .await?;
    let before = inventory(&mut f.db).await?;
    let mut tx = f.db.begin().await?;
    sqlx::query("INSERT INTO rebind_outer_sentinel VALUES(1)")
        .execute(&mut *tx)
        .await?;
    ensure!(
        rebind_commander_physical(&mut tx, &f.target, &f.authority, &f.quarantine, &limits())
            .await
            .is_err()
    );
    tx.rollback().await?;
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM rebind_outer_sentinel")
            .fetch_one(&mut f.db)
            .await?
            == 0
    );
    ensure!(inventory(&mut f.db).await? == before);
    sqlx::query("BEGIN").execute(&mut f.db).await?;
    sqlx::query("INSERT INTO rebind_outer_sentinel VALUES(2)")
        .execute(&mut f.db)
        .await?;
    let mut reached = false;
    let result = rebind_commander_physical_with_hook(
        &mut f.db,
        &f.target,
        &f.authority,
        &f.quarantine,
        &limits(),
        |stage| {
            if stage == RebindStage::IntentSynced {
                reached = true;
                bail!("owned transaction-integrity stop");
            }
            Ok(())
        },
    )
    .await;
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    let rows = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM rebind_outer_sentinel")
        .fetch_one(&mut f.db)
        .await?;
    ensure!(
        result.is_err() && !reached && rows == 0,
        "raw outer transaction was not rejected before work: reached={reached}, committed_sentinel_rows={rows}, result={result:?}"
    );
    ensure!(inventory(&mut f.db).await? == before);
    ensure!(!f.target.join(".commander-rebind-intent").exists());
    ensure!(fs::read(f.target.join(".restore-incomplete"))? == f.quarantine);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated database writer fence and caller lock ownership review"]
async fn writer_exclusion_refuses_another_backend_and_preserves_callers_lock_level() -> Result<()> {
    let mut f = fixture(0).await?;
    let mut other = f.database.connect().await?;
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_try_advisory_lock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut other)
        .await?
    );
    let before = inventory(&mut f.db).await?;
    ensure!(
        rebind_commander_physical(&mut f.db, &f.target, &f.authority, &f.quarantine, &limits())
            .await
            .is_err()
    );
    ensure!(inventory(&mut f.db).await? == before);
    ensure!(!f.target.join(".commander-rebind-intent").exists());
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_advisory_unlock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut other)
        .await?
    );
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_try_advisory_lock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut f.db)
        .await?
    );
    let mut reached = false;
    let result = rebind_commander_physical_with_hook(
        &mut f.db,
        &f.target,
        &f.authority,
        &f.quarantine,
        &limits(),
        |stage| {
            if stage == RebindStage::IntentSynced {
                reached = true;
                bail!("owned caller-fence pause");
            }
            Ok(())
        },
    )
    .await;
    ensure!(result.is_err() && reached);
    ensure!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_try_advisory_lock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut other)
        .await?,
        "rebind released the caller-owned exclusion"
    );
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_advisory_unlock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut f.db)
        .await?
    );
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_try_advisory_lock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut other)
        .await?,
        "rebind leaked another session lock level"
    );
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_advisory_unlock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut other)
        .await?
    );
    ensure!(fs::read(f.target.join(".restore-incomplete"))? == f.quarantine);
    other.close().await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}
