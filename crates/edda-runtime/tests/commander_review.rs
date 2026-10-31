//! Independent actual-login scope checks in an entirely owned PostgreSQL cluster.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_commander::{CheckpointBounds, CommanderProfile, CommanderRoles};
use edda_domain::{CollectorId, CommanderId};
use edda_runtime::{CommanderCapability, configure_commander_profile, verify_commander_service};
use edda_test_support::IsolatedPostgres;
use sqlx::{Connection, PgConnection};

struct Fixture {
    _cluster: IsolatedPostgres,
    admin: PgConnection,
    reader: PgConnection,
    roles: CommanderRoles,
    login: String,
}
async fn fixture() -> Result<Fixture> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic-review")?,
        collector_id: CollectorId::new("synthetic-review")?,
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
    configure_commander_profile(&mut admin, &profile, &roles).await?;
    let login = format!("{}_review", database.name());
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {} TO {login}",roles.reader)).execute(&mut admin).await?;
    let mut reader = PgConnection::connect_with(&database.options().username(&login)).await?;
    verify_commander_service(&mut reader, CommanderCapability::Reader).await?;
    Ok(Fixture {
        _cluster: cluster,
        admin,
        reader,
        roles,
        login,
    })
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL commander bound-attribute review"]
async fn startup_refuses_elevated_attributes_on_the_settable_bound_capability() -> Result<()> {
    let mut f = fixture().await?;
    for attribute in ["CREATEROLE", "CREATEDB", "REPLICATION", "BYPASSRLS"] {
        sqlx::query(&format!("ALTER ROLE {} {attribute}", f.roles.reader))
            .execute(&mut f.admin)
            .await?;
        let accepted = verify_commander_service(&mut f.reader, CommanderCapability::Reader)
            .await
            .is_ok();
        if accepted {
            sqlx::query(&format!("SET ROLE {}", f.roles.reader))
                .execute(&mut f.reader)
                .await?;
            let current: String = sqlx::query_scalar("SELECT current_user::text")
                .fetch_one(&mut f.reader)
                .await?;
            ensure!(
                current == f.roles.reader,
                "bound capability could not actually be selected"
            );
            sqlx::query("RESET ROLE").execute(&mut f.reader).await?;
        }
        sqlx::query(&format!("ALTER ROLE {} NO{attribute}", f.roles.reader))
            .execute(&mut f.admin)
            .await?;
        ensure!(
            !accepted,
            "startup accepted {attribute} on the settable bound capability"
        );
        verify_commander_service(&mut f.reader, CommanderCapability::Reader).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL commander dormant-capability review"]
async fn startup_audits_dormant_private_grants_on_a_noninherited_settable_capability() -> Result<()>
{
    let mut f = fixture().await?;
    sqlx::raw_sql(&format!("GRANT {} TO {} WITH INHERIT FALSE, SET TRUE;GRANT USAGE ON SCHEMA edda_commander TO {};GRANT SELECT ON edda_commander.active_context TO {};GRANT EXECUTE ON FUNCTION edda_commander.configuration_status() TO {};GRANT SELECT(event_id) ON edda_commander.raw_index TO {}",f.roles.reader,f.login,f.login,f.login,f.login,f.roles.reader)).execute(&mut f.admin).await?;
    let effective: bool = sqlx::query_scalar("SELECT pg_catalog.has_column_privilege(current_user,'edda_commander.raw_index','event_id','SELECT')").fetch_one(&mut f.reader).await?;
    ensure!(
        !effective,
        "regression fixture accidentally inherited the private grant"
    );
    let accepted = verify_commander_service(&mut f.reader, CommanderCapability::Reader)
        .await
        .is_ok();
    if accepted {
        sqlx::query(&format!("SET ROLE {}", f.roles.reader))
            .execute(&mut f.reader)
            .await?;
        sqlx::query("SELECT event_id FROM edda_commander.raw_index")
            .execute(&mut f.reader)
            .await?;
        sqlx::query("RESET ROLE").execute(&mut f.reader).await?;
    }
    ensure!(
        !accepted,
        "startup accepted a dormant raw locator grant usable after SET ROLE"
    );
    sqlx::query(&format!(
        "REVOKE SELECT(event_id) ON edda_commander.raw_index FROM {}",
        f.roles.reader
    ))
    .execute(&mut f.admin)
    .await?;
    verify_commander_service(&mut f.reader, CommanderCapability::Reader).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL commander unrelated-function delegation review"]
async fn startup_refuses_dormant_function_delegation_outside_managed_namespaces() -> Result<()> {
    let mut f = fixture().await?;
    let target = format!("{}_recipient", f.login);
    sqlx::raw_sql(&format!("CREATE ROLE {target} NOLOGIN;CREATE SCHEMA edda_unrelated;CREATE FUNCTION edda_unrelated.ordinary() RETURNS int LANGUAGE sql AS 'SELECT 1';REVOKE ALL ON FUNCTION edda_unrelated.ordinary() FROM PUBLIC;GRANT EXECUTE ON FUNCTION edda_unrelated.ordinary() TO {} WITH GRANT OPTION",f.roles.reader)).execute(&mut f.admin).await?;
    let usage: bool = sqlx::query_scalar(
        "SELECT pg_catalog.has_schema_privilege(current_user,'edda_unrelated','USAGE')",
    )
    .fetch_one(&mut f.reader)
    .await?;
    ensure!(
        !usage,
        "dormant fixture accidentally exposed the unrelated namespace"
    );
    let accepted = verify_commander_service(&mut f.reader, CommanderCapability::Reader)
        .await
        .is_ok();
    if accepted {
        sqlx::query(&format!("SET ROLE {}", f.roles.reader))
            .execute(&mut f.reader)
            .await?;
        ensure!(
            sqlx::query(&format!(
                "GRANT EXECUTE ON FUNCTION edda_unrelated.ordinary() TO {target}"
            ))
            .execute(&mut f.reader)
            .await
            .is_err(),
            "dormant namespace unexpectedly allowed immediate delegation"
        );
        sqlx::query("RESET ROLE").execute(&mut f.reader).await?;
    }
    ensure!(
        !accepted,
        "startup accepted dormant function delegation outside managed namespaces"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL commander/public profile separation review"]
async fn public_profile_cannot_reuse_a_preexisting_commander_owner() -> Result<()> {
    let mut f = fixture().await?;
    let prefix = f.login.strip_suffix("_review").unwrap();
    let ordinary = edda_runtime::RoleSet::with_prefix(prefix);
    let mut aliased = ordinary.clone();
    aliased.catalog_owner = f.roles.owner.clone();
    let accepted = edda_runtime::configure_roles(&mut f.admin, &aliased)
        .await
        .is_ok();
    ensure!(
        !accepted,
        "public setup reused the existing private commander owner when configured second"
    );
    edda_runtime::configure_roles(&mut f.admin, &ordinary).await?;
    verify_commander_service(&mut f.reader, CommanderCapability::Reader).await?;
    Ok(())
}
