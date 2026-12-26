use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use sqlx::postgres::PgConnectOptions;
use std::fmt::Write as _;

pub(crate) fn connect_options(
	pool: &str,
	database: &str,
	user: &str,
	host: Option<&str>,
	port: Option<u16>,
) -> anyhow::Result<PgConnectOptions> {
	// Resolve the password file after applying the database, login, host and port.
	edd_pg_session::connect_options(Some(&remote_url(pool, database, user, host, port)?))
		.map_err(|_withheld| anyhow::anyhow!("invalid {pool} database connection options"))
}

pub(crate) fn remote_url(
	pool: &str,
	database: &str,
	user: &str,
	host: Option<&str>,
	port: Option<u16>,
) -> anyhow::Result<String> {
	anyhow::ensure!(port != Some(0), "invalid {pool} database port");
	let user = utf8_percent_encode(user, NON_ALPHANUMERIC);
	let database = utf8_percent_encode(database, NON_ALPHANUMERIC);
	let mut url = format!("postgres:///?user={user}&dbname={database}");
	if let Some(host) = host {
		anyhow::ensure!(
			host.parse::<std::net::IpAddr>().is_ok()
				|| (!host.is_empty()
					&& host
						.bytes()
						.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'-' | b'_'))),
			"invalid {pool} database host"
		);
		// A query parameter also preserves bare IPv6 addresses for SQLx's pgpass key.
		write!(url, "&host={}", utf8_percent_encode(host, NON_ALPHANUMERIC))?;
	}
	if let Some(port) = port {
		write!(url, "&port={port}")?;
	}
	Ok(url)
}
