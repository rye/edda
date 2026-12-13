use sqlx::{ConnectOptions, postgres::PgConnectOptions};
use std::{
	env,
	fs::File,
	io::{BufRead, BufReader},
	path::PathBuf,
};
use url::Url;

/// Build PostgreSQL options with URL, environment, then password-file precedence.
///
/// Socket lookups accept the socket directory and `localhost`, in file order.
///
/// # Errors
/// Returns an error if the URL or its connection parameters are invalid.
pub fn connect_options(database_url: Option<&str>) -> Result<PgConnectOptions, sqlx::Error> {
	let options = if let Some(database_url) = database_url {
		let mut url = Url::parse(database_url)
			.map_err(|_| sqlx::Error::Configuration("invalid PostgreSQL URL".into()))?;
		if url.password().is_some()
			|| url.query_pairs().any(|(key, _)| key == "password")
			|| env::var("PGPASSWORD").is_ok()
		{
			return PgConnectOptions::from_url(&url);
		}
		// SQLx otherwise looks up the host field even when a distinct socket
		// directory is set, and only checks password-file permissions on Linux.
		url.query_pairs_mut().append_pair("password", "");
		PgConnectOptions::from_url(&url)?
	} else {
		let options = PgConnectOptions::new_without_pgpass();
		if env::var("PGPASSWORD").is_ok() {
			return Ok(options);
		}
		options
	};

	Ok(
		match passfile_path().and_then(|path| password_from_file(path, &options)) {
			Some(password) => options.password(&password),
			None => options,
		},
	)
}

fn passfile_path() -> Option<PathBuf> {
	if let Some(path) = env::var_os("PGPASSFILE").filter(|path| !path.is_empty()) {
		return Some(path.into());
	}
	#[cfg(not(windows))]
	return home::home_dir().map(|path| path.join(".pgpass"));
	#[cfg(windows)]
	return env::var_os("APPDATA")
		.map(|path| PathBuf::from(path).join("postgresql").join("pgpass.conf"));
}

fn password_from_file(path: PathBuf, options: &PgConnectOptions) -> Option<String> {
	let file = File::open(path).ok()?;
	let metadata = file.metadata().ok()?;
	if !metadata.is_file() {
		return None;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		if metadata.permissions().mode() & 0o077 != 0 {
			return None;
		}
	}

	let host = options.get_host();
	let socket = options
		.get_socket()
		.and_then(|path| path.to_str())
		.or_else(|| host.starts_with('/').then_some(host));
	let host = socket.unwrap_or(if host.is_empty() { "localhost" } else { host });
	let port = options.get_port().to_string();
	let user = options.get_username();
	let database = options.get_database().unwrap_or(user);
	BufReader::new(file)
		.lines()
		.map_while(Result::ok)
		.find_map(|line| password_from_line(&line, host, socket.is_some(), [&port, database, user]))
}

fn password_from_line(
	mut line: &str,
	host: &str,
	socket: bool,
	[port, database, user]: [&str; 3],
) -> Option<String> {
	if line.starts_with('#') {
		return None;
	}
	for (index, expected) in [host, port, database, user].into_iter().enumerate() {
		let wildcard = line.starts_with("*:");
		let (field, rest) = read_field(line);
		line = rest?;
		if !wildcard && field != expected && !(index == 0 && socket && field == "localhost") {
			return None;
		}
	}
	Some(read_field(line).0)
}

fn read_field(line: &str) -> (String, Option<&str>) {
	let mut field = String::new();
	let mut chars = line.char_indices();
	while let Some((index, ch)) = chars.next() {
		match ch {
			':' => return (field, Some(&line[index + 1..])),
			'\\' => {
				if let Some((_, escaped)) = chars.next() {
					field.push(escaped);
				}
			}
			_ => field.push(ch),
		}
	}
	(field, None)
}
