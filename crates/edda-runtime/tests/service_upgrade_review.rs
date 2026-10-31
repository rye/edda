//! Actual older versioned schemas with an explicitly conservative bound profile.
//! This is not a reconstruction of an unavailable historical setup binary.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_bound_configuration};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};

const MIGRATIONS: &[(i32, &str)] = &[
    (
        1,
        include_str!("../../../migrations/0001_sample_catalog.sql"),
    ),
    (
        3,
        include_str!("../../../migrations/0003_catalog_integrity.sql"),
    ),
    (
        4,
        include_str!("../../../migrations/0004_catalog_coverage_retention.sql"),
    ),
    (
        5,
        include_str!("../../../migrations/0005_catalog_identity.sql"),
    ),
    (
        6,
        include_str!("../../../migrations/0006_catalog_lookup_indexes.sql"),
    ),
    (
        7,
        include_str!("../../../migrations/0007_source_projection_revision.sql"),
    ),
    (
        8,
        include_str!("../../../migrations/0008_public_ingestion.sql"),
    ),
    (
        9,
        include_str!("../../../migrations/0009_ingestion_interests.sql"),
    ),
    (
        10,
        include_str!("../../../migrations/0010_cache_policy.sql"),
    ),
    (
        11,
        include_str!("../../../migrations/0011_public_manifest_privacy.sql"),
    ),
    (
        12,
        include_str!("../../../migrations/0012_catalog_mutation_ports.sql"),
    ),
    (
        13,
        include_str!("../../../migrations/0013_ingestion_service_ports.sql"),
    ),
    (
        14,
        include_str!("../../../migrations/0014_cache_service_ports.sql"),
    ),
    (
        15,
        include_str!("../../../migrations/0015_runtime_role_binding.sql"),
    ),
    (
        16,
        include_str!("../../../migrations/0016_cache_interest_reconciliation.sql"),
    ),
    (
        17,
        include_str!("../../../migrations/0017_catalog_leased_import.sql"),
    ),
    (
        18,
        include_str!("../../../migrations/0018_ingestion_import_capabilities.sql"),
    ),
    (
        19,
        include_str!("../../../migrations/0019_cache_pending_generation.sql"),
    ),
];
const PUBLIC_READS: &str = "edda_catalog.system_catalog,edda_catalog.system_positions,edda_catalog.system_source,edda_catalog.source_artifact,edda_catalog.body_catalog,edda_catalog.body_observation,edda_catalog.body_material_observation,edda_read.latest_body_observation,edda_catalog.catalog_state,edda_catalog.source_system_coverage,edda_catalog.system_name_alias,edda_catalog.system_provider_alias,edda_catalog.system_identity_observation,edda_catalog.position_selection,edda_catalog.body_identity_observation,edda_catalog.body_provider_alias,edda_catalog.material_definition,edda_catalog.unresolved_material_observation,edda_read.active_system_identity_observation,edda_read.active_body_identity_observation,edda_catalog.source_projection_activation,edda_read.unresolved_public_summary";
// Fixed bounded ports available through19. Resource20 capabilities deliberately
// are not installed or granted; future unexpected funcs are never auto-allowed.
const CACHE: &[&str] = &[
    "edda_cache.accept_interest(jsonb)",
    "edda_cache.consume_rate(text)",
    "edda_cache.queue_demand_work(uuid,numeric)",
    "edda_cache.withdraw_demand_interests(text[])",
    "edda_cache.set_background_work(numeric[])",
    "edda_cache.refresh_protection()",
    "edda_cache.execute_saved_plan(uuid,bigint)",
    "edda_retention.plan_eviction(bigint[],text,integer,integer)",
    "edda_retention.guard_status()",
    "edda_ingestion.work_states(text[])",
];
const IMPORTER: &[&str] = &[
    "edda_catalog.begin_leased_import(text,bigint,text,text,text)",
    "edda_catalog.apply_leased_record(uuid,text,text)",
    "edda_catalog.finish_leased_import(uuid,text)",
    "edda_retention.invalidate_guards()",
    "edda_ingestion.work_key(text[],text)",
    "edda_ingestion.choose_source(text)",
    "edda_ingestion.refresh_work_interests()",
    "edda_ingestion.enqueue_interest(jsonb,text,integer,timestamp with time zone)",
    "edda_ingestion.withdraw_interests(text[])",
    "edda_ingestion.retain_interest_jobs(text,text[])",
    "edda_ingestion.work_states(text[])",
    "edda_ingestion.active_lease_systems()",
];
fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
async fn execute(db: &mut PgConnection, sql: &str) -> Result<()> {
    sqlx::raw_sql(sql).execute(db).await?;
    Ok(())
}
async fn functions(db: &mut PgConnection, role: &str, signatures: &[&str]) -> Result<()> {
    for signature in signatures {
        let installed: bool =
            sqlx::query_scalar("SELECT pg_catalog.to_regprocedure($1) IS NOT NULL")
                .bind(signature)
                .fetch_one(&mut *db)
                .await?;
        if installed {
            execute(
                db,
                &format!("GRANT EXECUTE ON FUNCTION {signature} TO {}", quote(role)),
            )
            .await?;
        }
    }
    Ok(())
}
async fn own(db: &mut PgConnection, schema: &str, owner: &str) -> Result<()> {
    let owner = quote(owner);
    execute(db, &format!("ALTER SCHEMA {schema} OWNER TO {owner}")).await?;
    let rows=sqlx::query("SELECT c.relname,c.relkind::text AS kind FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 AND c.relkind IN ('r','p','v','m','S','f') ORDER BY CASE WHEN c.relkind='S' THEN 1 ELSE 0 END,c.relname").bind(schema).fetch_all(&mut *db).await?;
    for row in rows {
        let kind = match row.get::<String, _>("kind").as_str() {
            "v" => "VIEW",
            "m" => "MATERIALIZED VIEW",
            "S" => "SEQUENCE",
            "f" => "FOREIGN TABLE",
            _ => "TABLE",
        };
        execute(
            db,
            &format!(
                "ALTER {kind} {schema}.{} OWNER TO {owner}",
                quote(&row.get::<String, _>("relname"))
            ),
        )
        .await?;
    }
    let rows=sqlx::query("SELECT p.proname,pg_catalog.pg_get_function_identity_arguments(p.oid) AS args FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname=$1 AND p.prokind='f'").bind(schema).fetch_all(&mut *db).await?;
    for row in rows {
        execute(
            db,
            &format!(
                "ALTER FUNCTION {schema}.{}({}) OWNER TO {owner}",
                quote(&row.get::<String, _>("proname")),
                row.get::<String, _>("args")
            ),
        )
        .await?;
    }
    execute(db,&format!("REVOKE ALL ON SCHEMA {schema} FROM PUBLIC;REVOKE ALL ON ALL TABLES IN SCHEMA {schema} FROM PUBLIC;REVOKE ALL ON ALL FUNCTIONS IN SCHEMA {schema} FROM PUBLIC")).await
}
struct Fixture {
    db: PgConnection,
    database: IsolatedDatabase,
    cluster: IsolatedPostgres,
    roles: RoleSet,
}
impl Fixture {
    async fn old(version: i32) -> Result<Self> {
        ensure!(matches!(version, 15 | 19));
        let cluster = IsolatedPostgres::start().await?;
        let database = cluster.create_database().await?;
        let mut db = database.connect().await?;
        execute(&mut db,"CREATE SCHEMA edda_catalog;CREATE TABLE edda_catalog.schema_migration(version integer PRIMARY KEY,sha256 text NOT NULL)").await?;
        for (n, sql) in MIGRATIONS.iter().filter(|(n, _)| *n <= version) {
            execute(&mut db, sql).await?;
            sqlx::query("INSERT INTO edda_catalog.schema_migration VALUES($1,$2)")
                .bind(n)
                .bind(format!("{:x}", Sha256::digest(sql.as_bytes())))
                .execute(&mut db)
                .await?;
        }
        let roles = RoleSet::with_prefix(database.name());
        for role in roles.names() {
            execute(&mut db,&format!("CREATE ROLE {} NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",quote(&role))).await?;
        }
        execute(&mut db, "REVOKE CREATE ON SCHEMA public FROM PUBLIC").await?;
        for (schema, owner) in [
            ("edda_catalog", &roles.catalog_owner),
            ("edda_read", &roles.catalog_owner),
            ("edda_retention", &roles.catalog_owner),
            ("edda_ingestion", &roles.ingestion_owner),
            ("edda_cache", &roles.cache_owner),
        ] {
            own(&mut db, schema, owner).await?;
        }
        for role in [
            &roles.public_reader,
            &roles.cache_owner,
            &roles.ingestion_owner,
            &roles.cache_runtime,
            &roles.importer_runtime,
        ] {
            execute(&mut db,&format!("GRANT USAGE ON SCHEMA edda_catalog,edda_read TO {};GRANT SELECT ON {PUBLIC_READS} TO {}",quote(role),quote(role))).await?;
        }
        let cache = quote(&roles.cache_runtime);
        let importer = quote(&roles.importer_runtime);
        execute(&mut db,&format!("GRANT USAGE ON SCHEMA edda_cache TO {cache};GRANT SELECT ON edda_cache.policy,edda_cache.interest,edda_cache.pin,edda_cache.demand,edda_cache.demand_key,edda_cache.demand_work TO {cache};GRANT INSERT ON edda_cache.demand,edda_cache.demand_key TO {cache};GRANT UPDATE(state,phase,checked_at,systems) ON edda_cache.demand TO {cache};GRANT USAGE ON SCHEMA edda_ingestion,edda_retention TO {cache},{importer};GRANT USAGE ON SCHEMA edda_runtime TO {cache},{importer};GRANT SELECT ON edda_runtime.role_binding TO {cache},{importer};GRANT SELECT ON edda_ingestion.source_reference,edda_ingestion.source_access,edda_ingestion.source_scope,edda_ingestion.work,edda_ingestion.attempt,edda_ingestion.work_interest TO {importer};GRANT INSERT ON edda_ingestion.source_reference,edda_ingestion.source_scope TO {importer};GRANT INSERT,UPDATE ON edda_ingestion.source_access,edda_ingestion.work,edda_ingestion.attempt TO {importer}")).await?;
        for (schema, role) in [
            ("edda_ingestion", &roles.catalog_owner),
            ("edda_ingestion", &roles.cache_owner),
            ("edda_retention", &roles.cache_owner),
            ("edda_retention", &roles.ingestion_owner),
        ] {
            execute(
                &mut db,
                &format!("GRANT USAGE ON SCHEMA {schema} TO {}", quote(role)),
            )
            .await?;
        }
        functions(&mut db, &roles.cache_runtime, CACHE).await?;
        functions(&mut db, &roles.importer_runtime, IMPORTER).await?;
        functions(
            &mut db,
            &roles.cache_owner,
            &[
                "edda_retention.replace_guards(bigint,bigint,text,integer,bigint[],text[])",
                "edda_retention.guard_status()",
                "edda_retention.execute_eviction(uuid,bigint)",
                "edda_retention.invalidate_guards()",
                "edda_ingestion.enqueue_interest(jsonb,text,integer,timestamp with time zone)",
                "edda_ingestion.withdraw_interests(text[])",
                "edda_ingestion.retain_interest_jobs(text,text[])",
                "edda_ingestion.work_states(text[])",
                "edda_ingestion.active_lease_systems()",
            ],
        )
        .await?;
        functions(
            &mut db,
            &roles.catalog_owner,
            &[
                "edda_ingestion.catalog_import_claim(text,bigint,text,text)",
                "edda_ingestion.catalog_import_commit(jsonb,jsonb)",
            ],
        )
        .await?;
        functions(
            &mut db,
            &roles.ingestion_owner,
            &[
                "edda_retention.invalidate_guards()",
                "edda_catalog.import_completion_ready(text,bigint,text,jsonb)",
            ],
        )
        .await?;
        sqlx::query(
            "INSERT INTO edda_runtime.role_binding(singleton,version,roles) VALUES(true,1,$1)",
        )
        .bind(serde_json::to_value(&roles)?)
        .execute(&mut db)
        .await?;
        Ok(Self {
            db,
            database,
            cluster,
            roles,
        })
    }
    async fn versions(&mut self) -> Result<Vec<i32>> {
        Ok(
            sqlx::query_scalar(
                "SELECT version FROM edda_catalog.schema_migration ORDER BY version",
            )
            .fetch_all(&mut self.db)
            .await?,
        )
    }
}

#[tokio::test]
#[ignore = "owned isolated migration19 bound-profile upgrade retains legacy reader LOGIN and installs required resource ports"]
async fn migration19_profile_upgrades_with_missing_new_ports_and_preserves_legacy_reader()
-> Result<()> {
    let mut f = Fixture::old(19).await?;
    ensure!(f.versions().await? == MIGRATIONS.iter().map(|(n, _)| *n).collect::<Vec<_>>());
    let absent:bool=sqlx::query_scalar("SELECT pg_catalog.to_regprocedure('edda_ingestion.resource_admission(bigint,bigint,bigint)') IS NULL").fetch_one(&mut f.db).await?;
    ensure!(absent);
    ensure!(
        verify_bound_configuration(&mut f.db, &f.roles)
            .await
            .is_err(),
        "strict startup unexpectedly accepted the incomplete current port set"
    );
    execute(
        &mut f.db,
        &format!("ALTER ROLE {} LOGIN", quote(&f.roles.public_reader)),
    )
    .await?;
    execute(&mut f.db,"INSERT INTO edda_catalog.system_catalog(system_address,canonical_name) VALUES(18446744073709551615,'Synthetic permanent identity')").await?;
    let before:Value=sqlx::query_scalar("SELECT pg_catalog.to_jsonb(t) FROM edda_catalog.system_catalog t WHERE system_address=18446744073709551615").fetch_one(&mut f.db).await?;
    let configured = configure_roles(&mut f.db, &f.roles).await?;
    ensure!(configured["status"] == "configured");
    let verified = verify_bound_configuration(&mut f.db, &f.roles).await?;
    ensure!(verified["reader_login"] == true);
    let after:Value=sqlx::query_scalar("SELECT pg_catalog.to_jsonb(t) FROM edda_catalog.system_catalog t WHERE system_address=18446744073709551615").fetch_one(&mut f.db).await?;
    ensure!(after == before, "upgrade rewrote permanent public identity");
    for (role, signature) in [
        (
            &f.roles.cache_runtime,
            "edda_ingestion.resource_admission(bigint,bigint,bigint)",
        ),
        (
            &f.roles.importer_runtime,
            "edda_ingestion.reserve_resources(bigint,integer)",
        ),
        (
            &f.roles.importer_runtime,
            "edda_catalog.begin_leased_import(text,bigint,text,text,text)",
        ),
    ] {
        let granted: bool =
            sqlx::query_scalar("SELECT pg_catalog.has_function_privilege($1,$2,'EXECUTE')")
                .bind(role)
                .bind(signature)
                .fetch_one(&mut f.db)
                .await?;
        ensure!(granted);
    }
    for capability in ["cache", "importer"] {
        let login = format!("{}_upgrade_{capability}", f.database.name());
        authorize_login(&mut f.db, &login, capability).await?;
        let mut service =
            PgConnection::connect_with(&f.database.options().username(&login)).await?;
        if capability == "cache" {
            edda_runtime::verify_cache_service(&mut service).await?;
        } else {
            edda_runtime::verify_importer_service(&mut service).await?;
        }
    }
    let mut reader =
        PgConnection::connect_with(&f.database.options().username(&f.roles.public_reader)).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut reader)
        .await?;
    ensure!(count == 1);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated migration15/19 missing-port allowlist NULL values cannot hide extra executable capabilities or trigger repair"]
async fn missing_allowlist_ports_never_mask_unexpected_functions_during_upgrade() -> Result<()> {
    for version in [15, 19] {
        let mut f = Fixture::old(version).await?;
        let before = f.versions().await?;
        let signature = "edda_retention.replace_guards(bigint,bigint,text,integer,bigint[],text[])";
        let unknown:Option<bool>=sqlx::query_scalar("SELECT NOT(pg_catalog.to_regprocedure($1)::pg_catalog.oid=ANY(ARRAY[pg_catalog.to_regprocedure('edda_ingestion.resource_admission(bigint,bigint,bigint)')::pg_catalog.oid,pg_catalog.to_regprocedure('edda_cache.accept_interest(jsonb)')::pg_catalog.oid]))").bind(signature).fetch_one(&mut f.db).await?;
        ensure!(
            unknown.is_none(),
            "fixture did not reach the old three-valued allowlist boundary"
        );
        execute(
            &mut f.db,
            &format!(
                "GRANT EXECUTE ON FUNCTION {signature} TO {}",
                quote(&f.roles.cache_runtime)
            ),
        )
        .await?;
        let result = configure_roles(&mut f.db, &f.roles).await;
        let refused = result
            .expect_err("missing allowed function masked an unexpected executable capability");
        ensure!(
            format!("{refused:#}").contains("outside its closed capability allowlist"),
            "upgrade was refused before reaching the intended closed-function audit"
        );
        ensure!(
            f.versions().await? == before,
            "refused upgrade installed migrations before checking old profile grants"
        );
        let preserved: bool =
            sqlx::query_scalar("SELECT pg_catalog.has_function_privilege($1,$2,'EXECUTE')")
                .bind(&f.roles.cache_runtime)
                .bind(signature)
                .fetch_one(&mut f.db)
                .await?;
        ensure!(
            preserved,
            "refused upgrade silently repaired an unexpected function grant"
        );
        execute(
            &mut f.db,
            &format!(
                "REVOKE EXECUTE ON FUNCTION {signature} FROM {}",
                quote(&f.roles.cache_runtime)
            ),
        )
        .await?;
        configure_roles(&mut f.db, &f.roles).await?;
        verify_bound_configuration(&mut f.db, &f.roles).await?;
        f.cluster.assert_storage_bound()?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "owned older-schema preflight still requires installed grants and refuses direct publication privileges without repair"]
async fn preflight_requires_installed_grants_and_refuses_direct_publication_without_repair()
-> Result<()> {
    let mut f = Fixture::old(19).await?;
    let before = f.versions().await?;
    execute(
        &mut f.db,
        &format!(
            "REVOKE EXECUTE ON FUNCTION edda_cache.consume_rate(text) FROM {}",
            quote(&f.roles.cache_runtime)
        ),
    )
    .await?;
    let error = configure_roles(&mut f.db, &f.roles)
        .await
        .expect_err("preflight ignored a missing grant on an already-installed required port");
    ensure!(format!("{error:#}").contains("lacks a required closed capability"));
    ensure!(f.versions().await? == before);
    let restored: bool = sqlx::query_scalar(
        "SELECT pg_catalog.has_function_privilege($1,'edda_cache.consume_rate(text)','EXECUTE')",
    )
    .bind(&f.roles.cache_runtime)
    .fetch_one(&mut f.db)
    .await?;
    ensure!(
        !restored,
        "preflight silently restored an existing missing grant"
    );
    execute(
        &mut f.db,
        &format!(
            "GRANT EXECUTE ON FUNCTION edda_cache.consume_rate(text) TO {}",
            quote(&f.roles.cache_runtime)
        ),
    )
    .await?;
    // Current publication authority is a closed leased port. An older install
    // retaining a direct column grant must undergo explicit operator repair;
    // this fixture does not claim all historical setup binaries used this grant.
    execute(
        &mut f.db,
        &format!(
            "GRANT INSERT(system_address) ON edda_catalog.system_catalog TO {}",
            quote(&f.roles.importer_runtime)
        ),
    )
    .await?;
    let error = configure_roles(&mut f.db, &f.roles)
        .await
        .expect_err("preflight accepted direct public column publication rights");
    ensure!(format!("{error:#}").contains("forbidden table/column mutation rights"));
    ensure!(f.versions().await? == before);
    let preserved:bool=sqlx::query_scalar("SELECT pg_catalog.has_column_privilege($1,'edda_catalog.system_catalog','system_address','INSERT')").bind(&f.roles.importer_runtime).fetch_one(&mut f.db).await?;
    ensure!(
        preserved,
        "preflight silently revoked incompatible old publication rights"
    );
    execute(
        &mut f.db,
        &format!(
            "REVOKE INSERT(system_address) ON edda_catalog.system_catalog FROM {}",
            quote(&f.roles.importer_runtime)
        ),
    )
    .await?;
    configure_roles(&mut f.db, &f.roles).await?;
    verify_bound_configuration(&mut f.db, &f.roles).await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned pre29 configured profile standalone migration owns only new renewal ports without broad grant repair"]
async fn bound_pre29_profile_migrates_new_operator_ports_without_breaking_service_audit()
-> Result<()> {
    let mut f = Fixture::old(19).await?;
    configure_roles(&mut f.db, &f.roles).await?;
    // Explicit fixture downgrade: preserve all real pre29 tables/functions and
    // ACLs, remove exactly29's additive objects and compiled checksum.
    execute(&mut f.db,"DROP FUNCTION edda_ingestion.reserve_renewable_resources(bigint,integer,integer,bigint),edda_ingestion.renew_resources(uuid,bigint,bigint);ALTER TABLE edda_ingestion.resource_reservation DROP CONSTRAINT bounded_resource_renewal,DROP COLUMN renewal_policy_revision,DROP COLUMN overall_deadline,DROP COLUMN renewal_ttl_seconds,DROP COLUMN renewal_observed_at,DROP COLUMN renewal_fence;DELETE FROM edda_catalog.schema_migration WHERE version=29").await?;
    let before:Vec<Value>=sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('oid',p.oid,'owner',p.proowner,'acl',p.proacl) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname IN('edda_catalog','edda_read','edda_retention','edda_ingestion','edda_cache') ORDER BY p.oid").fetch_all(&mut f.db).await?;
    verify_bound_configuration(&mut f.db, &f.roles).await?;
    ensure!(
        edda_ingestion::resource_reservations(&mut f.db).await?["reservations"]
            == serde_json::json!([]),
        "pre29 reservation recovery inventory required a new migration"
    );
    edda_runtime::migrate(&mut f.db).await?;
    let after:Vec<Value>=sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('oid',p.oid,'owner',p.proowner,'acl',p.proacl) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname IN('edda_catalog','edda_read','edda_retention','edda_ingestion','edda_cache') AND NOT(n.nspname='edda_ingestion' AND p.proname IN('reserve_renewable_resources','renew_resources')) ORDER BY p.oid").fetch_all(&mut f.db).await?;
    ensure!(
        after == before,
        "renewal migration altered existing function ownership or grants"
    );
    verify_bound_configuration(&mut f.db, &f.roles).await?;
    configure_roles(&mut f.db, &f.roles).await?;
    let owners:Vec<String>=sqlx::query_scalar("SELECT pg_catalog.pg_get_userbyid(p.proowner)::text FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='edda_ingestion' AND p.proname IN('reserve_renewable_resources','renew_resources')").fetch_all(&mut f.db).await?;
    ensure!(owners.len() == 2 && owners.iter().all(|owner| owner == &f.roles.ingestion_owner));
    f.cluster.assert_storage_bound()?;
    Ok(())
}
