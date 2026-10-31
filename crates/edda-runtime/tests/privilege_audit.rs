//! Existing direct/inherited column grants must not weaken a service profile.
#[allow(dead_code)]
#[path = "../../edda-cache/tests/support/mod.rs"]
mod fixture;
use anyhow::{Result, ensure};
use edda_runtime::{
    RoleSet, authorize_login, configure_roles, verify_cache_service, verify_importer_service,
};
use edda_test_support::TestDatabase;
use sqlx::{Connection, PgConnection};

async fn sql(admin: &mut PgConnection, statement: String) -> Result<()> {
    sqlx::raw_sql(&statement).execute(admin).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL effective direct/inherited/column grant proof"]
async fn enrollment_configuration_and_startup_refuse_stale_effective_grants() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = RoleSet::with_prefix(database.name());
    let cache_login = format!("{}_cache_login", database.name());
    let reader_login = format!("{}_reader_login", database.name());
    let importer_login = format!("{}_importer_login", database.name());
    let unrelated = format!("{}_unrelated", database.name());
    let mut cleanup = roles.names();
    cleanup.extend([
        cache_login.clone(),
        reader_login.clone(),
        importer_login.clone(),
        unrelated.clone(),
    ]);
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    edda_cache::configure(&mut admin, &fixture::policy(), None).await?;
    sql(&mut admin,"CREATE SCHEMA edda_private;CREATE TABLE edda_private.raw_secret(payload text);CREATE SCHEMA edda_commander;CREATE TABLE edda_commander.state_secret(payload text);REVOKE ALL ON SCHEMA edda_private,edda_commander FROM PUBLIC;".into()).await?;
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &cache_login, "cache").await?;
    authorize_login(&mut admin, &reader_login, "reader").await?;
    authorize_login(&mut admin, &importer_login, "importer").await?;
    let mut cache = PgConnection::connect_with(&database.options().username(&cache_login)).await?;
    let mut reader =
        PgConnection::connect_with(&database.options().username(&reader_login)).await?;
    let mut importer =
        PgConnection::connect_with(&database.options().username(&importer_login)).await?;
    verify_cache_service(&mut cache).await?;
    verify_importer_service(&mut importer).await?;
    ensure!(
        verify_importer_service(&mut cache).await.is_err(),
        "cache credential satisfied importer startup"
    );
    ensure!(
        verify_importer_service(&mut admin).await.is_err(),
        "operator credential satisfied importer startup"
    );
    sql(&mut admin, format!("CREATE ROLE {unrelated} NOLOGIN")).await?;
    for (capability, name, login) in [
        ("cache", &roles.cache_runtime, &cache_login),
        ("importer", &roles.importer_runtime, &importer_login),
    ] {
        sql(&mut admin, format!("ALTER ROLE {name} LOGIN")).await?;
        ensure!(
            configure_roles(&mut admin, &roles).await.is_err(),
            "configuration authorized an existing capability LOGIN"
        );
        ensure!(
            authorize_login(&mut admin, login, capability)
                .await
                .is_err(),
            "enrollment accepted a LOGIN capability"
        );
        let mut direct = PgConnection::connect_with(&database.options().username(name)).await?;
        let verified = if capability == "cache" {
            verify_cache_service(&mut direct).await
        } else {
            verify_importer_service(&mut direct).await
        };
        ensure!(
            verified.is_err(),
            "capability authenticated without distinct enrollment"
        );
        sql(&mut admin, format!("ALTER ROLE {name} NOLOGIN")).await?;
    }
    configure_roles(&mut admin, &roles).await?;
    verify_cache_service(&mut cache).await?;
    verify_importer_service(&mut importer).await?;

    // Column grants are effective even when the table-level test is false.
    sql(
        &mut admin,
        format!("GRANT SELECT(directory) ON edda_ingestion.source_access TO {cache_login}"),
    )
    .await?;
    let column_only: bool = sqlx::query_scalar("SELECT NOT pg_catalog.has_table_privilege(current_user,'edda_ingestion.source_access','SELECT') AND pg_catalog.has_any_column_privilege(current_user,'edda_ingestion.source_access','SELECT')").fetch_one(&mut cache).await?;
    ensure!(
        column_only,
        "test did not establish a column-only read grant"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted a direct source-path column read"
    );
    ensure!(
        authorize_login(&mut admin, &cache_login, "cache")
            .await
            .is_err(),
        "enrollment accepted a direct source-path column read"
    );
    sql(
        &mut admin,
        format!("REVOKE SELECT(directory) ON edda_ingestion.source_access FROM {cache_login}"),
    )
    .await?;
    verify_cache_service(&mut cache).await?;

    sql(
        &mut admin,
        format!(
            "GRANT SELECT ON edda_ingestion.source_access TO {}",
            roles.cache_runtime
        ),
    )
    .await?;
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "configuration accepted an unsafe existing capability read"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted an inherited source-path read"
    );
    ensure!(
        authorize_login(&mut admin, &cache_login, "cache")
            .await
            .is_err(),
        "enrollment accepted an inherited source-path read"
    );
    sql(
        &mut admin,
        format!(
            "REVOKE SELECT ON edda_ingestion.source_access FROM {}",
            roles.cache_runtime
        ),
    )
    .await?;
    verify_cache_service(&mut cache).await?;

    sql(
        &mut admin,
        format!(
            "GRANT SELECT ON edda_retention.guard_snapshot TO {}",
            roles.cache_runtime
        ),
    )
    .await?;
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "configuration accepted direct private retention reads"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted direct private retention reads"
    );
    sql(
        &mut admin,
        format!(
            "REVOKE SELECT ON edda_retention.guard_snapshot FROM {}",
            roles.cache_runtime
        ),
    )
    .await?;
    verify_cache_service(&mut cache).await?;

    sql(
        &mut admin,
        format!("GRANT UPDATE(x_ly) ON edda_catalog.system_positions TO {cache_login}"),
    )
    .await?;
    let column_write:bool=sqlx::query_scalar("SELECT NOT pg_catalog.has_table_privilege(current_user,'edda_catalog.system_positions','UPDATE') AND pg_catalog.has_any_column_privilege(current_user,'edda_catalog.system_positions','UPDATE')").fetch_one(&mut cache).await?;
    ensure!(
        column_write,
        "test did not establish a column-only permanent write"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted a coordinate column write"
    );
    ensure!(
        authorize_login(&mut admin, &cache_login, "cache")
            .await
            .is_err(),
        "enrollment accepted a coordinate column write"
    );
    sql(
        &mut admin,
        format!("REVOKE UPDATE(x_ly) ON edda_catalog.system_positions FROM {cache_login}"),
    )
    .await?;

    sql(
        &mut admin,
        format!(
            "GRANT UPDATE(config) ON edda_cache.policy TO {}",
            roles.cache_runtime
        ),
    )
    .await?;
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "configuration accepted a policy column write"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted a policy column write"
    );
    sql(
        &mut admin,
        format!(
            "REVOKE UPDATE(config) ON edda_cache.policy FROM {}",
            roles.cache_runtime
        ),
    )
    .await?;
    verify_cache_service(&mut cache).await?;

    // Detect dormant column grants independently of current schema USAGE.
    sql(
        &mut admin,
        format!("GRANT SELECT(manifest) ON edda_ingestion.source_reference TO {reader_login}"),
    )
    .await?;
    let dormant:bool=sqlx::query_scalar("SELECT NOT pg_catalog.has_schema_privilege(current_user,'edda_ingestion','USAGE') AND pg_catalog.has_any_column_privilege(current_user,c.oid,'SELECT') FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_ingestion' AND c.relname='source_reference'").fetch_one(&mut reader).await?;
    ensure!(
        dormant,
        "test did not establish a dormant private column grant"
    );
    ensure!(
        authorize_login(&mut admin, &reader_login, "reader")
            .await
            .is_err(),
        "reader enrollment accepted a dormant manifest read"
    );
    sql(&mut admin,format!("REVOKE SELECT(manifest) ON edda_ingestion.source_reference FROM {reader_login};GRANT SELECT(manifest) ON edda_ingestion.source_reference TO {}",roles.public_reader)).await?;
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "configuration accepted a dormant reader capability read"
    );
    ensure!(
        authorize_login(&mut admin, &reader_login, "reader")
            .await
            .is_err(),
        "reader enrollment accepted inherited dormant manifest read"
    );
    sql(
        &mut admin,
        format!(
            "REVOKE SELECT(manifest) ON edda_ingestion.source_reference FROM {}",
            roles.public_reader
        ),
    )
    .await?;
    authorize_login(&mut admin, &reader_login, "reader").await?;

    for relation in ["edda_private.raw_secret", "edda_commander.state_secret"] {
        sql(
            &mut admin,
            format!(
                "GRANT SELECT(payload) ON {relation} TO {}",
                roles.cache_runtime
            ),
        )
        .await?;
        ensure!(
            configure_roles(&mut admin, &roles).await.is_err(),
            "configuration accepted raw/commander private reads"
        );
        ensure!(
            verify_cache_service(&mut cache).await.is_err(),
            "startup accepted raw/commander private reads"
        );
        sql(
            &mut admin,
            format!(
                "REVOKE SELECT(payload) ON {relation} FROM {}",
                roles.cache_runtime
            ),
        )
        .await?;
    }
    sql(
        &mut admin,
        format!("GRANT SELECT(projection) ON edda_cache.interest TO {importer_login}"),
    )
    .await?;
    ensure!(
        authorize_login(&mut admin, &importer_login, "importer")
            .await
            .is_err(),
        "importer enrollment accepted dormant cache-private reads"
    );
    ensure!(
        verify_importer_service(&mut importer).await.is_err(),
        "importer startup accepted dormant cache-private reads"
    );
    sql(
        &mut admin,
        format!("REVOKE SELECT(projection) ON edda_cache.interest FROM {importer_login}"),
    )
    .await?;

    // Prove the extra option is a real delegation capability using this actual
    // service login, then roll back the test delegation before auditing it.
    sql(
        &mut admin,
        format!(
            "GRANT {} TO {cache_login} WITH ADMIN OPTION",
            roles.cache_runtime
        ),
    )
    .await?;
    let mut delegated = cache.begin().await?;
    let could_delegate = sqlx::query(&format!("GRANT {} TO {unrelated}", roles.cache_runtime))
        .execute(&mut *delegated)
        .await
        .is_ok();
    delegated.rollback().await?;
    ensure!(
        could_delegate,
        "ADMIN OPTION fixture did not permit actual role delegation"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted role ADMIN OPTION"
    );
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "configuration accepted delegating capability membership"
    );
    ensure!(
        authorize_login(&mut admin, &cache_login, "cache")
            .await
            .is_err(),
        "enrollment accepted role ADMIN OPTION"
    );
    sql(
        &mut admin,
        format!(
            "REVOKE ADMIN OPTION FOR {} FROM {cache_login}",
            roles.cache_runtime
        ),
    )
    .await?;
    verify_cache_service(&mut cache).await?;

    sql(
        &mut admin,
        format!("GRANT SELECT ON edda_cache.policy TO {cache_login} WITH GRANT OPTION"),
    )
    .await?;
    let mut delegated = cache.begin().await?;
    let could_delegate = sqlx::query(&format!(
        "GRANT SELECT(config) ON edda_cache.policy TO {unrelated}"
    ))
    .execute(&mut *delegated)
    .await
    .is_ok();
    delegated.rollback().await?;
    ensure!(
        could_delegate,
        "table grant-option fixture did not permit actual delegation"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted table grant option"
    );
    ensure!(
        authorize_login(&mut admin, &cache_login, "cache")
            .await
            .is_err(),
        "enrollment accepted table grant option"
    );
    sql(&mut admin,format!("REVOKE GRANT OPTION FOR SELECT ON edda_cache.policy FROM {cache_login};REVOKE SELECT ON edda_cache.policy FROM {cache_login}")).await?;
    verify_cache_service(&mut cache).await?;

    sql(&mut admin,format!("GRANT EXECUTE ON FUNCTION edda_cache.accept_interest(jsonb) TO {cache_login} WITH GRANT OPTION")).await?;
    let mut delegated = cache.begin().await?;
    let could_delegate = sqlx::query(&format!(
        "GRANT EXECUTE ON FUNCTION edda_cache.accept_interest(jsonb) TO {unrelated}"
    ))
    .execute(&mut *delegated)
    .await
    .is_ok();
    delegated.rollback().await?;
    ensure!(
        could_delegate,
        "function grant-option fixture did not permit actual delegation"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted function grant option"
    );
    sql(
        &mut admin,
        format!("REVOKE EXECUTE ON FUNCTION edda_cache.accept_interest(jsonb) FROM {cache_login}"),
    )
    .await?;
    sql(
        &mut admin,
        format!(
            "GRANT EXECUTE ON FUNCTION edda_cache.accept_interest(jsonb) TO {} WITH GRANT OPTION",
            roles.cache_runtime
        ),
    )
    .await?;
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "configuration accepted capability function grant option"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted capability function grant option"
    );
    sql(
        &mut admin,
        format!(
            "REVOKE GRANT OPTION FOR EXECUTE ON FUNCTION edda_cache.accept_interest(jsonb) FROM {}",
            roles.cache_runtime
        ),
    )
    .await?;
    verify_cache_service(&mut cache).await?;

    // A function outside the full allowlist is rejected, including operator-only
    // capabilities absent from the former three-function bypass check.
    sql(&mut admin,format!("GRANT EXECUTE ON FUNCTION edda_retention.prune_plan_history(integer,integer,boolean) TO {}",roles.cache_runtime)).await?;
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "configuration accepted an extra private function"
    );
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted an extra private function"
    );
    sql(&mut admin,format!("REVOKE EXECUTE ON FUNCTION edda_retention.prune_plan_history(integer,integer,boolean) FROM {}",roles.cache_runtime)).await?;
    sql(
        &mut admin,
        format!("GRANT {unrelated} TO {}", roles.cache_runtime),
    )
    .await?;
    ensure!(
        verify_cache_service(&mut cache).await.is_err(),
        "startup accepted an unrelated transitive membership"
    );
    ensure!(
        authorize_login(&mut admin, &cache_login, "cache")
            .await
            .is_err(),
        "enrollment accepted an unrelated transitive membership"
    );
    sql(
        &mut admin,
        format!("REVOKE {unrelated} FROM {}", roles.cache_runtime),
    )
    .await?;
    configure_roles(&mut admin, &roles).await?;
    verify_cache_service(&mut cache).await?;
    authorize_login(&mut admin, &cache_login, "cache").await?;
    Ok(())
}
