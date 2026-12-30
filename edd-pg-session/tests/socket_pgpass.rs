//! Which password a connection through a Unix socket uses: address, environment or password file.

#![cfg(unix)]

use anyhow::{Result, ensure};
use edd_test_support::IsolatedPostgres;
use sqlx::{Connection, PgConnection};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

const PASSWORD: &str = r"fixture:slash\value";
// Precomputed verifier for the synthetic password, so SQL never carries plaintext.
const VERIFIER: &str = concat!(
	"SCRAM-SHA-256$4096:ZWRkYS1wZ3Bhc3Mtc2FsdA==$",
	"5M6vrHjiLAxrwODru9ajgceJgXvEmPVwfxItDC8pBdY=:",
	"95ww4GohB1+4b6m/hZYwBATfBn0dyVllUIt5+lwVeFw=",
);
const ESCAPED: &str = r"fixture\:slash\\value";

async fn scram_cluster() -> Result<IsolatedPostgres> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut admin = pg.connect().await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"CREATE ROLE pgpass_probe LOGIN PASSWORD '{VERIFIER}'"
	)))
	.execute(&mut admin)
	.await
	.map_err(|_withheld| anyhow::anyhow!("could not create authentication fixture role"))?;
	admin.close().await?;
	let hba = pg.data_dir().join("pg_hba.conf");
	let original = fs::read_to_string(&hba)?;
	fs::write(
		&hba,
		format!("local all pgpass_probe scram-sha-256\n{original}"),
	)?;
	pg.restart().await?;
	Ok(pg)
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL cluster"]
async fn socket_pgpass() -> Result<()> {
	let pg = scram_cluster().await?;

	let socket = pg.socket_dir();
	let socket = socket.to_str().unwrap();
	let port = pg.options().get_port();
	let url = format!("postgresql:///postgres?host={socket}&port={port}&user=pgpass_probe");
	let passfile = pg.root().join("pgpass");
	fs::write(
		&passfile,
		format!("{socket}:{port}:postgres:pgpass_probe:{ESCAPED}\n"),
	)?;
	fs::set_permissions(&passfile, fs::Permissions::from_mode(0o600))?;
	let output = pg
		.command("psql")?
		.args(["-X", "-w", "-d", &url, "-c", "SELECT 1"])
		.env("PGPASSFILE", &passfile)
		.output()?;
	ensure!(
		output.status.success(),
		"psql could not authenticate from the socket passfile"
	);

	let run = |case, url: &str, password: Option<&str>, success: bool| -> Result<()> {
		let mut child = Command::new(std::env::current_exe()?);
		child
			.args(["--ignored", "--exact", "socket_pgpass_child"])
			.env_clear()
			.env("HOME", pg.root())
			.env("PGHOST", "unrelated.invalid")
			.env("PGPASSFILE", &passfile)
			.env("EDDINGTON_TEST_SOCKET_URL", url)
			.env(
				"EDDINGTON_TEST_SOCKET_SUCCESS",
				if success { "yes" } else { "no" },
			);
		if let Some(password) = password {
			child.env("PGPASSWORD", password);
		}
		ensure!(
			child.output()?.status.success(),
			"socket password case failed: {case}"
		);
		Ok(())
	};
	for host in [socket, "localhost", "*"] {
		fs::write(
			&passfile,
			format!("# ignored\n{host}:{port}:postgres:pgpass_probe:{ESCAPED}\r\n"),
		)?;
		run("matching passfile", &url, None, true)?;
	}
	fs::write(
		&passfile,
		format!(
			"localhost:{port}:postgres:pgpass_probe:wrong\n{socket}:{port}:postgres:pgpass_probe:{ESCAPED}\n"
		),
	)?;
	run("first matching line wins", &url, None, false)?;
	run("environment precedes passfile", &url, Some(PASSWORD), true)?;

	let mut explicit_url = url::Url::parse(&url)?;
	explicit_url
		.query_pairs_mut()
		.append_pair("password", PASSWORD);
	run(
		"URL password precedes environment",
		explicit_url.as_str(),
		Some("wrong"),
		true,
	)?;

	fs::write(
		&passfile,
		format!("{socket}:{port}:postgres:pgpass_probe:{ESCAPED}\n"),
	)?;
	run(
		"environment precedes a correct passfile",
		&url,
		Some("wrong"),
		false,
	)?;
	for (url, password) in [(url.clone(), Some("")), (format!("{url}&password="), None)] {
		run(
			"empty password falls back to the passfile",
			&url,
			password,
			true,
		)?;
	}
	fs::set_permissions(&passfile, fs::Permissions::from_mode(0o640))?;
	run("group-accessible file", &url, None, false)?;
	fs::rename(&passfile, pg.root().join(".pgpass"))?;
	fs::set_permissions(pg.root().join(".pgpass"), fs::Permissions::from_mode(0o600))?;
	run("explicit missing passfile", &url, None, false)?;
	fs::write(
		&passfile,
		format!("{socket}:{port}:postgres:another_role:{ESCAPED}\n"),
	)?;
	fs::set_permissions(&passfile, fs::Permissions::from_mode(0o600))?;
	run("nonmatching entry", &url, None, false)?;
	Ok(())
}

#[tokio::test]
#[ignore = "invoked by the socket password fixture"]
async fn socket_pgpass_child() -> Result<()> {
	if let Ok(url) = std::env::var("EDDINGTON_TEST_SOCKET_URL") {
		let options = edd_pg_session::connect_options(Some(&url))
			.map_err(|_withheld| anyhow::anyhow!("invalid fixture connection options"))?;
		let result = PgConnection::connect_with(&options).await;
		if std::env::var("EDDINGTON_TEST_SOCKET_SUCCESS")?.as_str() == "yes" {
			ensure!(result.is_ok(), "socket authentication failed");
		} else {
			ensure!(
				matches!(result, Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("28P01")),
				"expected a password authentication error"
			);
		}
	}
	Ok(())
}
