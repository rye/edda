use sqlx::{ConnectOptions, postgres::PgConnectOptions};
use std::{
	env,
	fs::File,
	io::{BufRead, BufReader},
	path::{Path, PathBuf},
	sync::OnceLock,
};
use url::Url;

static DEFAULT_APPLICATION_NAME: OnceLock<String> = OnceLock::new();

/// Name this process's sessions in `pg_stat_activity`, so a query can be traced
/// to the component that ran it. The first call wins. An `application_name` in
/// the connection URL, `PGAPPNAME`, or a caller that names its own connection
/// takes precedence.
pub fn set_default_application_name(name: &str) {
	DEFAULT_APPLICATION_NAME.get_or_init(|| name.to_owned());
}

/// Build PostgreSQL options with URL, environment, then password-file precedence.
///
/// As in libpq, an empty password counts as absent. Socket lookups accept the
/// socket directory and `localhost`, in file order. A password file that is not
/// a regular file, or that is group- or world-accessible on Unix, is ignored
/// with a warning that names only its path.
///
/// # Errors
/// Returns an error if the URL or its connection parameters are invalid.
pub fn connect_options(database_url: Option<&str>) -> Result<PgConnectOptions, sqlx::Error> {
	let options = authenticated_options(database_url)?;
	let name = DEFAULT_APPLICATION_NAME.get().map(String::as_str);
	Ok(with_default_name(options, name))
}

fn with_default_name(options: PgConnectOptions, name: Option<&str>) -> PgConnectOptions {
	match name {
		Some(name) if options.get_application_name().is_none_or(str::is_empty) => {
			options.application_name(name)
		}
		_ => options,
	}
}

fn authenticated_options(database_url: Option<&str>) -> Result<PgConnectOptions, sqlx::Error> {
	let environment = env::var("PGPASSWORD")
		.ok()
		.filter(|value| !value.is_empty());
	let options = if let Some(database_url) = database_url {
		let mut url = Url::parse(database_url)
			.map_err(|_| sqlx::Error::Configuration("invalid PostgreSQL URL".into()))?;
		// SQLx applies the last `password` parameter over the user-info password.
		let url_password = url
			.query_pairs()
			.filter(|(key, _)| key == "password")
			.last()
			.map_or_else(
				|| url.password().is_some_and(|value| !value.is_empty()),
				|(_, value)| !value.is_empty(),
			);
		if url_password {
			return PgConnectOptions::from_url(&url);
		}
		// An explicit empty password stops SQLx's own lookup, which matches the
		// host field even when a distinct socket directory is set and only
		// checks password-file permissions on Linux.
		url.query_pairs_mut().append_pair("password", "");
		PgConnectOptions::from_url(&url)?
	} else {
		PgConnectOptions::new_without_pgpass()
	};
	if let Some(password) = environment {
		return Ok(options.password(&password));
	}

	Ok(
		match passfile_path().and_then(|path| password_from_file(&path, &options)) {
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

fn password_from_file(path: &Path, options: &PgConnectOptions) -> Option<String> {
	let file = File::open(path).ok()?;
	let metadata = file.metadata().ok()?;
	if !metadata.is_file() {
		eprintln!(
			"WARNING: password file \"{}\" is not a plain file",
			path.display()
		);
		return None;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		if metadata.permissions().mode() & 0o077 != 0 {
			eprintln!(
				"WARNING: password file \"{}\" has group or world access; permissions should be u=rw (0600) or less",
				path.display()
			);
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
		.split(b'\n')
		.map_while(Result::ok)
		.filter_map(|line| String::from_utf8(line).ok())
		.find_map(|line| {
			password_from_line(
				line.trim_end_matches(['\r', '\n']),
				host,
				socket.is_some(),
				[&port, database, user],
			)
		})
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
			// libpq keeps a trailing backslash that escapes nothing.
			'\\' => field.push(chars.next().map_or('\\', |(_, escaped)| escaped)),
			_ => field.push(ch),
		}
	}
	(field, None)
}

#[cfg(test)]
mod tests {
	use super::{password_from_line, with_default_name};
	use sqlx::postgres::PgConnectOptions;

	const KEY: [&str; 3] = ["5432", "galaxy", "reader"];

	fn lookup(lines: &[&str], host: &str, socket: bool) -> Option<String> {
		lines
			.iter()
			.find_map(|line| password_from_line(line, host, socket, KEY))
	}

	#[test]
	fn fields_unescape_and_match_wildcards() {
		assert_eq!(
			lookup(&[r"db\:1:5432:galaxy:reader:a\:b\\c:d"], "db:1", false).as_deref(),
			Some(r"a:b\c")
		);
		assert_eq!(
			lookup(&["*:*:*:*:fixture"], "db", false).as_deref(),
			Some("fixture")
		);
		assert_eq!(
			lookup(&[r"db:5432:galaxy:reader:trailing\"], "db", false).as_deref(),
			Some(r"trailing\")
		);
		assert_eq!(lookup(&[r"\*:5432:galaxy:reader:x"], "db", false), None);
		assert_eq!(lookup(&["db:*:galaxy:reader"], "db", false), None);
	}

	#[test]
	fn comments_blank_lines_and_order() {
		let lines = [
			"# db:5432:galaxy:reader:comment",
			"",
			"other:5432:galaxy:reader:other",
			"db:5432:galaxy:reader:first",
			"db:5432:galaxy:reader:second",
		];
		assert_eq!(lookup(&lines, "db", false).as_deref(), Some("first"));
	}

	#[test]
	fn sockets_match_directory_or_localhost() {
		let lines = ["/run/pg:5432:galaxy:reader:directory"];
		assert_eq!(
			lookup(&lines, "/run/pg", true).as_deref(),
			Some("directory")
		);
		let lines = ["localhost:5432:galaxy:reader:local"];
		assert_eq!(lookup(&lines, "/run/pg", true).as_deref(), Some("local"));
		assert_eq!(lookup(&lines, "db.example.invalid", false), None);
		assert_eq!(
			lookup(&["/tmp:5432:galaxy:reader:x"], "/run/pg", true),
			None
		);
	}

	#[test]
	fn default_application_name_yields_to_an_explicit_one() {
		let name = |options: PgConnectOptions| {
			with_default_name(options, Some("edda-default"))
				.get_application_name()
				.map(str::to_owned)
		};
		let unnamed = PgConnectOptions::new_without_pgpass().application_name("");
		assert_eq!(name(unnamed.clone()).as_deref(), Some("edda-default"));
		let url = "postgresql:///galaxy?application_name=from-url";
		assert_eq!(name(url.parse().unwrap()).as_deref(), Some("from-url"));
		assert_eq!(
			with_default_name(unnamed, None).get_application_name(),
			Some("")
		);
	}
}
