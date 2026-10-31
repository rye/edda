//! Rust operator CLI composition, with an owned local socket and no live names.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_runtime::{CommanderCapability, commander_operator::Command as CommanderCommand};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{fs, process::Output, time::Duration};

async fn enroll(
    cluster: &IsolatedPostgres,
    database: &edda_test_support::IsolatedDatabase,
    login: &str,
    profile: uuid::Uuid,
) -> Result<Output> {
    login_operation(cluster, database, login, profile, "authorize-login").await
}
async fn login_operation(
    cluster: &IsolatedPostgres,
    database: &edda_test_support::IsolatedDatabase,
    login: &str,
    profile: uuid::Uuid,
    operation: &str,
) -> Result<Output> {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_edda-catalog-cli"));
    command
        .env_clear()
        .env("PGHOST", cluster.socket_dir())
        .env("PGPORT", database.options().get_port().to_string())
        .env("PGUSER", database.options().get_username())
        .args([
            "--database",
            database.name(),
            "runtime",
            "commander",
            operation,
            "--login",
            login,
            "--capability",
            "interest",
            "--expected-profile-id",
            &profile.to_string(),
        ])
        .kill_on_drop(true);
    Ok(tokio::time::timeout(Duration::from_secs(8), command.output()).await??)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL Rust commander enrollment CLI acceptance"]
async fn rust_cli_enrolls_only_the_requested_private_scope_and_rejects_a_stale_profile()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    let profile_id = uuid::Uuid::new_v4();
    let file = cluster.root().join("profile.json");
    fs::write(
        &file,
        serde_json::to_vec(
            &json!({"profile_id":profile_id,"commander_id":"synthetic-cli","collector_id":"synthetic-cli","stream_id":"synthetic-cli-stream","max_history_records":100,"max_raw_bytes":1048576,"max_archive_bytes":2097152,"max_artifacts":100,"checkpoint":{"max_bytes":1048576,"max_material_items_per_category":32,"max_material_name_bytes":128,"max_exploration_systems":32,"max_exploration_bodies_per_system":32,"max_warning_codes":64}}),
        )?,
    )?;
    edda_runtime::commander_operator::execute(
        &mut db,
        CommanderCommand::Configure {
            profile_file: file,
            role_file: None,
        },
    )
    .await?;
    let login = format!("{}_interest_login", database.name());
    let first = enroll(&cluster, &database, &login, profile_id).await?;
    ensure!(first.status.success(), "Rust enrollment CLI failed");
    let value: Value = serde_json::from_slice(&first.stdout)?;
    ensure!(
        value["status"] == "commander_login_authorized"
            && value["capability"] == "interest"
            && value["login_created"] == true
            && value["connect_grants_changed"] == false
            && value["services_started"] == false
    );
    let audited = login_operation(&cluster, &database, &login, profile_id, "audit-login").await?;
    ensure!(
        audited.status.success(),
        "Rust read-only login audit CLI failed"
    );
    let audit: Value = serde_json::from_slice(&audited.stdout)?;
    ensure!(
        audit["status"] == "commander_login_audited"
            && audit["mutations_performed"] == false
            && audit["credentials_read"] == false
            && audit["services_started"] == false
    );
    let missing = format!("{}_absent_login", database.name());
    ensure!(
        !login_operation(&cluster, &database, &missing, profile_id, "audit-login")
            .await?
            .status
            .success()
    );
    let created: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=$1)")
            .bind(&missing)
            .fetch_one(&mut db)
            .await?;
    ensure!(!created, "audit CLI created a missing login");
    let mut interest = PgConnection::connect_with(&database.options().username(&login)).await?;
    edda_runtime::verify_commander_service(&mut interest, CommanderCapability::Interest).await?;
    ensure!(
        sqlx::query("SELECT * FROM edda_commander.active_context")
            .execute(&mut interest)
            .await
            .is_err()
    );
    // The lifecycle dispatcher must authorize before opening any operator
    // document or archive selected by an unprivileged command invocation.
    let private_path = cluster.root().join("PRIVATE_CLI_PATH_MUST_NOT_BE_OPENED");
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_edda-catalog-cli"));
    command
        .env_clear()
        .env("PGHOST", cluster.socket_dir())
        .env("PGPORT", database.options().get_port().to_string())
        .env("PGUSER", &login)
        .args([
            "--database",
            database.name(),
            "runtime",
            "commander",
            "lifecycle",
            "configure",
            "--archive-dir",
        ])
        .arg(&private_path)
        .arg("--limits-file")
        .arg(&private_path)
        .arg("--request-file")
        .arg(&private_path)
        .kill_on_drop(true);
    let refused = tokio::time::timeout(Duration::from_secs(8), command.output()).await??;
    ensure!(!refused.status.success() && refused.stdout.is_empty());
    let diagnostic = String::from_utf8(refused.stderr)?;
    ensure!(
        diagnostic.contains("requires current and session operator authority")
            && !diagnostic.contains("PRIVATE_CLI_PATH_MUST_NOT_BE_OPENED"),
        "lifecycle CLI observed operator paths before authorization"
    );
    for action in ["setup-abort-builds", "plan-abort", "abort"] {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_edda-catalog-cli"));
        command
            .env_clear()
            .env("PGHOST", cluster.socket_dir())
            .env("PGPORT", database.options().get_port().to_string())
            .env("PGUSER", &login)
            .args([
                "--database",
                database.name(),
                "runtime",
                "commander",
                "lifecycle",
                action,
                "--archive-dir",
            ])
            .arg(&private_path)
            .arg("--limits-file")
            .arg(&private_path)
            .kill_on_drop(true);
        if action == "plan-abort" {
            command
                .arg("--generation-id")
                .arg(uuid::Uuid::new_v4().to_string());
        }
        if action == "abort" {
            command.arg("--plan-file").arg(&private_path);
        }
        let refused = tokio::time::timeout(Duration::from_secs(8), command.output()).await??;
        let diagnostic = String::from_utf8(refused.stderr)?;
        ensure!(
            !refused.status.success()
                && refused.stdout.is_empty()
                && diagnostic.contains("requires current and session operator authority")
                && !diagnostic.contains("PRIVATE_CLI_PATH_MUST_NOT_BE_OPENED"),
            "new31 CLI observed private operator documents before authorization"
        );
    }
    for action in ["setup", "plan", "upgrade"] {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_edda-catalog-cli"));
        command
            .env_clear()
            .env("PGHOST", cluster.socket_dir())
            .env("PGPORT", database.options().get_port().to_string())
            .env("PGUSER", &login)
            .args([
                "--database",
                database.name(),
                "runtime",
                "commander",
                "parser",
                action,
                "--archive-dir",
            ])
            .arg(&private_path)
            .arg("--limits-file")
            .arg(&private_path)
            .kill_on_drop(true);
        if action == "plan" {
            command
                .arg("--generation-id")
                .arg(uuid::Uuid::new_v4().to_string());
        }
        if action == "upgrade" {
            command.arg("--plan-file").arg(&private_path);
        }
        let refused = tokio::time::timeout(Duration::from_secs(8), command.output()).await??;
        let diagnostic = String::from_utf8(refused.stderr)?;
        ensure!(
            !refused.status.success()
                && refused.stdout.is_empty()
                && diagnostic.contains("requires current and session operator authority")
                && !diagnostic.contains("PRIVATE_CLI_PATH_MUST_NOT_BE_OPENED"),
            "parser CLI opened operator documents before authorization"
        );
    }
    let second = enroll(&cluster, &database, &login, profile_id).await?;
    ensure!(second.status.success());
    let value: Value = serde_json::from_slice(&second.stdout)?;
    ensure!(value["login_created"] == false);
    let refused = format!("{}_stale_login", database.name());
    let stale = enroll(&cluster, &database, &refused, uuid::Uuid::new_v4()).await?;
    ensure!(!stale.status.success() && stale.stdout.is_empty());
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=$1)")
            .bind(refused)
            .fetch_one(&mut db)
            .await?;
    ensure!(!exists, "stale CLI request created a login");
    let diagnostic = String::from_utf8(stale.stderr)?;
    ensure!(
        diagnostic.contains("commander enrollment profile changed")
            && !diagnostic.contains("synthetic-cli-stream")
    );
    cluster.assert_storage_bound()?;
    Ok(())
}

async fn operator_command(
    cluster: &IsolatedPostgres,
    database: &edda_test_support::IsolatedDatabase,
    args: Vec<String>,
) -> Result<Value> {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_edda-catalog-cli"));
    command
        .env_clear()
        .env("PGHOST", cluster.socket_dir())
        .env("PGPORT", database.options().get_port().to_string())
        .env("PGUSER", database.options().get_username())
        .args(["--database", database.name(), "runtime", "commander"])
        .args(args)
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(8), command.output()).await??;
    ensure!(
        output.status.success(),
        "owned operator CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}
#[tokio::test]
#[ignore = "explicit owned actual CLI prepared authority and31 setup/plan/abort/retry acceptance"]
async fn rust_cli_aborts_an_empty_build_only_after_explicit_setup_and_reviewed_plan() -> Result<()>
{
    use std::{
        io::Write,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    };
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    let profile = cluster.root().join("profile.json");
    fs::write(
        &profile,
        serde_json::to_vec(
            &json!({"profile_id":uuid::Uuid::new_v4(),"commander_id":"cli-abort","collector_id":"cli-abort","stream_id":"cli-abort-stream","max_history_records":100,"max_raw_bytes":1048576,"max_archive_bytes":2097152,"max_artifacts":100,"checkpoint":{"max_bytes":1048576,"max_material_items_per_category":32,"max_material_name_bytes":128,"max_exploration_systems":32,"max_exploration_bodies_per_system":32,"max_warning_codes":64}}),
        )?,
    )?;
    edda_runtime::commander_operator::execute(
        &mut db,
        CommanderCommand::Configure {
            profile_file: profile,
            role_file: None,
        },
    )
    .await?;
    let root = cluster.root().join("raw");
    for path in [&root, &root.join("records"), &root.join("batches")] {
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    for (name, bytes) in [
        ("store.lock", &b""[..]),
        (
            "enrollment.json",
            &br#"{"collector_id":"cli-abort","stream_id":"cli-abort-stream"}"#[..],
        ),
    ] {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join(name))?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    let root_arg = root.to_string_lossy().to_string();
    operator_command(
        &cluster,
        &database,
        vec!["bootstrap".into(), "--archive-dir".into(), root_arg.clone()],
    )
    .await?;
    let active=operator_command(&cluster,&database,vec!["new-generation".into()]).await?["generation_id"].as_str().unwrap().to_owned();
    operator_command(
        &cluster,
        &database,
        vec![
            "rebuild".into(),
            "--archive-dir".into(),
            root_arg.clone(),
            "--generation-id".into(),
            active.clone(),
        ],
    )
    .await?;
    operator_command(
        &cluster,
        &database,
        vec!["activate".into(), "--generation-id".into(), active.clone()],
    )
    .await?;
    operator_command(
        &cluster,
        &database,
        vec![
            "prepare-api".into(),
            "--archive-dir".into(),
            root_arg.clone(),
        ],
    )
    .await?;
    let limits = cluster.root().join("limits.json");
    fs::write(
        &limits,
        br#"{"max_files":100,"max_records":100,"max_archive_bytes":2097152,"max_seconds":60}"#,
    )?;
    let args = |action: &str| {
        vec![
            "lifecycle".into(),
            action.into(),
            "--archive-dir".into(),
            root_arg.clone(),
            "--limits-file".into(),
            limits.to_string_lossy().to_string(),
        ]
    };
    operator_command(&cluster, &database, args("setup")).await?;
    let setup = operator_command(&cluster, &database, args("setup-abort-builds")).await?;
    ensure!(setup["aborted_generations"] == 0);
    let building=operator_command(&cluster,&database,vec!["new-generation".into()]).await?["generation_id"].as_str().unwrap().to_owned();
    let mut plan_args = args("plan-abort");
    plan_args.extend(["--generation-id".into(), building.clone()]);
    let plan = operator_command(&cluster, &database, plan_args).await?;
    ensure!(
        plan["candidates"][0]["generation_id"] == building
            && plan["candidates"][0]["checkpoint"].is_null()
    );
    let plan_file = cluster.root().join("reviewed-plan.json");
    fs::write(&plan_file, serde_json::to_vec(&plan)?)?;
    let mut abort_args = args("abort");
    abort_args.extend([
        "--plan-file".into(),
        plan_file.to_string_lossy().to_string(),
    ]);
    ensure!(operator_command(&cluster, &database, abort_args.clone()).await?["newly_aborted"] == 1);
    ensure!(operator_command(&cluster, &database, abort_args).await?["status"] == "coalesced");
    let state: String =
        sqlx::query_scalar("SELECT state FROM edda_commander.generation WHERE id=$1::text::uuid")
            .bind(&building)
            .fetch_one(&mut db)
            .await?;
    ensure!(state == "aborted");
    let current: String =
        sqlx::query_scalar("SELECT active_generation::text FROM edda_commander.progress")
            .fetch_one(&mut db)
            .await?;
    ensure!(current == active);
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM edda_commander.checkpoint WHERE generation_id=$1::text::uuid"
        )
        .bind(building)
        .fetch_one(&mut db)
        .await?
            == 0
    );
    let parser_args = |action: &str| {
        vec![
            "parser".into(),
            action.into(),
            "--archive-dir".into(),
            root_arg.clone(),
            "--limits-file".into(),
            limits.to_string_lossy().to_string(),
        ]
    };
    let ready = operator_command(&cluster, &database, parser_args("setup")).await?;
    ensure!(ready["default_parser_version"] == 1 && ready["authority"]["generation_id"] == active);
    let target = operator_command(
        &cluster,
        &database,
        vec![
            "new-generation".into(),
            "--parser-version".into(),
            "2".into(),
        ],
    )
    .await?["generation_id"]
        .as_str()
        .unwrap()
        .to_owned();
    operator_command(
        &cluster,
        &database,
        vec![
            "rebuild".into(),
            "--archive-dir".into(),
            root_arg.clone(),
            "--generation-id".into(),
            target.clone(),
        ],
    )
    .await?;
    let mut plan_args = parser_args("plan");
    plan_args.extend(["--generation-id".into(), target.clone()]);
    let plan = operator_command(&cluster, &database, plan_args).await?;
    ensure!(
        plan["previous_parser"] == 1
            && plan["target_parser"] == 2
            && plan["next"]["generation_id"] == target
    );
    let plan_file = cluster.root().join("reviewed-parser-plan.json");
    fs::write(&plan_file, serde_json::to_vec(&plan)?)?;
    let mut upgrade_args = parser_args("upgrade");
    upgrade_args.extend([
        "--plan-file".into(),
        plan_file.to_string_lossy().to_string(),
    ]);
    let upgraded = operator_command(&cluster, &database, upgrade_args.clone()).await?;
    ensure!(
        upgraded["authority"]["generation_id"] == target && upgraded["services_activated"] == false
    );
    ensure!(operator_command(&cluster, &database, upgrade_args).await?["coalesced"] == true);
    let parser:i32=sqlx::query_scalar("SELECT g.parser_version FROM edda_commander.generation g JOIN edda_commander.progress p ON p.active_generation=g.id").fetch_one(&mut db).await?;
    ensure!(parser == 2);
    cluster.assert_storage_bound()?;
    Ok(())
}
