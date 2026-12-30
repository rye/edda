//! Runs a Cargo command against a private PostgreSQL server, which the tests that
//! use `TestDatabase` connect to.
//!
//! ```sh
//! cargo run -p edd-test-support --example verify-postgres -- test -p edd-search -- --ignored
//! ```
#[cfg(unix)]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
	use anyhow::{Context, ensure};
	use edd_test_support::IsolatedPostgres;
	use std::{process::Stdio, time::Duration};
	let args: Vec<_> = std::env::args_os().skip(1).collect();
	ensure!(
		!args.is_empty(),
		"supply a Cargo command, such as `test -p edd-search -- --ignored`"
	);
	let cluster = IsolatedPostgres::start_with_settings(&["max_connections=100"]).await?;
	let options = cluster.options();
	let mut command = tokio::process::Command::new("cargo");
	command.args(args);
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
	let status = tokio::time::timeout(Duration::from_mins(40), command.status())
		.await
		.context("isolated test command exceeded its 40-minute deadline")??;
	ensure!(status.success(), "isolated test command failed: {status}");
	cluster.assert_storage_bound()?;
	Ok(())
}
#[cfg(not(unix))]
fn main() -> anyhow::Result<()> {
	anyhow::bail!("owned PostgreSQL verification requires Unix")
}
