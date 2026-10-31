//! Scoped parameter grants must not undermine a service's trigger boundary.
use anyhow::{Context, Result, ensure};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_importer_service};
use edda_test_support::TestDatabase;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::time::Duration;

/// Parameter ACLs are cluster-wide, unlike this fixture's schema/table. Arm
/// exact REVOKEs before the first grant; panic cleanup never targets PUBLIC or
/// a role outside this program-generated database's registered role prefix.
struct ParameterCleanup {
    roles: Vec<String>,
    parameters: Vec<String>,
    armed: bool,
}
impl ParameterCleanup {
    fn new(database: &TestDatabase, roles: Vec<String>, parameters: Vec<String>) -> Result<Self> {
        ensure!(
            roles.len() <= 2
                && roles
                    .iter()
                    .all(|r| r.starts_with(&format!("{}_", database.name()))
                        && r.len() <= 63
                        && r.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')),
            "parameter cleanup requires unique test-owned roles"
        );
        ensure!(
            parameters.len() <= 4
                && parameters.iter().all(|p| [
                    "session_replication_role",
                    "application_name",
                    "work_mem"
                ]
                .contains(&p.as_str())
                    || (p.starts_with(&format!("{}.", database.name()))
                        && p.len() <= 128
                        && p.bytes().all(|b| b.is_ascii_lowercase()
                            || b.is_ascii_digit()
                            || b == b'_'
                            || b == b'.'))),
            "parameter cleanup is limited to explicit fixture parameters"
        );
        Ok(Self {
            roles,
            parameters,
            armed: true,
        })
    }
    async fn revoke(db: &mut PgConnection, roles: &[String], parameters: &[String]) -> Result<()> {
        for role in roles {
            for parameter in parameters {
                sqlx::raw_sql(&format!(
                    "REVOKE ALL PRIVILEGES ON PARAMETER \"{parameter}\" FROM \"{role}\""
                ))
                .execute(&mut *db)
                .await?;
            }
        }
        Ok(())
    }
    async fn finish(&mut self, db: &mut PgConnection) -> Result<()> {
        Self::revoke(db, &self.roles, &self.parameters).await?;
        self.armed = false;
        Ok(())
    }
}
impl Drop for ParameterCleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let roles = self.roles.clone();
        let parameters = self.parameters.clone();
        let cleaned = std::thread::spawn(move || -> Result<()> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(8), async {
                    let mut admin =
                        PgConnection::connect_with(&PgConnectOptions::new().database("postgres"))
                            .await?;
                    Self::revoke(&mut admin, &roles, &parameters).await
                })
                .await
                .context("test parameter ACL cleanup timed out")?
            })
        })
        .join();
        if !matches!(cleaned, Ok(Ok(()))) {
            eprintln!("Scoped test parameter ACL cleanup failed; inspect fixture diagnostics.");
        }
    }
}

async fn grant(db: &mut PgConnection, privilege: &str, parameter: &str, role: &str) -> Result<()> {
    sqlx::raw_sql(&format!(
        "GRANT {privilege} ON PARAMETER \"{parameter}\" TO \"{role}\""
    ))
    .execute(db)
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL unique-role parameter ACL, synthetic trigger bypass and reliable revoke proof"]
async fn parameter_grants_cannot_disable_trigger_or_expand_cluster_capabilities() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_importer_login", database.name());
    let schema = format!("{}_probe", database.name());
    let custom = format!("{}.pending", database.name());
    let mut names = roles.names();
    names.push(login.clone());
    database.register_role_cleanup(names)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &login, "importer").await?;
    let mut importer = PgConnection::connect_with(&database.options().username(&login)).await?;
    verify_importer_service(&mut importer).await?;
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema};CREATE TABLE {schema}.guarded(value integer);CREATE FUNCTION {schema}.reject_insert() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'synthetic trigger rejected insert';END $$;CREATE TRIGGER reject_insert BEFORE INSERT ON {schema}.guarded FOR EACH ROW EXECUTE FUNCTION {schema}.reject_insert();GRANT USAGE ON SCHEMA {schema} TO {login};GRANT INSERT ON {schema}.guarded TO {login};REVOKE ALL ON FUNCTION {schema}.reject_insert() FROM PUBLIC;")).execute(&mut admin).await?;
    let mut probe = importer.begin().await?;
    let rejected = sqlx::query(&format!("INSERT INTO {schema}.guarded VALUES(1)"))
        .execute(&mut *probe)
        .await
        .unwrap_err();
    probe.rollback().await?;
    ensure!(
        rejected
            .to_string()
            .contains("synthetic trigger rejected insert")
    );
    let mut cleanup = ParameterCleanup::new(
        &database,
        vec![login.clone(), roles.importer_runtime.clone()],
        vec![
            "session_replication_role".into(),
            "application_name".into(),
            "work_mem".into(),
            custom.clone(),
        ],
    )?;

    grant(&mut admin, "SET", "session_replication_role", &login).await?;
    let mut bypass = importer.begin().await?;
    sqlx::query("SET LOCAL session_replication_role=replica")
        .execute(&mut *bypass)
        .await?;
    sqlx::query(&format!("INSERT INTO {schema}.guarded VALUES(2)"))
        .execute(&mut *bypass)
        .await?;
    // Revoking the permission does not restore a connection's existing GUC.
    // Verify actual trigger mode as well as its now-clean privilege catalogue.
    ParameterCleanup::revoke(
        &mut admin,
        std::slice::from_ref(&login),
        &["session_replication_role".into()],
    )
    .await?;
    let permitted: bool = sqlx::query_scalar(
        "SELECT pg_catalog.has_parameter_privilege(current_user,'session_replication_role','SET')",
    )
    .fetch_one(&mut *bypass)
    .await?;
    ensure!(!permitted, "SET permission survived explicit revoke");
    let error = verify_importer_service(&mut bypass)
        .await
        .err()
        .context("replica session passed service verification after SET revoke")?;
    ensure!(
        error.to_string().contains("require origin trigger mode"),
        "replica-mode rejection was hidden by a different audit error: {error}"
    );
    bypass.rollback().await?;
    let rows: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {schema}.guarded"))
        .fetch_one(&mut admin)
        .await?;
    ensure!(
        rows == 0,
        "synthetic bypass transaction was not rolled back"
    );
    verify_importer_service(&mut importer).await?;
    grant(&mut admin, "SET", "session_replication_role", &login).await?;
    ensure!(
        verify_importer_service(&mut importer).await.is_err(),
        "origin session with dangerous SET grant passed audit"
    );
    ensure!(
        authorize_login(&mut admin, &login, "importer")
            .await
            .is_err(),
        "enrollment accepted dangerous SET grant"
    );
    ParameterCleanup::revoke(
        &mut admin,
        std::slice::from_ref(&login),
        &["session_replication_role".into()],
    )
    .await?;
    verify_importer_service(&mut importer).await?;

    grant(
        &mut admin,
        "SET",
        "session_replication_role",
        &roles.importer_runtime,
    )
    .await?;
    ensure!(
        verify_importer_service(&mut importer).await.is_err(),
        "inherited dangerous SET grant passed startup"
    );
    ensure!(
        configure_roles(&mut admin, &roles).await.is_err(),
        "configuration accepted capability parameter grant"
    );
    ParameterCleanup::revoke(
        &mut admin,
        std::slice::from_ref(&roles.importer_runtime),
        &["session_replication_role".into()],
    )
    .await?;

    // Ordinary USERSET defaults and a redundant nondelegating SET grant remain
    // valid. No ALTER SYSTEM command or live/global setting value is executed.
    grant(&mut admin, "SET", "application_name", &login).await?;
    verify_importer_service(&mut importer).await?;
    grant(&mut admin, "SET", "work_mem", &roles.importer_runtime).await?;
    verify_importer_service(&mut importer).await?;
    grant(&mut admin, "ALTER SYSTEM", "work_mem", &login).await?;
    ensure!(
        verify_importer_service(&mut importer).await.is_err(),
        "ALTER SYSTEM grant on USERSET parameter passed audit"
    );
    ParameterCleanup::revoke(
        &mut admin,
        std::slice::from_ref(&login),
        &["work_mem".into()],
    )
    .await?;
    grant(&mut admin, "SET", &custom, &login).await?;
    ensure!(
        verify_importer_service(&mut importer).await.is_err(),
        "unknown extension parameter grant passed audit"
    );
    cleanup.finish(&mut admin).await?;
    verify_importer_service(&mut importer).await?;
    // Exercise the panic/fallthrough cleanup route too, before TestDatabase
    // drops the global role. Only this unique role and exact parameter apply.
    let fallback = ParameterCleanup::new(
        &database,
        vec![login.clone()],
        vec!["session_replication_role".into()],
    )?;
    grant(&mut admin, "SET", "session_replication_role", &login).await?;
    drop(fallback);
    verify_importer_service(&mut importer).await?;
    let remains:i64=sqlx::query_scalar("SELECT count(*) FROM pg_catalog.pg_parameter_acl p CROSS JOIN LATERAL pg_catalog.aclexplode(p.paracl) a WHERE a.grantee IN (SELECT oid FROM pg_catalog.pg_roles WHERE rolname=ANY($1::text[]))").bind(vec![login,roles.importer_runtime]).fetch_one(&mut admin).await?;
    ensure!(remains == 0, "test parameter ACLs survived cleanup");
    Ok(())
}
