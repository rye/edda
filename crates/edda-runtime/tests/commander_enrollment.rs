//! Explicit SQL enrollment uses only owned databases and synthetic identities.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_commander::{CheckpointBounds, CommanderProfile, CommanderRoles};
use edda_domain::{CollectorId, CommanderId};
use edda_runtime::{
    CommanderCapability, RoleSet, audit_commander_login, authorize_commander_login,
    verify_commander_service,
};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::Value;
use sqlx::{Connection, PgConnection};

struct Fixture {
    cluster: IsolatedPostgres,
    database: IsolatedDatabase,
    db: PgConnection,
    profile: CommanderProfile,
    roles: CommanderRoles,
    public: RoleSet,
}
async fn fixture() -> Result<Fixture> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let public = RoleSet::with_prefix(database.name());
    edda_runtime::configure_roles(&mut db, &public).await?;
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic-enrollment")?,
        collector_id: CollectorId::new("synthetic-enrollment")?,
        stream_id: "synthetic-stream".into(),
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
    Ok(Fixture {
        cluster,
        database,
        db,
        profile,
        roles,
        public,
    })
}
async fn inventory(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('roles',(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(oid,rolname,rolsuper,rolcanlogin,rolinherit,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,rolconfig) ORDER BY oid) FROM pg_catalog.pg_roles WHERE rolname LIKE 'edda_%'),'members',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(m) ORDER BY roleid,member,grantor) FROM pg_catalog.pg_auth_members m),'settings',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(s) ORDER BY setdatabase,setrole) FROM pg_catalog.pg_db_role_setting s),'database',(SELECT pg_catalog.to_jsonb(d) FROM pg_catalog.pg_database d WHERE datname=pg_catalog.current_database()),'profile',edda_commander.configuration_status())").fetch_one(db).await?)
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL real-login private SQL enrollment"]
async fn each_private_capability_has_one_distinct_audited_login_without_credentials_or_connect_changes()
-> Result<()> {
    let mut f = fixture().await?;
    let before = edda_runtime::audit_commander_profile(&mut f.db).await?;
    let connect:Option<String>=sqlx::query_scalar("SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut f.db).await?;
    for (suffix, cap, view, forbidden) in [
        (
            "writer",
            CommanderCapability::Ingest,
            "active_context",
            "active_interest",
        ),
        (
            "reader_login",
            CommanderCapability::Reader,
            "active_context",
            "active_interest",
        ),
        (
            "interest_login",
            CommanderCapability::Interest,
            "active_interest",
            "active_context",
        ),
    ] {
        let login = format!("{}_{suffix}", f.database.name());
        let outcome =
            authorize_commander_login(&mut f.db, &login, cap, f.profile.profile_id).await?;
        ensure!(
            outcome["login_created"] == true
                && outcome["connect_grants_changed"] == false
                && outcome["authority_changed"] == false
                && outcome["services_started"] == false
        );
        let password_absent: bool = sqlx::query_scalar(
            "SELECT rolpassword IS NULL FROM pg_catalog.pg_authid WHERE rolname=$1",
        )
        .bind(&login)
        .fetch_one(&mut f.db)
        .await?;
        ensure!(
            password_absent,
            "enrollment unexpectedly created authentication material"
        );
        let prior = inventory(&mut f.db).await?;
        let audited = audit_commander_login(&mut f.db, &login, cap, f.profile.profile_id).await?;
        ensure!(
            audited["status"] == "commander_login_audited"
                && audited["mutations_performed"] == false
                && audited["credentials_read"] == false
                && inventory(&mut f.db).await? == prior,
            "read-only login audit changed enrollment metadata"
        );
        let mut service =
            PgConnection::connect_with(&f.database.options().username(&login)).await?;
        verify_commander_service(&mut service, cap).await?;
        sqlx::query(&format!("SELECT * FROM edda_commander.{view}"))
            .execute(&mut service)
            .await?;
        for sql in [
            format!("SELECT * FROM edda_commander.{forbidden}"),
            "SELECT * FROM edda_commander.raw_index".into(),
            "SELECT edda_commander.new_generation(1,1)".into(),
            "SELECT * FROM edda_catalog.system_catalog".into(),
        ] {
            ensure!(
                sqlx::query(&sql).execute(&mut service).await.is_err(),
                "enrolled login escaped its private capability"
            );
        }
        let prior = inventory(&mut f.db).await?;
        let reused =
            authorize_commander_login(&mut f.db, &login, cap, f.profile.profile_id).await?;
        ensure!(
            reused["login_created"] == false && inventory(&mut f.db).await? == prior,
            "idempotent enrollment changed role settings or managed state"
        );
    }
    let after_connect:Option<String>=sqlx::query_scalar("SELECT datacl::pg_catalog.text FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()").fetch_one(&mut f.db).await?;
    ensure!(
        connect == after_connect
            && before == edda_runtime::audit_commander_profile(&mut f.db).await?
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned read-only login audit refuses missing/misdeclared/unsafe roles without granting or repairing"]
async fn login_audit_requires_existing_exact_scope_and_preserves_unsafe_input() -> Result<()> {
    let mut f = fixture().await?;
    let login = format!("{}_audited", f.database.name());
    authorize_commander_login(
        &mut f.db,
        &login,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    for (name, cap, id) in [
        (
            login.clone(),
            CommanderCapability::Interest,
            f.profile.profile_id,
        ),
        (
            login.clone(),
            CommanderCapability::Reader,
            uuid::Uuid::new_v4(),
        ),
        (
            format!("{}_absent", f.database.name()),
            CommanderCapability::Reader,
            f.profile.profile_id,
        ),
        (
            f.roles.reader.clone(),
            CommanderCapability::Reader,
            f.profile.profile_id,
        ),
    ] {
        let before = inventory(&mut f.db).await?;
        ensure!(
            audit_commander_login(&mut f.db, &name, cap, id)
                .await
                .is_err()
        );
        ensure!(
            inventory(&mut f.db).await? == before,
            "refused audit created or repaired enrollment"
        );
    }
    sqlx::query(&format!(
        "GRANT CREATE ON DATABASE {} TO {login}",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    let before = inventory(&mut f.db).await?;
    ensure!(
        audit_commander_login(
            &mut f.db,
            &login,
            CommanderCapability::Reader,
            f.profile.profile_id
        )
        .await
        .is_err()
    );
    ensure!(
        inventory(&mut f.db).await? == before,
        "audit stripped unsafe CREATE instead of refusing"
    );
    sqlx::query(&format!(
        "REVOKE CREATE ON DATABASE {} FROM {login}",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    sqlx::query(&format!(
        "ALTER ROLE {login} IN DATABASE {} SET session_replication_role='replica'",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    let before = inventory(&mut f.db).await?;
    ensure!(
        audit_commander_login(
            &mut f.db,
            &login,
            CommanderCapability::Reader,
            f.profile.profile_id
        )
        .await
        .is_err()
    );
    ensure!(
        inventory(&mut f.db).await? == before,
        "audit changed a privileged persisted setting"
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned login audit operator and caller transaction boundaries"]
async fn login_audit_never_commits_caller_work_or_grants_operator_authority() -> Result<()> {
    let mut f = fixture().await?;
    let login = format!("{}_audit_reader", f.database.name());
    authorize_commander_login(
        &mut f.db,
        &login,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    let mut service = PgConnection::connect_with(&f.database.options().username(&login)).await?;
    ensure!(
        audit_commander_login(
            &mut service,
            &login,
            CommanderCapability::Reader,
            f.profile.profile_id
        )
        .await
        .is_err()
    );
    service.close().await?;
    let initial = inventory(&mut f.db).await?;
    sqlx::query("BEGIN").execute(&mut f.db).await?;
    ensure!(
        audit_commander_login(
            &mut f.db,
            &login,
            CommanderCapability::Reader,
            f.profile.profile_id
        )
        .await
        .is_err()
    );
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    ensure!(inventory(&mut f.db).await? == initial);
    let transactional = format!("{}_audit_outer", f.database.name());
    let mut outer = f.db.begin().await?;
    authorize_commander_login(
        &mut outer,
        &transactional,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    audit_commander_login(
        &mut outer,
        &transactional,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    outer.rollback().await?;
    ensure!(
        inventory(&mut f.db).await? == initial,
        "audit committed a caller-owned enrollment"
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL unsafe private SQL enrollment refusal"]
async fn unsafe_candidates_and_bound_grants_are_refused_atomically_without_repairs() -> Result<()> {
    let mut f = fixture().await?;
    let candidate = format!("{}_candidate", f.database.name());
    let initial = inventory(&mut f.db).await?;
    for (login, id) in [
        (&candidate, uuid::Uuid::new_v4()),
        (&f.roles.owner, f.profile.profile_id),
        (&f.roles.reader, f.profile.profile_id),
        (&f.public.public_reader, f.profile.profile_id),
    ] {
        ensure!(
            authorize_commander_login(&mut f.db, login, CommanderCapability::Reader, id)
                .await
                .is_err()
        );
        ensure!(
            inventory(&mut f.db).await? == initial,
            "refused enrollment changed the bound profile/roles"
        );
    }
    for (suffix, setup) in [
        ("elevated", "LOGIN CREATEDB"),
        ("nonlogin", "NOLOGIN"),
        ("noinherit", "LOGIN NOINHERIT"),
    ] {
        let login = format!("{}_{suffix}", f.database.name());
        sqlx::query(&format!("CREATE ROLE {login} {setup}"))
            .execute(&mut f.db)
            .await?;
        let prior = inventory(&mut f.db).await?;
        ensure!(
            authorize_commander_login(
                &mut f.db,
                &login,
                CommanderCapability::Reader,
                f.profile.profile_id
            )
            .await
            .is_err()
        );
        ensure!(
            inventory(&mut f.db).await? == prior,
            "unsafe candidate was repaired or granted membership"
        );
    }
    for suffix in ["rawgrant", "unrelated", "shared", "admin", "noninherited"] {
        let login = format!("{}_{suffix}", f.database.name());
        sqlx::query(&format!("CREATE ROLE {login} LOGIN"))
            .execute(&mut f.db)
            .await?;
        let setup = match suffix {
            "rawgrant" => format!("GRANT SELECT(event_id) ON edda_commander.raw_index TO {login}"),
            "unrelated" => format!("GRANT {} TO {login}", f.public.public_reader),
            "shared" => format!("GRANT {login} TO {}", f.public.cache_runtime),
            "admin" => format!("GRANT {} TO {login} WITH ADMIN OPTION", f.roles.reader),
            _ => format!(
                "GRANT {} TO {login} WITH INHERIT FALSE, SET TRUE",
                f.roles.reader
            ),
        };
        sqlx::query(&setup).execute(&mut f.db).await?;
        let prior = inventory(&mut f.db).await?;
        ensure!(
            authorize_commander_login(
                &mut f.db,
                &login,
                CommanderCapability::Reader,
                f.profile.profile_id
            )
            .await
            .is_err(),
            "unsafe candidate {suffix} was accepted"
        );
        ensure!(
            inventory(&mut f.db).await? == prior,
            "unsafe candidate {suffix} was mutated"
        );
        // The intentional shared/admin role attacks also make the bound profile
        // unsafe. Undo only the exact owned fixture grant before the next case.
        if suffix == "shared" {
            sqlx::query(&format!("REVOKE {login} FROM {}", f.public.cache_runtime))
                .execute(&mut f.db)
                .await?;
        }
        if suffix == "admin" {
            sqlx::query(&format!("REVOKE {} FROM {login}", f.roles.reader))
                .execute(&mut f.db)
                .await?;
        }
    }
    sqlx::query(&format!(
        "GRANT SELECT(event_id) ON edda_commander.raw_index TO {}",
        f.roles.reader
    ))
    .execute(&mut f.db)
    .await?;
    let prior = inventory(&mut f.db).await?;
    ensure!(
        authorize_commander_login(
            &mut f.db,
            &candidate,
            CommanderCapability::Reader,
            f.profile.profile_id
        )
        .await
        .is_err()
    );
    ensure!(
        inventory(&mut f.db).await? == prior,
        "enrollment repaired an unsafe bound capability"
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL enrollment transaction and operator scope"]
async fn enrollment_requires_operator_scope_and_preserves_caller_transaction_boundaries()
-> Result<()> {
    let mut f = fixture().await?;
    let login = format!("{}_tx_login", f.database.name());
    let before = inventory(&mut f.db).await?;
    sqlx::query("BEGIN READ ONLY").execute(&mut f.db).await?;
    ensure!(
        authorize_commander_login(
            &mut f.db,
            &login,
            CommanderCapability::Reader,
            f.profile.profile_id
        )
        .await
        .is_err()
    );
    let still_read_only: bool =
        sqlx::query_scalar("SELECT pg_catalog.current_setting('transaction_read_only')='on'")
            .fetch_one(&mut f.db)
            .await?;
    ensure!(still_read_only);
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    ensure!(inventory(&mut f.db).await? == before);
    let mut tx = f.db.begin().await?;
    authorize_commander_login(
        &mut tx,
        &login,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    tx.rollback().await?;
    ensure!(
        inventory(&mut f.db).await? == before,
        "enrollment committed a caller's typed outer transaction"
    );
    authorize_commander_login(
        &mut f.db,
        &login,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    let mut reader = PgConnection::connect_with(&f.database.options().username(&login)).await?;
    let other = format!("{}_forbidden", f.database.name());
    let before = inventory(&mut f.db).await?;
    ensure!(
        authorize_commander_login(
            &mut reader,
            &other,
            CommanderCapability::Reader,
            f.profile.profile_id
        )
        .await
        .is_err()
    );
    ensure!(inventory(&mut f.db).await? == before);
    f.cluster.assert_storage_bound()?;
    Ok(())
}
