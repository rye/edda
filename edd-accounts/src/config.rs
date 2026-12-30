//! The `[edd-ingest-api.accounts]` table.
use crate::mail::MailConfig;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use url::Url;

/// The settings of the accounts: where they are stored, and where people sign in.
///
/// It is read from the table `[edd-ingest-api.accounts]` of `eddington.toml`. These keys
/// are required:
///
/// - `database` is the name of the PostgreSQL database.
/// - `user` is the login with which the API connects. [`install`](crate::install) gives
///   it the rights that it needs.
/// - `domain` is the domain for which passkeys are made. They don't work for another one.
/// - `origin` is the address of the page where people sign in, for example
///   `https://app.example.com`. It must be on the domain. Browsers want HTTPS, except on
///   `localhost`.
///
/// These are optional:
///
/// - `host` and `port` say where PostgreSQL is. If they are missing, and for the password,
///   see [`connect_options`](edd_pg_session::connect_options).
/// - `earlier` is a list of tables with a `domain` and an `origin`. Passkeys for them
///   still work, while people move to the main one.
/// - `mail` is a table with the mail server, [described below](#mail).
/// - `commanders_dir` is [described below](Self::commanders_dir).
///
/// # Mail
///
/// With a mail server, an administrator can have a link sent to a person. The server also
/// confirms a new email address with a message, and tells people about some changes to
/// their account, for example a new passkey. Without one, the account page shows the link
/// to the administrator once, and nobody can change their address there.
///
/// The table `mail` needs the name of the `server`, and in `from` the address of the
/// sender. These keys are optional:
///
/// - `port` is the port of the server.
/// - `security` is `starttls` if it is missing. The others are `tls`, and `none`, which is
///   only for a server on the same computer.
/// - `user` and `password_file` are the login at the mail server. Give both or neither.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
	pub(crate) database: String,
	/// The login of the API. `eddington accounts install` grants it what it needs.
	pub(crate) user: String,
	pub(crate) host: Option<String>,
	pub(crate) port: Option<u16>,
	/// The relying party ID. A passkey works only for the domain it was made for.
	pub(crate) domain: String,
	/// The exact origin of the sign-in page, on `domain` or below it.
	pub(crate) origin: String,
	/// Addresses whose passkeys still work while people move to `domain`.
	#[serde(default)]
	pub(crate) earlier: Vec<Site>,
	/// Lets administrators send links by email.
	pub(crate) mail: Option<MailConfig>,
	/// The directory where the API keeps the journals of commanders that paired
	/// collectors add.
	///
	/// This crate only reads the setting for the API and does not use it. With `None` the
	/// API chooses a directory.
	pub commanders_dir: Option<PathBuf>,
}

/// A sign-in domain and the exact origin of its page.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Site {
	pub(crate) domain: String,
	pub(crate) origin: String,
}

impl Config {
	/// Makes relative paths in the settings start at `directory`.
	///
	/// Call it with the directory of the configuration file, before
	/// [`Accounts::open`](crate::Accounts::open).
	#[must_use]
	pub fn rebased(mut self, directory: &Path) -> Self {
		if let Some(mail) = &mut self.mail {
			mail.rebase(directory);
		}
		if let Some(path) = &mut self.commanders_dir {
			*path = directory.join(&*path);
		}
		self
	}

	/// Checks the settings without connecting to anything.
	///
	/// [`Accounts::open`](crate::Accounts::open) does this too.
	///
	/// # Errors
	/// Returns an error if the database, its login, the host or the port can't be used, if
	/// browsers would refuse passkeys for a domain and its origin, if two sites have the
	/// same domain or origin, or if the mail settings are invalid. The names of the
	/// database and the login may not have a character that means something in a
	/// connection string, such as `/`, `:` or `=`.
	pub fn validate(&self) -> Result<()> {
		let mut sites = vec![(self.domain.as_str(), self.sign_in_origin()?)];
		for site in &self.earlier {
			let origin = sign_in_origin(&site.domain, &site.origin)?;
			ensure!(
				sites
					.iter()
					.all(|(domain, other)| *domain != site.domain && *other != origin),
				"every accounts domain and origin must be a different one"
			);
			sites.push((&site.domain, origin));
		}
		if let Some(mail) = &self.mail {
			mail.validate()?;
		}
		ensure!(
			!["postgres", "template0", "template1"].contains(&self.database.as_str())
				&& [&self.database, &self.user].into_iter().all(|name| {
					!name.is_empty()
						&& !name
							.chars()
							.any(|ch| ch.is_control() || matches!(ch, ':' | '=' | '/' | '?' | '#'))
				}),
			"accounts need a database and a login with plain names"
		);
		ensure!(self.port != Some(0), "invalid accounts database port");
		ensure!(
			self.host.as_ref().is_none_or(|host| {
				host.parse::<std::net::IpAddr>().is_ok()
					|| (!host.is_empty()
						&& host
							.bytes()
							.all(|ch| ch.is_ascii_alphanumeric() || b".-_".contains(&ch)))
			}),
			"invalid accounts database host"
		);
		Ok(())
	}

	/// The address where people sign in.
	pub(crate) fn sign_in_origin(&self) -> Result<Url> {
		sign_in_origin(&self.domain, &self.origin)
	}
}

/// Browsers allow passkeys only over HTTPS, or on `localhost` for development.
pub(crate) fn sign_in_origin(domain: &str, text: &str) -> Result<Url> {
	let origin = Url::parse(text).context("invalid accounts origin")?;
	ensure!(
		origin.origin().ascii_serialization() == text,
		"the accounts origin must be a scheme and host without a path, such as https://app.example.com"
	);
	let host = origin.domain().context(
		"the accounts origin needs a host name, because passkeys do not work on IP addresses",
	)?;
	let local = host == "localhost" || host.ends_with(".localhost");
	ensure!(
		origin.scheme() == "https" || (origin.scheme() == "http" && local),
		"the accounts origin must use https"
	);
	ensure!(
		host == domain
			|| host
				.strip_suffix(domain)
				.is_some_and(|rest| !domain.is_empty() && rest.ends_with('.')),
		"the accounts origin must be on the accounts domain"
	);
	Ok(origin)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn config(domain: &str, origin: &str) -> Config {
		Config {
			database: "accounts".into(),
			user: "api".into(),
			host: None,
			port: None,
			domain: domain.into(),
			origin: origin.into(),
			earlier: Vec::new(),
			mail: None,
			commanders_dir: None,
		}
	}

	#[test]
	fn accepts_only_origins_that_browsers_allow_for_the_domain() {
		for (domain, origin) in [
			("example.com", "https://app.example.com"),
			("app.example.com", "https://app.example.com"),
			("app.example.com", "https://app.example.com:8443"),
			("localhost", "http://localhost:8740"),
			("one.localhost", "http://one.localhost:8740"),
		] {
			assert!(config(domain, origin).validate().is_ok(), "{origin}");
		}
		for (domain, origin) in [
			("example.com", "http://app.example.com"),
			("example.com", "https://badexample.com"),
			("example.com", "https://example.com.evil.test"),
			("app.example.com", "https://example.com"),
			("example.com", "https://app.example.com/"),
			("example.com", "https://app.example.com/path"),
			("example.com", "https://user@app.example.com"),
			("192.0.2.1", "https://192.0.2.1"),
			("", "https://example.com"),
			("example.com", "app.example.com"),
		] {
			assert!(config(domain, origin).validate().is_err(), "{origin}");
		}
	}

	#[test]
	fn earlier_domains_are_different_ones() {
		let with = |sites: &[(&str, &str)]| {
			let mut config = config("example.com", "https://app.example.com");
			config.earlier = sites
				.iter()
				.map(|(domain, origin)| Site {
					domain: (*domain).into(),
					origin: (*origin).into(),
				})
				.collect();
			config.validate()
		};
		let old = ("old.example.net", "https://old.example.net");
		with(&[old, ("example.org", "https://www.example.org")]).unwrap();
		for bad in [
			&[old, old][..],
			&[("example.com", "https://old.example.com")],
			&[("app.example.com", "https://app.example.com")],
			&[("example.net", "http://example.net")],
			&[("example.net", "https://example.org")],
		] {
			with(bad).unwrap_err();
		}
	}

	#[test]
	fn refuses_names_that_change_the_connection() {
		let good = config("example.com", "https://example.com");
		for change in [
			|config: &mut Config| config.database = "postgres".into(),
			|config: &mut Config| config.database = "a?host=evil".into(),
			|config: &mut Config| config.user = String::new(),
			|config: &mut Config| config.host = Some("a&b".into()),
			|config: &mut Config| config.port = Some(0),
		] {
			let mut bad = good.clone();
			change(&mut bad);
			assert!(bad.validate().is_err());
		}
	}
}
