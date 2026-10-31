use super::{LocalTools, files};
use anyhow::{Context, Result, ensure};
use sqlx::{Connection, PgConnection, Row, postgres::PgConnectOptions};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct Endpoint {
    pub database: String,
    pub operator: String,
    pub system: String,
    pub major: u32,
    pub port: u16,
    pub socket: PathBuf,
    pub bin: PathBuf,
    pub data_dir: PathBuf,
}
pub(super) fn name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}
pub(super) fn quote(value: &str) -> Result<String> {
    ensure!(name(value), "unsupported bounded PostgreSQL identifier");
    Ok(format!("\"{value}\""))
}
impl Endpoint {
    pub async fn read(db: &mut PgConnection, local: &LocalTools) -> Result<Self> {
        let mut tx = super::metadata_scope(db).await?;
        let result = Self::read_inner(&mut tx, local).await;
        match result {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }
    async fn read_inner(db: &mut PgConnection, local: &LocalTools) -> Result<Self> {
        ensure!(
            local.same_host_untunneled_unix_socket,
            "backup requires explicit local untunneled socket attestation"
        );
        let socket = std::fs::canonicalize(&local.socket_dir)?;
        let bin = std::fs::canonicalize(&local.bin_dir)?;
        ensure!(
            socket.is_dir() && bin.is_dir(),
            "local PostgreSQL socket and tool directories required"
        );
        let row=sqlx::query("SELECT pg_catalog.inet_server_addr() IS NULL AS local,pg_catalog.current_database() AS database,session_user::text AS operator,current_user::text AS effective,(SELECT system_identifier::text FROM pg_catalog.pg_control_system()) AS system,pg_catalog.current_setting('server_version_num')::integer AS version,pg_catalog.current_setting('port')::integer AS port,pg_catalog.current_setting('unix_socket_directories') AS sockets,pg_catalog.current_setting('data_directory') AS data_directory").fetch_one(&mut *db).await?;
        ensure!(
            row.get::<bool, _>("local")
                && row.get::<String, _>("operator") == row.get::<String, _>("effective"),
            "backup requires direct local operator session"
        );
        let database: String = row.get("database");
        let operator: String = row.get("operator");
        let system: String = row.get("system");
        ensure!(
            name(&database)
                && (database.starts_with("edda_") || database.starts_with("edda-"))
                && name(&operator),
            "backup requires dedicated Edda database and bounded operator identity"
        );
        ensure!(
            system.len() <= 20 && system.bytes().all(|b| b.is_ascii_digit()),
            "invalid PostgreSQL cluster identity"
        );
        ensure!(
            row.get::<String, _>("sockets")
                .split(',')
                .filter_map(|p| std::fs::canonicalize(p.trim()).ok())
                .any(|p| p == socket),
            "socket path is not a configured PostgreSQL endpoint"
        );
        for tool in ["pg_dump", "pg_restore"] {
            let path = std::fs::canonicalize(bin.join(tool))?;
            ensure!(
                path.parent() == Some(bin.as_path()) && path.is_file(),
                "PostgreSQL tool must be a resolved sibling executable"
            );
        }
        let endpoint = Self {
            database,
            operator,
            system,
            major: (row.get::<i32, _>("version") as u32) / 10000,
            port: u16::try_from(row.get::<i32, _>("port"))?,
            socket,
            bin,
            data_dir: std::fs::canonicalize(row.get::<String, _>("data_directory"))?,
        };
        let options = PgConnectOptions::new_without_pgpass();
        ensure!(
            options.get_options().is_none_or(|v| v.trim().is_empty()),
            "backup refuses inherited PostgreSQL startup options"
        );
        let options = options
            .host(endpoint.socket.to_str().context("non-UTF8 socket path")?)
            .socket(&endpoint.socket)
            .port(endpoint.port)
            .username(&endpoint.operator)
            .password("")
            .database(&endpoint.database)
            .ssl_mode(sqlx::postgres::PgSslMode::Disable);
        let options = options.options([("search_path", "pg_catalog,pg_temp")]);
        let mut check =
            tokio::time::timeout(Duration::from_secs(3), PgConnection::connect_with(&options))
                .await
                .context("local backup endpoint check timed out")??;
        let actual: String = sqlx::query_scalar(
            "SELECT system_identifier::text FROM pg_catalog.pg_control_system()",
        )
        .fetch_one(&mut check)
        .await?;
        ensure!(
            actual == endpoint.system,
            "local tool endpoint is not the connected PostgreSQL cluster"
        );
        check.close().await?;
        Ok(endpoint)
    }
    pub fn command(&self, tool: &str) -> Result<Command> {
        ensure!(
            ["pg_dump", "pg_restore"].contains(&tool),
            "unsupported backup tool"
        );
        let mut command = Command::new(self.bin.join(tool));
        command
            .env_clear()
            .env("PGHOST", &self.socket)
            .env("PGPORT", self.port.to_string())
            .env("PGUSER", &self.operator)
            .env("PGDATABASE", &self.database)
            .env("PGCONNECT_TIMEOUT", "2")
            .env("PGPASSFILE", "/dev/null")
            .env("PGSERVICEFILE", "/dev/null")
            .env("PGSSLMODE", "disable")
            .env("PGGSSENCMODE", "disable")
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .env(
                "PGOPTIONS",
                "-c search_path=pg_catalog,pg_temp -c statement_timeout=30000 -c lock_timeout=2000",
            );
        command.stdin(Stdio::null());
        Ok(command)
    }
}

/// Every subprocess is our direct child. No shell, service stop, prompt or
/// unbounded captured diagnostic buffer is involved.
pub(super) async fn run(
    mut command: Command,
    stdout: &Path,
    stderr: &Path,
    max_output: u64,
    seconds: u64,
) -> Result<()> {
    let output = files::private_file(stdout)?;
    let errors = files::private_file(stderr)?;
    command
        .stdout(Stdio::from(output.try_clone()?))
        .stderr(Stdio::from(errors.try_clone()?));
    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(true);
    let mut child = command.spawn().context("start PostgreSQL backup tool")?;
    let started = Instant::now();
    loop {
        if output.metadata()?.len() > max_output
            || errors.metadata()?.len() > 65536
            || started.elapsed() > Duration::from_secs(seconds)
        {
            let _ = child.kill().await;
            anyhow::bail!("PostgreSQL backup tool exceeded bounded output or deadline");
        }
        if let Some(status) = child.try_wait()? {
            ensure!(
                output.metadata()?.len() <= max_output && errors.metadata()?.len() <= 65536,
                "PostgreSQL backup tool exceeded bounded final output"
            );
            ensure!(
                status.success(),
                "PostgreSQL backup tool failed; private diagnostic text withheld"
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    output.sync_all()?;
    errors.sync_all()?;
    Ok(())
}
pub(super) async fn versions(endpoint: &Endpoint, root: &Path) -> Result<()> {
    for tool in ["pg_dump", "pg_restore"] {
        let mut command = endpoint.command(tool)?;
        command.arg("--version");
        let output = root.join(format!("{tool}.version"));
        let error = root.join(format!("{tool}.version.err"));
        run(command, &output, &error, 4096, 5)
            .await
            .context("PostgreSQL tool version check failed")?;
        let text = std::fs::read_to_string(&output)?;
        let version = text
            .split_whitespace()
            .nth(2)
            .and_then(|v| v.split('.').next())
            .and_then(|v| v.parse::<u32>().ok());
        ensure!(
            version == Some(endpoint.major),
            "PostgreSQL backup tools and server must have matching major versions"
        );
    }
    Ok(())
}
pub(super) async fn restore_list(endpoint: &Endpoint, dump: &Path, root: &Path) -> Result<PathBuf> {
    let mut command = endpoint.command("pg_restore")?;
    command.arg("--list").arg("--no-password").arg(dump);
    let output = root.join("toc.original");
    let errors = root.join("toc.err");
    run(command, &output, &errors, 8 * 1024 * 1024, 10).await?;
    let text = std::fs::read_to_string(output)?;
    let mut filtered = String::new();
    for line in text.lines() {
        let database_entry = line
            .split_once(';')
            .and_then(|(_, rest)| {
                let (_, rest) = rest.trim_start().split_once(char::is_whitespace)?;
                let (_, rest) = rest.trim_start().split_once(char::is_whitespace)?;
                Some(rest.trim_start())
            })
            .is_some_and(|entry| {
                [
                    "DATABASE ",
                    "DATABASE PROPERTIES ",
                    "ACL - DATABASE ",
                    "COMMENT - DATABASE ",
                    "SECURITY LABEL - DATABASE ",
                ]
                .iter()
                .any(|prefix| entry.trim_start().starts_with(prefix))
            });
        if !database_entry {
            filtered.push_str(line);
            filtered.push('\n');
        }
    }
    use std::io::Write;
    let path = root.join("toc.closed");
    let mut file = files::private_file(&path)?;
    file.write_all(filtered.as_bytes())?;
    file.sync_all()?;
    Ok(path)
}
