//! Run existing TestDatabase-based tests against a private owned cluster.
//! Usage: cargo run -p edda-test-support --example verify-postgres --offline -- -p edda-search --tests -- --include-ignored --test-threads=1
#[cfg(unix)]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use edda_test_support::IsolatedPostgres;
    use std::{process::Stdio, time::Duration};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        !args.is_empty(),
        "supply explicit cargo test package/target arguments"
    );
    let cluster = IsolatedPostgres::start().await?;
    let options = cluster.options();
    let mut command = tokio::process::Command::new("cargo");
    command.args(["test", "--offline"]).args(args);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("PG") {
            command.env_remove(name);
        }
    }
    command
        .env_remove("DATABASE_URL")
        .env("PGHOST", cluster.socket_dir())
        .env("PGPORT", options.get_port().to_string())
        .env("PGUSER", options.get_username())
        .env("PGDATABASE", "postgres")
        .env("PGPASSFILE", cluster.root().join("no-password-file"))
        .env("PGSERVICEFILE", cluster.root().join("no-service-file"))
        .env("PGSSLMODE", "disable")
        .env("PGCONNECT_TIMEOUT", "3")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(600), command.status())
        .await
        .context("isolated test command exceeded ten-minute deadline")??;
    ensure!(status.success(), "isolated test command failed: {status}");
    cluster.assert_storage_bound()?;
    Ok(())
}
#[cfg(not(unix))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("owned PostgreSQL verification requires Unix")
}
