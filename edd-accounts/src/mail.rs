//! Sending links and notices by email.
use crate::failure::Failure;
use anyhow::{Context, Result, ensure};
use lettre::{
	AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
	message::{Mailbox, header::ContentType},
	transport::smtp::{authentication::Credentials, extension::ClientId},
};
use serde::Deserialize;
use std::{
	net::IpAddr,
	path::{Path, PathBuf},
	time::Duration,
};
use tokio::time::timeout;

/// An administrator waits for the answer of the mail server.
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PASSWORD: u64 = 1024;

/// The `[edd-ingest-api.accounts.mail]` table.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MailConfig {
	server: String,
	port: Option<u16>,
	#[serde(default)]
	security: Security,
	/// Such as `Eddington <no-reply@example.com>`.
	from: String,
	user: Option<String>,
	password_file: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Security {
	/// Encrypted from the first byte, usually on port 465.
	Tls,
	/// A plain connection that must become encrypted, usually on port 587.
	#[default]
	Starttls,
	/// Only for a mail server on this machine.
	None,
}

impl MailConfig {
	pub(crate) fn rebase(&mut self, directory: &Path) {
		if let Some(path) = &mut self.password_file {
			*path = directory.join(&*path);
		}
	}

	fn from(&self) -> Result<Mailbox> {
		self.from.parse().ok().context(
			"the accounts mail sender must be an address, such as Eddington <no-reply@example.com>",
		)
	}

	pub(crate) fn validate(&self) -> Result<()> {
		self.from()?;
		ensure!(self.port != Some(0), "invalid accounts mail port");
		ensure!(
			!self.server.is_empty()
				&& self
					.server
					.bytes()
					.all(|ch| ch.is_ascii_alphanumeric() || b".-:".contains(&ch)),
			"invalid accounts mail server"
		);
		ensure!(
			self.user.is_some() == self.password_file.is_some(),
			"accounts mail needs both a user and a password_file, or neither"
		);
		let local = self.server == "localhost"
			|| self
				.server
				.parse::<IpAddr>()
				.is_ok_and(|address| address.is_loopback());
		ensure!(
			self.security != Security::None || local,
			"accounts mail can only go unencrypted to a server on this machine"
		);
		Ok(())
	}
}

type Transport = AsyncSmtpTransport<Tokio1Executor>;

pub(crate) struct Mailer {
	transport: Transport,
	from: Mailbox,
}

/// A message without its recipient.
pub(crate) struct Text {
	pub(crate) subject: &'static str,
	pub(crate) body: String,
}

impl Mailer {
	/// `host` is how this server introduces itself.
	pub(crate) fn new(config: &MailConfig, host: &str) -> Result<Self> {
		config.validate()?;
		let mut transport = match config.security {
			Security::Tls => Transport::relay(&config.server)?,
			Security::Starttls => Transport::starttls_relay(&config.server)?,
			Security::None => Transport::builder_dangerous(&config.server),
		}
		.hello_name(ClientId::Domain(host.to_owned()))
		.timeout(Some(TIMEOUT));
		if let Some(port) = config.port {
			transport = transport.port(port);
		}
		if let (Some(user), Some(path)) = (&config.user, &config.password_file) {
			transport = transport.credentials(Credentials::new(user.clone(), password(path)?));
		}
		Ok(Self {
			transport: transport.build(),
			from: config.from()?,
		})
	}

	/// Returns once the mail server has accepted the message.
	pub(crate) async fn send(&self, name: &str, address: &str, text: Text) -> Result<(), Failure> {
		let to = address.parse().map_err(|_invalid| Failure::Invalid)?;
		let message = Message::builder()
			.from(self.from.clone())
			.to(Mailbox::new(Some(name.to_owned()), to))
			.subject(text.subject)
			.header(ContentType::TEXT_PLAIN)
			.body(text.body)
			.map_err(|_invalid| Failure::Invalid)?;
		let cause = match timeout(TIMEOUT, self.transport.send(message)).await {
			Ok(Ok(_)) => return Ok(()),
			// The server's own words can repeat an address.
			Ok(Err(error)) => error.status().map_or_else(
				|| {
					if error.is_tls() {
						"no encrypted connection to the mail server".to_owned()
					} else {
						"the connection to the mail server failed".to_owned()
					}
				},
				|code| format!("the mail server refused it with the code {code}"),
			),
			Err(_) => format!(
				"the mail server took longer than {} seconds",
				TIMEOUT.as_secs()
			),
		};
		eprintln!("warning: an email about an account could not be sent: {cause}");
		Err(Failure::MailFailed)
	}
}

fn password(path: &Path) -> Result<String> {
	use std::io::Read;
	let mut text = String::new();
	std::fs::File::open(path)
		.and_then(|file| file.take(MAX_PASSWORD + 1).read_to_string(&mut text))
		.context("cannot read the accounts mail password_file")?;
	let text = text.trim_end_matches(['\r', '\n']);
	ensure!(
		!text.is_empty() && text.len() as u64 <= MAX_PASSWORD,
		"the accounts mail password_file is empty or too large"
	);
	Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn mail_leaves_this_machine_only_encrypted() {
		let parse = |text: &str| -> Result<()> {
			toml::from_str::<MailConfig>(&format!("from = 'Eddington <a@example.com>'\n{text}"))?
				.validate()
		};
		for good in [
			"server = 'smtp.example.com'",
			"server = 'smtp.example.com'\nsecurity = 'tls'\nport = 465",
			"server = 'smtp.example.com'\nuser = 'a'\npassword_file = 'b'",
			"server = '127.0.0.1'\nsecurity = 'none'",
			"server = 'localhost'\nsecurity = 'none'\nport = 25",
		] {
			parse(good).unwrap();
		}
		for bad in [
			"server = 'smtp.example.com'\nsecurity = 'none'",
			"server = 'smtp.example.com'\nsecurity = 'opportunistic'",
			"server = 'smtp.example.com'\nuser = 'a'",
			"server = 'smtp.example.com'\npassword = 'secret'",
			"server = 'smtp.example.com/path'",
			"server = ''",
			"server = 'smtp.example.com'\nport = 0",
		] {
			parse(bad).unwrap_err();
		}
	}
}
