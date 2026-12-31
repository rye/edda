use crate::config::{Args, CommanderSettings};
use anyhow::{Context, Result, anyhow, ensure};
use axum::http::{HeaderMap, HeaderValue};
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path};
mod overlap;
#[derive(Clone, Copy)]
struct Expiry {
	until_unix: u64,
	deadline: std::time::Instant,
}
impl Expiry {
	fn live(self, unix: u64, monotonic: std::time::Instant) -> bool {
		unix < self.until_unix && monotonic < self.deadline
	}
}
#[derive(Clone, Copy)]
struct Previous {
	digest: [u8; 32],
	expiry: Expiry,
}
#[derive(Clone, Copy)]
pub(crate) struct Credential {
	digest: [u8; 32],
	previous: Option<Previous>,
	/// For uploads of a paired collector, whose own credential was checked before.
	paired: Option<[u8; 32]>,
}
/// How long a stream may stay open.
#[derive(Clone)]
pub(crate) struct Authorization {
	expiry: Option<Expiry>,
	session: Option<edd_accounts::Guard>,
}
impl Authorization {
	fn until(expiry: Option<Expiry>) -> Self {
		Self {
			expiry,
			session: None,
		}
	}
	/// It also ends with the session that opened the stream.
	pub(crate) fn with_session(mut self, session: Option<edd_accounts::Guard>) -> Self {
		self.session = session;
		self
	}
	pub(crate) fn valid(&self) -> bool {
		self.expiry
			.is_none_or(|expiry| expiry.live(crate::now(), std::time::Instant::now()))
			&& self
				.session
				.as_ref()
				.is_none_or(edd_accounts::Guard::is_valid)
	}
	/// Waits until it is no longer valid.
	pub(crate) async fn ended(&self) {
		if !self.valid() {
			return;
		}
		let expired = async {
			match self.expiry {
				Some(expiry) => tokio::time::sleep_until(expiry.deadline.into()).await,
				None => std::future::pending().await,
			}
		};
		let signed_out = async {
			match &self.session {
				Some(session) => session.ended().await,
				None => std::future::pending().await,
			}
		};
		tokio::select! {
			() = expired => {}
			() = signed_out => {}
		}
	}
}
fn equal(left: &[u8; 32], right: &[u8; 32]) -> bool {
	left.iter()
		.zip(right)
		.fold(0u8, |different, (a, b)| different | (a ^ b))
		== 0
}
impl Credential {
	#[cfg(test)]
	pub(crate) fn with_previous_for_test(
		mut self,
		secret: &str,
		deadline: std::time::Instant,
	) -> Self {
		self.previous = Some(Previous {
			digest: Self::new(secret).digest,
			expiry: Expiry {
				until_unix: u64::MAX,
				deadline,
			},
		});
		self
	}

	pub(crate) fn new(secret: &str) -> Self {
		Self {
			digest: Sha256::digest(secret.as_bytes()).into(),
			previous: None,
			paired: None,
		}
	}
	pub(crate) fn authorizes(&self, headers: &HeaderMap) -> bool {
		self.authorization(headers).is_some()
	}
	pub(crate) fn authorization(&self, headers: &HeaderMap) -> Option<Authorization> {
		self.authorization_at(headers, crate::now(), std::time::Instant::now())
	}
	fn authorization_at(
		&self,
		headers: &HeaderMap,
		unix: u64,
		monotonic: std::time::Instant,
	) -> Option<Authorization> {
		if headers.get_all("authorization").iter().count() != 1 {
			return None;
		}
		let secret = headers
			.get("authorization")
			.and_then(|v| v.to_str().ok())
			.and_then(|v| v.strip_prefix("Bearer "))?;
		if secret.is_empty() || secret.len() > 4096 {
			return None;
		}
		let other = Self::new(secret);
		let current = equal(&self.digest, &other.digest)
			|| self
				.paired
				.is_some_and(|paired| equal(&paired, &other.digest));
		let previous = self.previous.filter(|previous| {
			equal(&previous.digest, &other.digest) && previous.expiry.live(unix, monotonic)
		});
		if current {
			Some(Authorization::until(None))
		} else {
			previous.map(|previous| Authorization::until(Some(previous.expiry)))
		}
	}
}
#[derive(Clone)]
pub(crate) struct Credentials {
	pub(crate) collector: Credential,
	pub(crate) reader: Credential,
	pub(crate) interest: Option<Credential>,
	pub(crate) legacy_shared: bool,
}
/// An audience's secret, from its file.
fn secret(path: &Path) -> Result<String> {
	use std::io::Read;
	let mut raw = String::new();
	File::open(path)
		.with_context(|| format!("cannot open the token file {}", path.display()))?
		.take(4097)
		.read_to_string(&mut raw)?;
	ensure!(
		raw.len() <= 4096,
		"the token file {} has more than 4,096 bytes",
		path.display()
	);
	Ok(raw.trim().to_owned())
}

fn check_secret(audience: &str, secret: &str) -> Result<()> {
	ensure!(
		(24..=4096).contains(&secret.len()) && secret.bytes().all(|b| b > 32 && b < 127),
		"the {audience} token must have 24 to 4,096 printable ASCII characters, without spaces"
	);
	Ok(())
}

impl Credentials {
	/// Accepts another collector secret, which only this process knows.
	pub(crate) fn accept_paired(&mut self) -> Result<HeaderValue> {
		let secret = Self::random()?;
		let mut header = HeaderValue::from_str(&format!("Bearer {secret}"))?;
		header.set_sensitive(true);
		self.collector.paired = Some(Credential::new(&secret).digest);
		Ok(header)
	}

	/// Tells the operator whether the development option for a shared token is in use.
	pub(crate) fn print_sharing(&self) {
		eprintln!(
			"{}",
			if self.legacy_shared {
				"warning: the collector and the readers use the same token, which is only meant for development"
			} else {
				"The collector and the readers have separate tokens"
			}
		);
	}

	fn random() -> Result<String> {
		use std::fmt::Write;
		let mut bytes = [0; 32];
		getrandom::fill(&mut bytes).map_err(|error| anyhow!("no random numbers: {error}"))?;
		Ok(bytes.iter().fold(String::new(), |mut text, byte| {
			let _infallible = write!(text, "{byte:02x}");
			text
		}))
	}

	/// The credentials of a commander that only a paired collector uploads for.
	pub(crate) fn for_paired(&self) -> Result<Self> {
		Ok(Self {
			collector: Credential::new(&Self::random()?),
			reader: self.reader,
			interest: None,
			legacy_shared: false,
		})
	}

	/// The credentials of another commander. Its collector uploads only its own
	/// journal, and the same readers read it.
	pub(crate) fn for_commander(&self, settings: &CommanderSettings) -> Result<Self> {
		let load = |audience, path: &Path| {
			let secret = secret(path)?;
			check_secret(audience, &secret)?;
			Ok::<_, anyhow::Error>(Credential::new(&secret))
		};
		Ok(Self {
			collector: load("collector", &settings.token_file)?,
			reader: self.reader,
			interest: settings
				.interest_token_file
				.as_deref()
				.map(|path| load("interest", path))
				.transpose()?,
			legacy_shared: false,
		})
	}

	/// A token that two commanders accept would not say whose journal it uploads.
	pub(crate) fn check_independent<'a>(all: impl IntoIterator<Item = &'a Self>) -> Result<()> {
		let mut seen = std::collections::BTreeSet::new();
		for (index, credentials) in all.into_iter().enumerate() {
			let own = [Some(credentials.collector), credentials.interest];
			// Every commander has the same readers.
			let reader = (index == 0 && !credentials.legacy_shared).then_some(credentials.reader);
			for credential in own.into_iter().chain([reader]).flatten() {
				let previous = credential.previous.map(|previous| previous.digest);
				for digest in [Some(credential.digest), previous].into_iter().flatten() {
					ensure!(
						seen.insert(digest),
						"every commander needs its own tokens in token_file and interest_token_file, which nobody else uses"
					);
				}
			}
		}
		Ok(())
	}

	pub(crate) fn new(
		collector: &str,
		reader: &str,
		interest: Option<&str>,
		allow_shared: bool,
	) -> Result<Self> {
		for (audience, secret) in [
			("collector", Some(collector)),
			("reader", Some(reader)),
			("interest", interest),
		] {
			if let Some(secret) = secret {
				check_secret(audience, secret)?;
			}
		}
		let legacy_shared = collector == reader;
		ensure!(
			!legacy_shared || allow_shared,
			"token_file and reader_token_file must contain different tokens"
		);
		ensure!(
			interest.is_none_or(|secret| secret != collector && secret != reader),
			"interest_token_file must contain another token than token_file and reader_token_file"
		);
		Ok(Self {
			collector: Credential::new(collector),
			reader: Credential::new(reader),
			interest: interest.map(Credential::new),
			legacy_shared,
		})
	}
	pub(crate) fn load(args: &Args) -> Result<Self> {
		ensure!(
			!args.allow_shared_credentials_for_development || args.bind.ip().is_loopback(),
			"allow_shared_credentials_for_development works only if bind is a loopback address, such as 127.0.0.1:8733"
		);
		let collector = secret(&args.token_file)?;
		let reader = if let Some(path) = &args.reader_token_file {
			secret(path)?
		} else {
			ensure!(
				args.allow_shared_credentials_for_development,
				"reader_token_file is required"
			);
			collector.clone()
		};
		let interest = args
			.interest_token_file
			.as_ref()
			.map(|path| secret(path))
			.transpose()?;
		let mut credentials = Self::new(
			&collector,
			&reader,
			interest.as_deref(),
			args.allow_shared_credentials_for_development,
		)?;
		if let Some(path) = &args.credential_overlap_file {
			overlap::load(&mut credentials, path)?;
		}
		Ok(credentials)
	}
}
