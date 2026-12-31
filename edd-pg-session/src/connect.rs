use sqlx::{ConnectOptions, postgres::PgConnectOptions};
use std::{
	env,
	fs::File,
	io::{BufRead, BufReader},
	net::IpAddr,
	path::{Path, PathBuf},
	sync::OnceLock,
};
use url::Url;

static DEFAULT_APPLICATION_NAME: OnceLock<String> = OnceLock::new();

/// Sets the name that this process's connections have in `pg_stat_activity`.
///
/// An operator can then see which program runs a query. Call it once at the start: later
/// calls change nothing. It applies to [`connect_options`], unless the URL or `PGAPPNAME`
/// has a name.
pub fn set_default_application_name(name: &str) {
	DEFAULT_APPLICATION_NAME.get_or_init(|| name.to_owned());
}

/// The options to connect to PostgreSQL, much as `psql` finds them.
///
/// A setting in the URL comes first, then the environment variables such as `PGHOST` and
/// `PGUSER`. A password is taken from the URL, from `PGPASSWORD`, or from the password
/// file, in this order. An empty one counts as missing. The function does not connect.
///
/// If nothing names a login, it is the name of the system user. If nothing names a host,
/// it is a local socket, or else `localhost`. TLS follows `PGSSLMODE`, `PGSSLROOTCERT`,
/// `PGSSLCERT` and `PGSSLKEY`. The service files of `psql` (`PGSERVICE`) are not used.
///
/// The password file is the one in `PGPASSFILE`, or `.pgpass` in the home directory, or
/// `postgresql/pgpass.conf` in `%APPDATA%` on Windows. It is ignored, with a warning on
/// standard error, if it is not a regular file or if other users of the system have access
/// to it.
///
/// `PGHOSTADDR` is used if the URL names no host. If the URL has an IP address or the
/// directory of a socket, that one counts instead.
///
/// # Errors
/// Returns an error if the URL or one of its parameters is invalid. It also returns one
/// if the URL has the name of a host while `PGHOSTADDR` has an IP address, because it is
/// not clear then which one is meant.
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
	let address = env::var("PGHOSTADDR")
		.ok()
		.filter(|value| !value.is_empty());
	let address = address.as_deref();
	let options = if let Some(database_url) = database_url {
		let mut url = Url::parse(database_url).map_err(|error| {
			sqlx::Error::Configuration(format!("invalid PostgreSQL URL: {error}").into())
		})?;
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
			return with_address(PgConnectOptions::from_url(&url)?, Some(&url), address);
		}
		// An explicit empty password stops SQLx's own lookup, which matches the
		// host field even when a distinct socket directory is set and only
		// checks password-file permissions on Linux.
		url.query_pairs_mut().append_pair("password", "");
		with_address(PgConnectOptions::from_url(&url)?, Some(&url), address)?
	} else {
		with_address(PgConnectOptions::new_without_pgpass(), None, address)?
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

/// Makes `options` use the host or address that was asked for. `address` is the
/// value of `PGHOSTADDR`.
///
/// `SQLx` keeps an address apart from the host. The address decides where a TCP
/// connection goes, whatever the host is, but a local socket that `SQLx` found by
/// itself goes before both.
fn with_address(
	options: PgConnectOptions,
	url: Option<&Url>,
	address: Option<&str>,
) -> Result<PgConnectOptions, sqlx::Error> {
	let parameter = |name| {
		url?.query_pairs()
			.filter(|(key, _)| key == name)
			.last()
			.map(|(_, value)| value)
	};
	if let Some(address) = parameter("hostaddr") {
		return Ok(options.host(&address));
	}
	let Some(address) = address else {
		return Ok(options);
	};
	let named = parameter("host").is_some()
		|| url.is_some_and(|url| url.host_str().is_some_and(|host| !host.is_empty()));
	if !named {
		return Ok(options.host(address));
	}
	let host = options.get_host();
	if options.get_socket().is_some() || host.starts_with('/') || address.parse::<IpAddr>().is_err()
	{
		return Ok(options);
	}
	match host.trim_matches(['[', ']']).parse::<IpAddr>() {
		Ok(host) => Ok(options.hostaddr(host)),
		Err(_) => Err(sqlx::Error::Configuration(
			"PGHOSTADDR is set and would replace the configured host; unset it".into(),
		)),
	}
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
			"warning: the password file {} is not used, because it is not a regular file",
			path.display()
		);
		return None;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		if metadata.permissions().mode() & 0o077 != 0 {
			eprintln!(
				"warning: the password file {} is not used, because other users may access it. Run chmod 600 on it",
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
	use super::{password_from_line, with_address, with_default_name};
	use sqlx::{ConnectOptions, postgres::PgConnectOptions};
	use url::Url;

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
	fn a_configured_host_goes_before_the_address_of_the_environment() {
		// SQLx reads `PGHOSTADDR` itself, so the fixture sets both.
		let target = |url: Option<&str>, address: Option<&str>| {
			let url = url.map(|url| Url::parse(url).unwrap());
			let mut options = match &url {
				Some(url) => PgConnectOptions::from_url(url).unwrap(),
				// As if SQLx had found a local socket.
				None => PgConnectOptions::new_without_pgpass().host("/tmp"),
			};
			let given = url
				.as_ref()
				.is_some_and(|url| url.query_pairs().any(|(key, _)| key == "hostaddr"));
			if let Some(Ok(address)) = address.map(str::parse::<std::net::IpAddr>)
				&& !given
			{
				options = options.hostaddr(address);
			}
			let options = with_address(options, url.as_ref(), address).ok()?;
			let host = options
				.get_socket()
				.map_or_else(|| options.get_host(), |path| path.to_str().unwrap());
			// SQLx connects to a socket whatever the address is, and can't put a
			// socket into a URL.
			let used = (!host.starts_with('/')).then(|| options.to_url_lossy());
			let used = used.and_then(|url| {
				url.query_pairs()
					.find(|(key, _)| key == "hostaddr")
					.map(|(_, value)| value.into_owned())
			});
			Some((host.to_owned(), used))
		};
		let found =
			|host: &str, address: Option<&str>| Some((host.to_owned(), address.map(str::to_owned)));
		let (ambient, other) = (Some("192.0.2.1"), Some("192.0.2.2"));

		assert_eq!(target(None, None), found("/tmp", None));
		assert_eq!(target(None, ambient), found("192.0.2.1", ambient));
		assert_eq!(target(None, Some("db")), found("db", None));
		assert_eq!(
			target(Some("postgres:///galaxy"), ambient),
			found("192.0.2.1", ambient)
		);
		assert_eq!(
			target(Some("postgres:///galaxy?hostaddr=192.0.2.2"), ambient),
			found("192.0.2.2", other)
		);
		assert_eq!(
			target(Some("postgres://192.0.2.2/galaxy"), ambient),
			found("192.0.2.2", other)
		);
		assert_eq!(
			target(Some("postgres:///galaxy?host=2001:db8::1"), ambient),
			found("2001:db8::1", Some("2001:db8::1"))
		);
		assert_eq!(
			target(Some("postgres://[2001:db8::1]/galaxy"), ambient),
			found("[2001:db8::1]", Some("2001:db8::1"))
		);
		assert_eq!(
			target(Some("postgres:///galaxy?host=/run/pg"), ambient),
			found("/run/pg", None)
		);
		assert_eq!(
			target(Some("postgres://db/galaxy"), None),
			found("db", None)
		);
		assert_eq!(target(Some("postgres://db/galaxy"), ambient), None);
	}

	#[test]
	fn default_application_name_yields_to_an_explicit_one() {
		let name = |options: PgConnectOptions| {
			with_default_name(options, Some("edd-default"))
				.get_application_name()
				.map(str::to_owned)
		};
		let unnamed = PgConnectOptions::new_without_pgpass().application_name("");
		assert_eq!(name(unnamed.clone()).as_deref(), Some("edd-default"));
		let url = "postgresql:///galaxy?application_name=from-url";
		assert_eq!(name(url.parse().unwrap()).as_deref(), Some("from-url"));
		assert_eq!(
			with_default_name(unnamed, None).get_application_name(),
			Some("")
		);
	}
}
