//! Credential checks include dormant column grants, not just table-wide writes.
mod support;
use anyhow::{Result, ensure};
use edda_test_support::TestDatabase;
use serde_json::json;
use sqlx::{Connection, PgConnection};
use support::{Client, TemporaryToken};

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL MCP reader column/private-grant refusal"]
async fn mcp_refuses_column_mutation_and_private_column_read_credentials() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_reader_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "reader").await?;
    let token = TemporaryToken::new("synthetic-reader-scope-credential")?;
    let mut normal = Client::start(&token.0, database.name(), &login, &[]).await?;
    ensure!(
        normal
            .call("get_system", json!({"system_address":"42"}))
            .await?["status"]
            == "not_found"
    );
    normal.close().await?;
    for (grant, revoke) in [
        (
            format!("GRANT UPDATE(x_ly) ON edda_catalog.system_positions TO {login}"),
            format!("REVOKE UPDATE(x_ly) ON edda_catalog.system_positions FROM {login}"),
        ),
        (
            format!("GRANT SELECT(directory) ON edda_ingestion.source_access TO {login}"),
            format!("REVOKE SELECT(directory) ON edda_ingestion.source_access FROM {login}"),
        ),
    ] {
        sqlx::query(&grant).execute(&mut admin).await?;
        let mut unsafe_client = Client::start(&token.0, database.name(), &login, &[]).await?;
        let response = unsafe_client
            .request(
                "tools/call",
                json!({"name":"get_system","arguments":{"system_address":"42"}}),
            )
            .await?;
        ensure!(
            response["isError"] == true,
            "MCP accepted an unsafe reader credential"
        );
        unsafe_client.close().await?;
        sqlx::query(&revoke).execute(&mut admin).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "disposable actual MCP startup rejects dormant SET ROLE mutation behind a NOINHERIT bridge"]
async fn mcp_refuses_dormant_mutation_reachable_through_noinherit() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_query", database.name());
    let bridge = format!("{}_dormant", database.name());
    let dangerous = format!("{}_hidden", database.name());
    let mut cleanup = roles.names();
    cleanup.extend([login.clone(), bridge.clone(), dangerous.clone()]);
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "reader").await?;
    sqlx::raw_sql(&format!("CREATE ROLE {bridge} NOLOGIN NOINHERIT;CREATE ROLE {dangerous} NOLOGIN;GRANT UPDATE(x_ly) ON edda_catalog.system_positions TO {dangerous};GRANT {dangerous} TO {bridge};GRANT {bridge} TO {login};")).execute(&mut admin).await?;
    let inherited: bool = sqlx::query_scalar(
        "SELECT pg_catalog.has_any_column_privilege($1,'edda_catalog.system_positions','UPDATE')",
    )
    .bind(&login)
    .fetch_one(&mut admin)
    .await?;
    ensure!(
        !inherited,
        "fixture failed to hide dormant mutation from current role"
    );
    let token = TemporaryToken::new("synthetic-dormant-reader-scope-credential")?;
    let mut client = Client::start(&token.0, database.name(), &login, &[]).await?;
    let response = client
        .request(
            "tools/call",
            json!({"name":"get_system","arguments":{"system_address":"42"}}),
        )
        .await?;
    ensure!(
        response["isError"] == true,
        "MCP accepted a dormant SET ROLE mutation capability behind NOINHERIT"
    );
    client.close().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "actual PostgreSQL dormant ancestor attributes, private/DDL/delegation/parameter grants and pinned metadata scope"]
async fn reader_audits_each_dormant_ancestor_without_changing_session_scope() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_query", database.name());
    let bridge = format!("{}_dormant", database.name());
    let parent = format!("{}_parent", database.name());
    let extra = format!("{}_delegate", database.name());
    let mut cleanup = roles.names();
    cleanup.extend([login.clone(), bridge.clone(), parent.clone(), extra.clone()]);
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "reader").await?;
    sqlx::raw_sql(&format!("CREATE ROLE {bridge} NOLOGIN NOINHERIT;CREATE ROLE {parent} NOLOGIN;CREATE ROLE {extra} NOLOGIN;GRANT {parent} TO {bridge};GRANT {bridge} TO {login};CREATE SEQUENCE edda_runtime.reader_scope_sequence;")).execute(&mut admin).await?;
    let mut reader = PgConnection::connect_with(&database.options().username(&login)).await?;
    sqlx::query("SET search_path=pg_temp,public")
        .execute(&mut reader)
        .await?;
    sqlx::query("CREATE TEMP TABLE pg_roles(rolname text,rolsuper boolean)")
        .execute(&mut reader)
        .await?;
    edda_catalog::reader_scope::verify_public_reader(&mut reader).await?;
    let before: String = sqlx::query_scalar("SHOW search_path")
        .fetch_one(&mut reader)
        .await?;
    for (grant, revoke) in [
        (
            format!("ALTER ROLE {parent} CREATEDB"),
            format!("ALTER ROLE {parent} NOCREATEDB"),
        ),
        (
            format!("ALTER ROLE {parent} CREATEROLE"),
            format!("ALTER ROLE {parent} NOCREATEROLE"),
        ),
        (
            format!("ALTER ROLE {parent} REPLICATION"),
            format!("ALTER ROLE {parent} NOREPLICATION"),
        ),
        (
            format!("ALTER ROLE {parent} BYPASSRLS"),
            format!("ALTER ROLE {parent} NOBYPASSRLS"),
        ),
        (
            format!("GRANT pg_signal_backend TO {parent}"),
            format!("REVOKE pg_signal_backend FROM {parent}"),
        ),
        (
            format!("GRANT SELECT(directory) ON edda_ingestion.source_access TO {parent}"),
            format!("REVOKE SELECT(directory) ON edda_ingestion.source_access FROM {parent}"),
        ),
        (
            format!("GRANT USAGE ON SCHEMA edda_runtime TO {parent}"),
            format!("REVOKE USAGE ON SCHEMA edda_runtime FROM {parent}"),
        ),
        (
            format!("GRANT UPDATE(x_ly) ON edda_catalog.system_positions TO {parent}"),
            format!("REVOKE UPDATE(x_ly) ON edda_catalog.system_positions FROM {parent}"),
        ),
        (
            format!("GRANT CREATE ON SCHEMA public TO {parent}"),
            format!("REVOKE CREATE ON SCHEMA public FROM {parent}"),
        ),
        (
            format!("GRANT CREATE ON DATABASE {} TO {parent}", database.name()),
            format!(
                "REVOKE CREATE ON DATABASE {} FROM {parent}",
                database.name()
            ),
        ),
        (
            format!("GRANT USAGE ON SEQUENCE edda_runtime.reader_scope_sequence TO {parent}"),
            format!("REVOKE USAGE ON SEQUENCE edda_runtime.reader_scope_sequence FROM {parent}"),
        ),
        (
            format!(
                "GRANT SELECT(canonical_name) ON edda_catalog.system_catalog TO {parent} WITH GRANT OPTION"
            ),
            format!("REVOKE SELECT(canonical_name) ON edda_catalog.system_catalog FROM {parent}"),
        ),
        (
            format!(
                "GRANT EXECUTE ON FUNCTION public.cube(double precision[]) TO {parent} WITH GRANT OPTION"
            ),
            format!("REVOKE EXECUTE ON FUNCTION public.cube(double precision[]) FROM {parent}"),
        ),
        (
            format!("GRANT EXECUTE ON FUNCTION edda_retention.guard_status() TO {parent}"),
            format!("REVOKE EXECUTE ON FUNCTION edda_retention.guard_status() FROM {parent}"),
        ),
        (
            format!("GRANT {extra} TO {parent} WITH ADMIN OPTION"),
            format!("REVOKE {extra} FROM {parent}"),
        ),
    ] {
        sqlx::query(&grant).execute(&mut admin).await?;
        ensure!(
            edda_catalog::reader_scope::verify_public_reader(&mut reader)
                .await
                .is_err(),
            "reader accepted dormant capability: {grant}"
        );
        let after: String = sqlx::query_scalar("SHOW search_path")
            .fetch_one(&mut reader)
            .await?;
        ensure!(
            before == after,
            "audit leaked transaction-local metadata settings"
        );
        sqlx::query(&revoke).execute(&mut admin).await?;
        edda_catalog::reader_scope::verify_public_reader(&mut reader).await?;
    }
    let parameters: bool = sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('pg_catalog.pg_parameter_acl') IS NOT NULL",
    )
    .fetch_one(&mut admin)
    .await?;
    if parameters {
        sqlx::query(&format!(
            "GRANT SET ON PARAMETER session_replication_role TO {parent}"
        ))
        .execute(&mut admin)
        .await?;
        ensure!(
            edda_catalog::reader_scope::verify_public_reader(&mut reader)
                .await
                .is_err(),
            "dormant protected parameter capability accepted"
        );
        sqlx::query(&format!(
            "REVOKE SET ON PARAMETER session_replication_role FROM {parent}"
        ))
        .execute(&mut admin)
        .await?;
    }
    // Session authority still matters after the connection selects a safe role.
    sqlx::query(&format!("SET ROLE {bridge}"))
        .execute(&mut reader)
        .await?;
    edda_catalog::reader_scope::verify_public_reader(&mut reader).await?;
    sqlx::query(&format!(
        "GRANT SELECT(directory) ON edda_ingestion.source_access TO {login}"
    ))
    .execute(&mut admin)
    .await?;
    ensure!(
        edda_catalog::reader_scope::verify_public_reader(&mut reader)
            .await
            .is_err(),
        "audit ignored privileged session_user while current_user was safe"
    );
    sqlx::query(&format!(
        "REVOKE SELECT(directory) ON edda_ingestion.source_access FROM {login}"
    ))
    .execute(&mut admin)
    .await?;
    sqlx::query("RESET ROLE").execute(&mut reader).await?;
    edda_catalog::reader_scope::verify_public_reader(&mut reader).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "actual MCP legacy public-only schema11 reader LOGIN and inherited LOGIN compatibility including cube search"]
async fn legacy_schema_reader_login_and_inherited_login_still_work() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let legacy = format!("{}_legacy", database.name());
    let child = format!("{}_child", database.name());
    database.register_role_cleanup(vec![legacy.clone(), child.clone()])?;
    let mut admin = database.connect().await?;
    for migration in [
        include_str!("../../../migrations/0001_sample_catalog.sql"),
        include_str!("../../../migrations/0003_catalog_integrity.sql"),
        include_str!("../../../migrations/0004_catalog_coverage_retention.sql"),
        include_str!("../../../migrations/0005_catalog_identity.sql"),
        include_str!("../../../migrations/0006_catalog_lookup_indexes.sql"),
        include_str!("../../../migrations/0007_source_projection_revision.sql"),
        include_str!("../../../migrations/0011_public_manifest_privacy.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&mut admin).await?;
    }
    let configure = include_str!("../../../crates/edda-catalog/src/configure_reader.sql")
        .replace("edda_material_reader", &legacy);
    sqlx::raw_sql(&configure).execute(&mut admin).await?;
    sqlx::raw_sql(&format!("CREATE ROLE {child} LOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {legacy} TO {child};")).execute(&mut admin).await?;
    let token = TemporaryToken::new("synthetic-legacy-reader-scope-credential")?;
    for login in [&legacy, &child] {
        let mut client = Client::start(&token.0, database.name(), login, &[]).await?;
        ensure!(
            client
                .call("get_system", json!({"system_address":"42"}))
                .await?["status"]
                == "not_found"
        );
        let result=client.call("search_bodies",json!({"material":"polonium","radius_ly":10,"center_ly":{"x":0,"y":0,"z":0},"request_hydration":false})).await?;
        ensure!(
            result["query_executed"] == true && result["results"] == json!([]),
            "legacy reader or ordinary cube functions were refused"
        );
        client.close().await?;
    }
    Ok(())
}
