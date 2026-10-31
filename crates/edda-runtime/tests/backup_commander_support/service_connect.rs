use super::*;
use edda_runtime::{
    CommanderCapability, authorize_commander_login,
    backup::{
        CommanderServiceConnect, ServiceConnectLogin, backup_with_commander_service_connect,
        backup_with_commander_service_connect_file,
    },
};
use edda_test_support::IsolatedDatabase;
#[path = "companion.rs"]
mod companion;

struct Fixture {
    cluster: IsolatedPostgres,
    database: IsolatedDatabase,
    db: PgConnection,
    profile: CommanderProfile,
    public: RoleSet,
    roles: CommanderRoles,
    archive: private::Archive,
    authorization: CommanderServiceConnect,
}
impl Fixture {
    async fn new() -> Result<Self> {
        let cluster = IsolatedPostgres::start().await?;
        let database = cluster.create_database().await?;
        let mut db = database.connect().await?;
        edda_runtime::migrate(&mut db).await?;
        let public = RoleSet::with_prefix(database.name());
        edda_runtime::configure_roles(&mut db, &public).await?;
        let profile = profile()?;
        let roles = CommanderRoles::with_prefix(database.name());
        edda_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
        let archive = raw_archive(cluster.root(), &profile, false)?;
        archive.legacy(&record(2,"{\"event\":\"Materials\",\"Raw\":[{\"Name\":\"polonium\",\"Count\":13}],\"Manufactured\":[],\"Encoded\":[]}\n",false))?;
        edda_commander::bootstrap_archive(&mut db, &archive.path, 60).await?;
        let generation = edda_commander::new_generation(&mut db, 1, 1).await?;
        edda_commander::replay_generation(&mut db, &archive.path, generation, 60).await?;
        edda_commander::activate_runtime_generation(&mut db, generation, None).await?;
        edda_commander::prepare_api(&mut db, &archive.path, 60).await?;
        sqlx::query(&format!(
            "REVOKE CONNECT ON DATABASE {} FROM PUBLIC",
            database.name()
        ))
        .execute(&mut db)
        .await?;
        let mut logins = Vec::new();
        for (suffix, capability) in [
            ("writer", CommanderCapability::Ingest),
            ("reader", CommanderCapability::Reader),
            ("interest", CommanderCapability::Interest),
        ] {
            let login = format!("{}_svc_{suffix}", database.name());
            authorize_commander_login(&mut db, &login, capability, profile.profile_id).await?;
            sqlx::query(&format!(
                "GRANT CONNECT ON DATABASE {} TO {login}",
                database.name()
            ))
            .execute(&mut db)
            .await?;
            let mut service =
                PgConnection::connect_with(&database.options().username(&login)).await?;
            edda_runtime::verify_commander_service(&mut service, capability).await?;
            service.close().await?;
            logins.push(ServiceConnectLogin { login, capability });
        }
        let authorization = CommanderServiceConnect {
            version: 1,
            profile_id: profile.profile_id,
            logins,
        };
        Ok(Self {
            cluster,
            database,
            db,
            profile,
            public,
            roles,
            archive,
            authorization,
        })
    }
    fn options(&self, label: &str) -> BackupOptions {
        BackupOptions {
            local: local(&self.cluster),
            archive_dir: self.archive.path.clone(),
            output_dir: self.cluster.root().join(label),
            limits: BackupLimits::default(),
        }
    }
    async fn metadata(&mut self) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('roles',(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(oid,rolname,rolsuper,rolcanlogin,rolinherit,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,rolconfig) ORDER BY oid) FROM pg_catalog.pg_roles WHERE rolname LIKE 'edda_%'),'members',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(m) ORDER BY roleid,member,grantor) FROM pg_catalog.pg_auth_members m),'settings',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(s) ORDER BY setdatabase,setrole) FROM pg_catalog.pg_db_role_setting s),'database',(SELECT pg_catalog.to_jsonb(d) FROM pg_catalog.pg_database d WHERE datname=pg_catalog.current_database()),'profile',edda_commander.configuration_status())").fetch_one(&mut self.db).await?)
    }
    async fn refused(
        &mut self,
        label: &str,
        authorization: &CommanderServiceConnect,
    ) -> Result<()> {
        let before = self.metadata().await?;
        let hashes = self.archive.hashes()?;
        let options = self.options(label);
        ensure!(
            backup_with_commander_service_connect(&mut self.db, &options, authorization)
                .await
                .is_err(),
            "unsafe service-CONNECT capture was admitted"
        );
        ensure!(
            !options.output_dir.exists()
                && self.metadata().await? == before
                && self.archive.hashes()? == hashes,
            "refused service capture changed source state or published a bundle"
        );
        Ok(())
    }
}

#[tokio::test]
#[ignore = "owned explicit service CONNECT capture and closed restore of a prepared commander authority"]
async fn explicit_connect_capture_preserves_source_and_never_restores_service_access() -> Result<()>
{
    let mut f = Fixture::new().await?;
    let before = f.metadata().await?;
    let context = edda_commander::read_runtime_context(&mut f.db, &f.profile.checkpoint)
        .await?
        .context("source checkpoint absent")?;
    let expected = edda_commander::encode_checkpoint(&context.projection, &f.profile.checkpoint)?;
    let hashes = f.archive.hashes()?;
    let default = f.options("default-refused");
    ensure!(
        backup(&mut f.db, &default).await.is_err() && !default.output_dir.exists(),
        "default backup silently allowed a service CONNECT ACL"
    );
    let options = f.options("authorized-bundle");
    let authorization_file = f.cluster.root().join("service-connect.json");
    private::private_write(&authorization_file, &serde_json::to_vec(&f.authorization)?)?;
    let report =
        backup_with_commander_service_connect_file(&mut f.db, &options, &authorization_file)
            .await?;
    ensure!(
        report["source_service_connect_excluded"] == 3
            && report["source_service_connect_restored"] == false
            && report["managed_object_ownership_and_acl_preserved"] == true
            && report["ownership_and_acl_preserved"] == false
    );
    ensure!(
        f.metadata().await? == before && f.archive.hashes()? == hashes,
        "capture changed source ACLs, roles or raw facts"
    );
    let manifest: Value =
        serde_json::from_slice(&fs::read(options.output_dir.join("manifest.json"))?)?;
    ensure!(
        manifest["format_version"] == 4
            && manifest["source_service_connect"] == serde_json::to_value(&f.authorization)?
    );
    let target = IsolatedPostgres::start().await?;
    let database = target.create_database().await?;
    let mut db = database.connect().await?;
    let restored = target.root().join("restored");
    let result = restore(
        &mut db,
        &RestoreOptions {
            local: local(&target),
            bundle_dir: options.output_dir,
            archive_dir: restored.clone(),
            limits: BackupLimits::default(),
        },
    )
    .await?;
    ensure!(
        result["status"] == "restored_commander_quarantined"
            && result["activated"] == false
            && result["service_connect_open"] == false
            && result["source_service_connect_restored"] == false
            && result["source_service_connect_excluded"] == 3
            && restored.join(".restore-incomplete").exists()
    );
    let actual = edda_commander::read_runtime_context(&mut db, &f.profile.checkpoint)
        .await?
        .context("restored checkpoint absent")?;
    ensure!(
        edda_commander::encode_checkpoint(&actual.projection, &f.profile.checkpoint)? == expected
    );
    let restored_archive = private::Archive {
        path: restored,
        collector: f.profile.collector_id.as_str().into(),
        stream: f.profile.stream_id.clone(),
    };
    ensure!(restored_archive.hashes()? == hashes);
    for login in &f.authorization.logins {
        let copied: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=$1)")
                .bind(&login.login)
                .fetch_one(&mut db)
                .await?;
        ensure!(!copied, "restore created a source service login");
    }
    for name in f
        .public
        .names()
        .into_iter()
        .chain(f.roles.names().map(str::to_owned))
    {
        let closed:bool=sqlx::query_scalar("SELECT NOT rolcanlogin AND NOT pg_catalog.has_database_privilege(rolname,pg_catalog.current_database(),'CONNECT') FROM pg_catalog.pg_roles WHERE rolname=$1")
            .bind(name).fetch_one(&mut db).await?;
        ensure!(closed, "restored capability gained LOGIN or CONNECT");
    }
    target.assert_storage_bound()?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned service CONNECT exceptions reject wrong scope, omissions, delegated grants and object/default ACL widening"]
async fn service_connect_exceptions_are_not_a_general_role_or_acl_allowlist() -> Result<()> {
    let mut f = Fixture::new().await?;
    let authorization = f.authorization.clone();
    let mut wrong = authorization.clone();
    wrong.profile_id = uuid::Uuid::new_v4();
    f.refused("stale-profile", &wrong).await?;
    let mut wrong = authorization.clone();
    wrong.logins[1].capability = CommanderCapability::Interest;
    f.refused("wrong-scope", &wrong).await?;
    let mut omitted = authorization.clone();
    omitted.logins.pop();
    f.refused("unlisted-login", &omitted).await?;
    let mut duplicate = authorization.clone();
    duplicate.logins.push(duplicate.logins[0].clone());
    f.refused("duplicate-login", &duplicate).await?;
    let reader = authorization.logins[1].login.clone();
    sqlx::query(&format!(
        "REVOKE CONNECT ON DATABASE {} FROM {reader}",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    f.refused("missing-explicit-connect", &authorization)
        .await?;
    sqlx::query(&format!(
        "GRANT CONNECT ON DATABASE {} TO {reader}",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    for (index, privilege) in ["TEMPORARY", "CREATE"].into_iter().enumerate() {
        sqlx::query(&format!(
            "GRANT {privilege} ON DATABASE {} TO {reader}",
            f.database.name()
        ))
        .execute(&mut f.db)
        .await?;
        f.refused(&format!("database-privilege-{index}"), &authorization)
            .await?;
        sqlx::query(&format!(
            "REVOKE {privilege} ON DATABASE {} FROM {reader}",
            f.database.name()
        ))
        .execute(&mut f.db)
        .await?;
    }
    sqlx::query(&format!(
        "GRANT CONNECT ON DATABASE {} TO {reader} WITH GRANT OPTION",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    f.refused("delegating-connect", &authorization).await?;
    sqlx::query(&format!(
        "REVOKE GRANT OPTION FOR CONNECT ON DATABASE {} FROM {reader}",
        f.database.name()
    ))
    .execute(&mut f.db)
    .await?;
    sqlx::query(&format!(
        "GRANT SELECT ON edda_commander.active_context TO {reader}"
    ))
    .execute(&mut f.db)
    .await?;
    f.refused("direct-object-acl", &authorization).await?;
    sqlx::query(&format!(
        "REVOKE SELECT ON edda_commander.active_context FROM {reader}"
    ))
    .execute(&mut f.db)
    .await?;
    sqlx::query(&format!(
        "ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT SELECT ON TABLES TO {reader}"
    ))
    .execute(&mut f.db)
    .await?;
    f.refused("default-object-acl", &authorization).await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned format4 authorization metadata refuses downgrades, missing metadata, role aliases and stale profiles before restore publication"]
async fn format4_capture_authorization_is_required_and_bound_to_the_snapshot() -> Result<()> {
    let mut f = Fixture::new().await?;
    let options = f.options("format4-bundle");
    backup_with_commander_service_connect(&mut f.db, &options, &f.authorization).await?;
    let manifest_path = options.output_dir.join("manifest.json");
    let original = fs::read(&manifest_path)?;
    let manifest: Value = serde_json::from_slice(&original)?;
    let target = IsolatedPostgres::start().await?;
    for case in 0..5 {
        let mut changed = manifest.clone();
        match case {
            0 => changed["format_version"] = serde_json::json!(3),
            1 => {
                changed
                    .as_object_mut()
                    .unwrap()
                    .remove("source_service_connect");
            }
            2 => {
                changed["source_service_connect"]["profile_id"] =
                    serde_json::json!(uuid::Uuid::new_v4())
            }
            3 => {
                changed["source_service_connect"]["logins"][0]["login"] =
                    serde_json::json!(f.public.public_reader)
            }
            4 => changed["source_service_connect"]["logins"] = serde_json::json!([]),
            _ => unreachable!(),
        }
        private::private_write(&manifest_path, &serde_json::to_vec(&changed)?)?;
        let database = target.create_database().await?;
        let mut db = database.connect().await?;
        let path = target.root().join(format!("refused-format-{case}"));
        ensure!(
            restore(
                &mut db,
                &RestoreOptions {
                    local: local(&target),
                    bundle_dir: options.output_dir.clone(),
                    archive_dir: path.clone(),
                    limits: BackupLimits::default()
                }
            )
            .await
            .is_err()
        );
        ensure!(
            !path.exists(),
            "invalid service authorization published restored raw files"
        );
        let schema: bool =
            sqlx::query_scalar("SELECT pg_catalog.to_regnamespace('edda_commander') IS NOT NULL")
                .fetch_one(&mut db)
                .await?;
        ensure!(
            !schema,
            "invalid service authorization imported a commander schema"
        );
    }
    private::private_write(&manifest_path, &original)?;
    target.assert_storage_bound()?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

async fn cli(
    cluster: &IsolatedPostgres,
    database: &IsolatedDatabase,
    archive: &Path,
    user: &str,
    document: &Path,
    output: &Path,
) -> Result<std::process::Output> {
    let binary = private::binary("edda-catalog-cli").await?;
    let mut command = tokio::process::Command::new(binary);
    command
        .env_clear()
        .env("PGHOST", cluster.socket_dir())
        .env("PGPORT", database.options().get_port().to_string())
        .env("PGUSER", user)
        .env("PGPASSFILE", "/dev/null")
        .env("PGSERVICEFILE", "/dev/null")
        .args([
            "--database",
            database.name(),
            "runtime",
            "backup",
            "--pg-bin-dir",
        ])
        .arg(cluster.bin_dir())
        .arg("--pg-socket-dir")
        .arg(cluster.socket_dir())
        .arg("--same-host-untunneled-unix-socket")
        .arg("--archive-dir")
        .arg(archive)
        .arg("--output-dir")
        .arg(output)
        .arg("--commander-service-connect-file")
        .arg(document)
        .kill_on_drop(true);
    Ok(tokio::time::timeout(std::time::Duration::from_secs(30), command.output()).await??)
}

#[tokio::test]
#[ignore = "owned actual backup CLI authorization/format4 proof; build edda-catalog-cli first"]
async fn actual_backup_cli_audits_operator_before_documents_and_captures_only_explicit_services()
-> Result<()> {
    let mut f = Fixture::new().await?;
    let nonexistent = f
        .cluster
        .root()
        .join("PRIVATE_OPERATOR_DOCUMENT_MUST_NOT_BE_OPENED");
    let forbidden = cli(
        &f.cluster,
        &f.database,
        &f.archive.path,
        &f.authorization.logins[1].login,
        &nonexistent,
        &f.cluster.root().join("unprivileged-output"),
    )
    .await?;
    let error = String::from_utf8_lossy(&forbidden.stderr);
    ensure!(
        !forbidden.status.success()
            && error.contains("operator authority")
            && !error.contains("PRIVATE_OPERATOR_DOCUMENT_MUST_NOT_BE_OPENED"),
        "backup CLI opened an operator document before authorization"
    );
    let document = f.cluster.root().join("cli-service-connect.json");
    private::private_write(&document, &serde_json::to_vec(&f.authorization)?)?;
    let before = f.metadata().await?;
    let output = f.cluster.root().join("cli-bundle");
    let operator = f.database.options().get_username().to_owned();
    f.db.close().await?;
    // All fixture/admin connections must be gone before the real CLI's quiesced capture.
    let result = cli(
        &f.cluster,
        &f.database,
        &f.archive.path,
        &operator,
        &document,
        &output,
    )
    .await?;
    ensure!(
        result.status.success(),
        "explicit service-CONNECT backup CLI failed"
    );
    let report: Value = serde_json::from_slice(&result.stdout)?;
    ensure!(report["source_service_connect_excluded"] == 3 && report["activated"] == false);
    f.db = f.database.connect().await?;
    ensure!(
        f.metadata().await? == before,
        "backup CLI changed source enrollment or database ACLs"
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}
