//! Independent private SQL enrollment review; isolated cluster identities only.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_commander::{CheckpointBounds, CommanderProfile, CommanderRoles};
use edda_domain::{CollectorId, CommanderId};
use edda_runtime::{CommanderCapability, RoleSet, authorize_commander_login};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::Value;
use sqlx::{Connection, PgConnection};
struct Fixture {
    cluster: IsolatedPostgres,
    database: IsolatedDatabase,
    db: PgConnection,
    profile: CommanderProfile,
}
async fn fixture() -> Result<Fixture> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    edda_runtime::configure_roles(&mut db, &RoleSet::with_prefix(database.name())).await?;
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("enrollment-review")?,
        stream_id: "enrollment-review-stream".into(),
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
    edda_runtime::configure_commander_profile(
        &mut db,
        &profile,
        &CommanderRoles::with_prefix(database.name()),
    )
    .await?;
    Ok(Fixture {
        cluster,
        database,
        db,
        profile,
    })
}
async fn inventory(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('roles',(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(oid,rolname,rolcanlogin,rolinherit,rolsuper,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,rolconfig) ORDER BY oid) FROM pg_catalog.pg_roles WHERE rolname LIKE 'edda_%'),'members',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(m) ORDER BY roleid,member,grantor) FROM pg_catalog.pg_auth_members m),'databases',(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(oid,datname,datdba,datacl) ORDER BY oid) FROM pg_catalog.pg_database),'settings',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(s) ORDER BY setdatabase,setrole) FROM pg_catalog.pg_db_role_setting s),'profile',edda_commander.configuration_status())").fetch_one(db).await?)
}
#[tokio::test]
#[ignore = "explicit isolated shared-object foreign database ACL dependency review"]
async fn explicit_foreign_database_acl_refuses_enrollment_without_removing_the_grant() -> Result<()>
{
    let mut f = fixture().await?;
    let foreign = f.cluster.create_database().await?;
    let login = format!("{}_foreign_acl", f.database.name());
    sqlx::query(&format!("CREATE ROLE {login} LOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS")).execute(&mut f.db).await?;
    for privilege in ["CREATE", "CONNECT", "TEMPORARY"] {
        sqlx::query(&format!(
            "GRANT {privilege} ON DATABASE {} TO {login}",
            foreign.name()
        ))
        .execute(&mut f.db)
        .await?;
        let shared_acl:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_shdepend d JOIN pg_catalog.pg_roles r ON r.oid=d.refobjid WHERE r.rolname=$1 AND d.dbid=0 AND d.classid='pg_catalog.pg_database'::pg_catalog.regclass AND d.objid=(SELECT oid FROM pg_catalog.pg_database WHERE datname=$2) AND d.deptype='a')").bind(&login).bind(foreign.name()).fetch_one(&mut f.db).await?;
        ensure!(
            shared_acl,
            "fixture did not create a real shared ACL dependency"
        );
        let mut actual = PgConnection::connect_with(&foreign.options().username(&login)).await?;
        if privilege == "CREATE" {
            let mut tx = actual.begin().await?;
            sqlx::query("CREATE SCHEMA owned_foreign_scope_probe")
                .execute(&mut *tx)
                .await?;
            tx.rollback().await?;
        }
        actual.close().await?;
        let before = inventory(&mut f.db).await?;
        let result = authorize_commander_login(
            &mut f.db,
            &login,
            CommanderCapability::Reader,
            f.profile.profile_id,
        )
        .await;
        ensure!(
            result.is_err(),
            "enrollment accepted explicit foreign database {privilege}"
        );
        ensure!(
            inventory(&mut f.db).await? == before,
            "enrollment repaired foreign ACL or changed identity state"
        );
        sqlx::query(&format!(
            "REVOKE {privilege} ON DATABASE {} FROM {login}",
            foreign.name()
        ))
        .execute(&mut f.db)
        .await?;
    }
    // An explicit CONNECT grant on this profile's own database is legitimate.
    sqlx::query(&format!(
        "GRANT CONNECT ON DATABASE {} TO {login}",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    authorize_commander_login(
        &mut f.db,
        &login,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated SET ROLE operator current identity with untrusted real session"]
async fn elevated_current_role_does_not_authorize_an_untrusted_session() -> Result<()> {
    let mut f = fixture().await?;
    let login = format!("{}_ordinary", f.database.name());
    let operator = format!("{}_operator", f.database.name());
    let candidate = format!("{}_unapproved", f.database.name());
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;CREATE ROLE {operator} NOLOGIN SUPERUSER;GRANT {operator} TO {login} WITH INHERIT FALSE, SET TRUE")).execute(&mut f.db).await?;
    let mut session = PgConnection::connect_with(&f.database.options().username(&login)).await?;
    sqlx::query(&format!("SET ROLE {operator}"))
        .execute(&mut session)
        .await?;
    let principals:(String,String,bool,bool)=sqlx::query_as("SELECT current_user::pg_catalog.text,session_user::pg_catalog.text,(SELECT rolsuper FROM pg_catalog.pg_roles WHERE rolname=current_user),(SELECT rolsuper OR pg_catalog.pg_has_role(oid,'pg_database_owner','MEMBER') FROM pg_catalog.pg_roles WHERE rolname=session_user)").fetch_one(&mut session).await?;
    ensure!(
        principals == (operator.clone(), login.clone(), true, false),
        "fixture did not isolate current from session operator authority"
    );
    let before = inventory(&mut f.db).await?;
    ensure!(
        authorize_commander_login(
            &mut session,
            &candidate,
            CommanderCapability::Reader,
            f.profile.profile_id
        )
        .await
        .is_err()
    );
    ensure!(
        inventory(&mut f.db).await? == before,
        "operator current identity bypassed session authority"
    );
    sqlx::query("RESET ROLE").execute(&mut session).await?;
    session.close().await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated persisted privileged/unknown startup defaults and safe reuse review"]
async fn persisted_privileged_or_unknown_defaults_are_refused_before_cold_session_activation()
-> Result<()> {
    let mut f = fixture().await?;
    let mut failures = Vec::new();
    for (index, (scoped, key, value)) in [
        (false, "session_replication_role", "replica"),
        (true, "session_replication_role", "replica"),
        (false, "session_preload_libraries", ""),
        (true, "edda_review.unknown_setting", "synthetic"),
    ]
    .into_iter()
    .enumerate()
    {
        let login = format!("{}_defaults_{index}", f.database.name());
        sqlx::query(&format!("CREATE ROLE {login} LOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS")).execute(&mut f.db).await?;
        let database = if scoped {
            format!(" IN DATABASE {}", f.database.name())
        } else {
            String::new()
        };
        sqlx::query(&format!(
            "ALTER ROLE {login}{database} SET {key}='{}'",
            value.replace('\'', "''")
        ))
        .execute(&mut f.db)
        .await?;
        if key == "session_replication_role" {
            let mut cold =
                PgConnection::connect_with(&f.database.options().username(&login)).await?;
            ensure!(
                sqlx::query_scalar::<_, bool>(
                    "SELECT pg_catalog.current_setting('session_replication_role')='replica'"
                )
                .fetch_one(&mut cold)
                .await?,
                "fixture default did not affect the cold login"
            );
            cold.close().await?;
            ensure!(
                sqlx::query_scalar::<_, bool>(
                    "SELECT pg_catalog.current_setting('session_replication_role')='origin'"
                )
                .fetch_one(&mut f.db)
                .await?
            );
        }
        let before = inventory(&mut f.db).await?;
        let result = authorize_commander_login(
            &mut f.db,
            &login,
            CommanderCapability::Reader,
            f.profile.profile_id,
        )
        .await;
        if result.is_ok() || inventory(&mut f.db).await? != before {
            failures.push(format!("{key} scoped={scoped}"));
        }
    }
    ensure!(
        failures.is_empty(),
        "enrollment accepted or changed privileged/unknown defaults: {failures:?}"
    );
    let login = format!("{}_safe_defaults", f.database.name());
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;ALTER ROLE {login} SET statement_timeout='3s';ALTER ROLE {login} IN DATABASE {} SET lock_timeout='750ms'",f.database.name())).execute(&mut f.db).await?;
    let settings:Value=sqlx::query_scalar("SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(s) ORDER BY setdatabase,setrole) FROM pg_catalog.pg_db_role_setting s WHERE setrole=(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=$1)").bind(&login).fetch_one(&mut f.db).await?;
    authorize_commander_login(
        &mut f.db,
        &login,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    ensure!(sqlx::query_scalar::<_,Value>("SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(s) ORDER BY setdatabase,setrole) FROM pg_catalog.pg_db_role_setting s WHERE setrole=(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=$1)").bind(&login).fetch_one(&mut f.db).await?==settings,"safe existing login defaults were rewritten");
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated database-wide privileged defaults refuse new login creation atomically"]
async fn database_wide_privileged_defaults_leave_no_new_login_or_membership() -> Result<()> {
    let mut f = fixture().await?;
    let mut failures = Vec::new();
    for (index, (key, value)) in [
        ("session_replication_role", "replica"),
        ("session_preload_libraries", ""),
    ]
    .into_iter()
    .enumerate()
    {
        sqlx::query(&format!(
            "ALTER DATABASE {} SET {key}='{}'",
            f.database.name(),
            value.replace('\'', "''")
        ))
        .execute(&mut f.db)
        .await?;
        let recorded:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_db_role_setting WHERE setrole=0 AND setdatabase=(SELECT oid FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()))").fetch_one(&mut f.db).await?;
        ensure!(
            recorded,
            "fixture did not establish database-wide startup defaults"
        );
        let login = format!("{}_db_default_{index}", f.database.name());
        let before = inventory(&mut f.db).await?;
        let result = authorize_commander_login(
            &mut f.db,
            &login,
            CommanderCapability::Reader,
            f.profile.profile_id,
        )
        .await;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=$1)")
                .bind(&login)
                .fetch_one(&mut f.db)
                .await?;
        if result.is_ok() || exists || inventory(&mut f.db).await? != before {
            failures.push(key);
        }
        sqlx::query(&format!("ALTER DATABASE {} RESET {key}", f.database.name()))
            .execute(&mut f.db)
            .await?;
    }
    ensure!(
        failures.is_empty(),
        "database-wide defaults admitted or left a partial login: {failures:?}"
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}
