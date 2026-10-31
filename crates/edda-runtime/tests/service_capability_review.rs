//! Startup must audit the bound role even when membership is not inherited.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_runtime::{RoleSet, authorize_login, configure_roles};
use edda_test_support::IsolatedPostgres;
use sqlx::{Connection, PgConnection, Row};

async fn verify(db: &mut PgConnection, capability: &str) -> Result<()> {
    match capability {
        "cache" => edda_runtime::verify_cache_service(db).await,
        "importer" => edda_runtime::verify_importer_service(db).await,
        _ => unreachable!(),
    }
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL public service bound-role attribute proof"]
async fn startup_rejects_elevated_bound_roles_and_restores_metadata_scope() -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let roles = RoleSet::with_prefix(database.name());
    configure_roles(&mut admin, &roles).await?;
    for (capability, target) in [
        ("cache", &roles.cache_runtime),
        ("importer", &roles.importer_runtime),
    ] {
        let login = format!("{}_{}_svc", database.name(), capability);
        authorize_login(&mut admin, &login, capability).await?;
        let mut service = PgConnection::connect_with(&database.options().username(&login)).await?;
        sqlx::query("SET search_path=public,pg_catalog")
            .execute(&mut service)
            .await?;
        verify(&mut service, capability).await?;
        for attribute in [
            "CREATEROLE",
            "CREATEDB",
            "REPLICATION",
            "BYPASSRLS",
            "LOGIN",
        ] {
            sqlx::query(&format!("ALTER ROLE {target} {attribute}"))
                .execute(&mut admin)
                .await?;
            let new_login = format!("{}_{}_new", database.name(), capability);
            ensure!(
                authorize_login(&mut admin, &new_login, capability)
                    .await
                    .is_err(),
                "enrollment accepted unsafe bound capability {attribute}"
            );
            let created: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=$1)",
            )
            .bind(&new_login)
            .fetch_one(&mut admin)
            .await?;
            ensure!(!created, "refused enrollment created a login");
            let accepted = verify(&mut service, capability).await.is_ok();
            if accepted {
                sqlx::query(&format!("SET ROLE {target}"))
                    .execute(&mut service)
                    .await?;
                sqlx::query("RESET ROLE").execute(&mut service).await?;
            }
            sqlx::query(&format!("ALTER ROLE {target} NO{attribute}"))
                .execute(&mut admin)
                .await?;
            ensure!(
                !accepted,
                "{capability} startup accepted {attribute} on its selectable bound role"
            );
            let path: String = sqlx::query_scalar("SHOW search_path")
                .fetch_one(&mut service)
                .await?;
            ensure!(
                path == "public, pg_catalog",
                "failed audit did not restore caller search path"
            );
            verify(&mut service, capability).await?;
        }
        for owner in [
            &roles.catalog_owner,
            &roles.ingestion_owner,
            &roles.cache_owner,
        ] {
            sqlx::query(&format!(
                "GRANT SET ON PARAMETER session_replication_role TO {owner}"
            ))
            .execute(&mut admin)
            .await?;
            let accepted = verify(&mut service, capability).await.is_ok();
            ensure!(
                configure_roles(&mut admin, &roles).await.is_err(),
                "setup accepted privileged owner parameter access"
            );
            ensure!(
                authorize_login(&mut admin, &login, capability)
                    .await
                    .is_err(),
                "enrollment accepted privileged owner parameter access"
            );
            sqlx::query(&format!(
                "REVOKE SET ON PARAMETER session_replication_role FROM {owner}"
            ))
            .execute(&mut admin)
            .await?;
            ensure!(
                !accepted,
                "{capability} startup accepted privileged parameter access for a bound owner"
            );
            verify(&mut service, capability).await?;
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL dormant service capability proof"]
async fn startup_rejects_private_columns_hidden_by_noninheriting_membership() -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let roles = RoleSet::with_prefix(database.name());
    configure_roles(&mut admin, &roles).await?;
    sqlx::raw_sql("CREATE SCHEMA edda_private;CREATE TABLE edda_private.secret(value text);REVOKE ALL ON SCHEMA edda_private FROM PUBLIC").execute(&mut admin).await?;
    let secret: sqlx::postgres::types::Oid =
        sqlx::query_scalar("SELECT 'edda_private.secret'::pg_catalog.regclass::pg_catalog.oid")
            .fetch_one(&mut admin)
            .await?;
    for (capability, target) in [
        ("cache", &roles.cache_runtime),
        ("importer", &roles.importer_runtime),
    ] {
        let login = format!("{}_{}_svc", database.name(), capability);
        authorize_login(&mut admin, &login, capability).await?;
        // Direct minimum startup grants make the capability's hidden private
        // column the only difference. No raw/private data is used by this test.
        sqlx::raw_sql(&format!("GRANT {target} TO {login} WITH INHERIT FALSE, SET TRUE;GRANT USAGE ON SCHEMA edda_runtime TO {login};GRANT SELECT ON edda_runtime.role_binding TO {login}")).execute(&mut admin).await?;
        let functions = sqlx::query("SELECT n.nspname,p.proname,pg_catalog.pg_get_function_identity_arguments(p.oid) AS arguments FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace CROSS JOIN LATERAL pg_catalog.aclexplode(p.proacl) a JOIN pg_catalog.pg_roles r ON r.oid=a.grantee WHERE r.rolname=$1 AND a.privilege_type='EXECUTE'")
            .bind(target).fetch_all(&mut admin).await?;
        for function in functions {
            let schema: String = function.get("nspname");
            let name: String = function.get("proname");
            let arguments: String = function.get("arguments");
            sqlx::query(&format!("GRANT USAGE ON SCHEMA \"{schema}\" TO {login}"))
                .execute(&mut admin)
                .await?;
            sqlx::query(&format!(
                "GRANT EXECUTE ON FUNCTION \"{schema}\".\"{name}\"({arguments}) TO {login}"
            ))
            .execute(&mut admin)
            .await?;
        }
        let mut service = PgConnection::connect_with(&database.options().username(&login)).await?;
        verify(&mut service, capability).await?;
        sqlx::query(&format!(
            "GRANT SELECT(value) ON edda_private.secret TO {target}"
        ))
        .execute(&mut admin)
        .await?;
        let effective: bool = sqlx::query_scalar(
            "SELECT pg_catalog.has_column_privilege(current_user,$1,'value','SELECT')",
        )
        .bind(secret)
        .fetch_one(&mut service)
        .await?;
        ensure!(!effective, "private column was accidentally inherited");
        let accepted = verify(&mut service, capability).await.is_ok();
        if accepted {
            sqlx::query(&format!("SET ROLE {target}"))
                .execute(&mut service)
                .await?;
            let exposed: bool = sqlx::query_scalar(
                "SELECT pg_catalog.has_column_privilege(current_user,$1,'value','SELECT')",
            )
            .bind(secret)
            .fetch_one(&mut service)
            .await?;
            ensure!(
                exposed,
                "fixture did not expose the dormant grant after SET ROLE"
            );
            sqlx::query("RESET ROLE").execute(&mut service).await?;
        }
        sqlx::query(&format!(
            "REVOKE SELECT(value) ON edda_private.secret FROM {target}"
        ))
        .execute(&mut admin)
        .await?;
        ensure!(
            !accepted,
            "{capability} startup accepted a dormant private column grant"
        );
        verify(&mut service, capability).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL configured-profile PUBLIC grant preservation proof"]
async fn reconfiguration_rejects_existing_public_grants_without_silently_repairing_them()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let roles = RoleSet::with_prefix(database.name());
    configure_roles(&mut admin, &roles).await?;
    for (grant, revoke, check) in [
        (
            "GRANT SELECT(directory) ON edda_ingestion.source_access TO PUBLIC",
            "REVOKE SELECT(directory) ON edda_ingestion.source_access FROM PUBLIC",
            "SELECT pg_catalog.has_column_privilege($1,'edda_ingestion.source_access','directory','SELECT')",
        ),
        (
            "GRANT USAGE ON SCHEMA edda_ingestion TO PUBLIC",
            "REVOKE USAGE ON SCHEMA edda_ingestion FROM PUBLIC",
            "SELECT pg_catalog.has_schema_privilege($1,'edda_ingestion','USAGE')",
        ),
        (
            "GRANT EXECUTE ON FUNCTION edda_retention.replace_guards(bigint,bigint,text,integer,bigint[],text[]) TO PUBLIC",
            "REVOKE EXECUTE ON FUNCTION edda_retention.replace_guards(bigint,bigint,text,integer,bigint[],text[]) FROM PUBLIC",
            "SELECT pg_catalog.has_function_privilege($1,'edda_retention.replace_guards(bigint,bigint,text,integer,bigint[],text[])','EXECUTE')",
        ),
    ] {
        sqlx::query(grant).execute(&mut admin).await?;
        let accepted = configure_roles(&mut admin, &roles).await.is_ok();
        let preserved: bool = sqlx::query_scalar(check)
            .bind(&roles.public_reader)
            .fetch_one(&mut admin)
            .await?;
        sqlx::query(revoke).execute(&mut admin).await?;
        ensure!(
            !accepted && preserved,
            "reconfiguration silently repaired an existing PUBLIC capability"
        );
        configure_roles(&mut admin, &roles).await?;
    }
    Ok(())
}
