//! Helps a program send its reader token to the Eddington API safely.
//!
//! Private data, such as the events of a commander, needs a *reader token*. The operator
//! of the server makes one with `eddington admin create-token <file>`. A program that uses
//! it has three ways to give it away by mistake, and this crate has a guard for each:
//!
//! - [`server_url`] checks the address of the server, so that the token does not go over
//!   plain HTTP unless that is allowed.
//! - [`read_token_file`] loads the token as a [`ReaderToken`], which debug output does not
//!   show.
//! - [`client_builder`] makes a client that follows no redirects, so that a request does
//!   not end up at another address.
//!
//! The rest is up to the caller. This crate does not send anything, sets no time limit,
//! and does not check that the server accepts the token. Use a reader token, not that of
//! a collector or of the cache controller.
//!
//! This example builds a request with a made-up token, and does not send it.
//!
//! ```
//! use edd_reader_client::{client_builder, read_token_file, server_url};
//! use std::{fs, time::Duration};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let server = server_url("https://example.test", false)?;
//! let directory = tempfile::tempdir()?;
//! let token_path = directory.path().join("reader-token");
//! fs::write(&token_path, "synthetic-reader-token\n")?;
//! let token = read_token_file(&token_path)?;
//! let client = client_builder()
//!     .timeout(Duration::from_secs(5))
//!     .build()?;
//! let request = client
//!     .get(server.join("/v1/commander/events")?)
//!     .bearer_auth(token.expose_secret())
//!     .build()?;
//! assert_eq!(request.url().path(), "/v1/commander/events");
//! assert!(request.headers().contains_key(reqwest::header::AUTHORIZATION));
//! # Ok(())
//! # }
//! ```

use reqwest::{Client, ClientBuilder, Url};
use std::{fmt, fs::File, io, io::Read, path::Path};

/// The largest token file, with its whitespace.
const MAX_TOKEN_BYTES: usize = 4096;

/// Why [`server_url`] refused an address.
///
/// The message does not repeat the address, because it may contain a password.
#[derive(Debug, thiserror::Error)]
pub enum ServerUrlError {
	/// It is not a valid absolute URL.
	#[error("invalid server URL")]
	Parse(
		/// What is wrong with it.
		#[source]
		<Url as std::str::FromStr>::Err,
	),
	/// It has a user name, a password, a query or a fragment.
	#[error("server URL must not contain credentials, query or fragment")]
	PrivateComponents,
	/// It does not use HTTPS, or HTTP where that is allowed.
	#[error("HTTPS required unless development HTTP is explicitly enabled")]
	Scheme,
}

/// Reads the address of the server, and checks that it is safe for a token.
///
/// `server` is an absolute URL, such as `https://example.test`. It may have a path, but
/// no user name, password, query or fragment. The function does not connect.
///
/// `allow_insecure_http` also allows plain HTTP, to any host. The token and the answers
/// then travel unencrypted, so use it only in a network that you trust. It does not
/// weaken the checks of HTTPS.
///
/// Be careful when you add the path of a request: [`Url::join`] with a path that starts
/// with a slash drops the path of the server's address. If you add paths that way, refuse
/// an address that has one.
///
/// ```
/// use edd_reader_client::{server_url, ServerUrlError};
///
/// assert!(server_url("https://example.test", false).is_ok());
/// assert!(matches!(
///     server_url("http://example.test", false),
///     Err(ServerUrlError::Scheme)
/// ));
///
/// // This drops `/prefix`.
/// let server = server_url("https://example.test/prefix", false)?;
/// let endpoint = server.join("/v1/commander/events")?;
/// assert_eq!(endpoint.path(), "/v1/commander/events");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
/// Returns an error if the URL is invalid, has a part that is not allowed, or does not
/// use HTTPS and `allow_insecure_http` does not allow that.
pub fn server_url(server: &str, allow_insecure_http: bool) -> Result<Url, ServerUrlError> {
	let url = Url::parse(server).map_err(ServerUrlError::Parse)?;
	if !url.username().is_empty()
		|| url.password().is_some()
		|| url.query().is_some()
		|| url.fragment().is_some()
	{
		return Err(ServerUrlError::PrivateComponents);
	}
	if url.scheme() != "https" && !(url.scheme() == "http" && allow_insecure_http) {
		return Err(ServerUrlError::Scheme);
	}
	Ok(url)
}

/// Why [`read_token_file`] could not load a token.
///
/// The message shows nothing of what is in the file.
#[derive(Debug, thiserror::Error)]
pub enum TokenFileError {
	/// The file can't be opened, for example because it does not exist.
	#[error("cannot open token file")]
	Open(
		/// The error of the operating system.
		#[source]
		io::Error,
	),
	/// The file can't be read, or is not valid UTF-8.
	#[error("cannot read token file")]
	Read(
		/// The error of the operating system, or [`io::ErrorKind::InvalidData`] if the
		/// file is not valid UTF-8.
		#[source]
		io::Error,
	),
	/// The file has more than 4096 bytes, with its whitespace.
	#[error("token file exceeds 4096 bytes")]
	TooLarge,
	/// The file has nothing but whitespace.
	#[error("token file is empty")]
	Empty,
}

/// A reader token, from [`read_token_file`].
///
/// Debug output shows `[redacted]` instead of the token. This only protects against
/// showing it by accident: the token is not encrypted in memory, or erased afterwards.
///
/// The type has no `Display` on purpose. `reqwest` accepts everything with a `Display` as
/// the token of a request, and would send the text `[redacted]`. Give it the result of
/// [`expose_secret`](Self::expose_secret).
pub struct ReaderToken(
	/// The token without the whitespace around it.
	String,
);

impl ReaderToken {
	/// The token itself, to put into a request.
	///
	/// Pass it to [`bearer_auth`](reqwest::RequestBuilder::bearer_auth). Don't log it, and
	/// don't put it into a URL. If it has characters that a header can't have, building
	/// the request fails.
	#[must_use]
	pub fn expose_secret(&self) -> &str {
		&self.0
	}
}

impl fmt::Debug for ReaderToken {
	/// Writes `[redacted]`.
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("[redacted]")
	}
}

/// Loads a reader token from a file.
///
/// The file has only the token. Whitespace around it, such as a line break at the end, is
/// left out. The function does not check who else can read the file.
///
/// # Errors
/// Returns an error if the file can't be opened or read, has more than 4096 bytes, is not
/// valid UTF-8, or has no token.
pub fn read_token_file(path: &Path) -> Result<ReaderToken, TokenFileError> {
	let mut bytes = Vec::new();
	File::open(path)
		.map_err(TokenFileError::Open)?
		.take(MAX_TOKEN_BYTES as u64 + 1)
		.read_to_end(&mut bytes)
		.map_err(TokenFileError::Read)?;
	if bytes.len() > MAX_TOKEN_BYTES {
		return Err(TokenFileError::TooLarge);
	}
	let token = std::str::from_utf8(&bytes).map_err(|_not_utf8| {
		TokenFileError::Read(io::Error::new(
			io::ErrorKind::InvalidData,
			"stream did not contain valid UTF-8",
		))
	})?;
	let token = token.trim();
	if token.is_empty() {
		return Err(TokenFileError::Empty);
	}
	Ok(ReaderToken(token.into()))
}

/// Starts an HTTP client that does not follow redirects.
///
/// Add a time limit and other options, but don't set another rule for redirects.
///
/// If the server answers with a redirect, the caller gets that answer. It is not an error,
/// and [`error_for_status`](reqwest::Response::error_for_status) does not make it one. So
/// check that the status is a success before you use the body.
///
/// The client uses the proxies that the environment sets. With plain HTTP a proxy can read
/// the token and the answer. Call [`ClientBuilder::no_proxy`] to use none.
pub fn client_builder() -> ClientBuilder {
	Client::builder().redirect(reqwest::redirect::Policy::none())
}

#[cfg(test)]
mod tests {
	//! Synthetic transport-policy, credential-loading, and redaction checks.

	use super::*;
	use anyhow::Context;
	use std::time::Duration;
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	use tokio::net::TcpListener;

	/// Fake credential used to detect disclosure in debug and error output.
	const PLACEHOLDER: &str = "synthetic-reader-secret-46f723";

	/// Checks the full error chain and debug representation for the fake secret.
	fn assert_redacted(error: &anyhow::Error) {
		assert!(!format!("{error:#}").contains(PLACEHOLDER));
		assert!(!format!("{error:?}").contains(PLACEHOLDER));
	}

	/// Verifies rejected URL categories do not echo embedded secret text.
	#[test]
	fn rejects_url_credentials_queries_fragments_and_prohibited_schemes() {
		for server in [
			format!("https://reader:{PLACEHOLDER}@example.test"),
			format!("https://{PLACEHOLDER}@example.test"),
			format!("https://example.test?token={PLACEHOLDER}"),
			format!("https://example.test#{PLACEHOLDER}"),
		] {
			let error = server_url(&server, true).unwrap_err();
			assert!(matches!(error, ServerUrlError::PrivateComponents));
			assert_redacted(&anyhow::Error::new(error).context("configure upstream"));
		}
		for (server, allow_http) in [
			("ftp://example.test", true),
			("file:///tmp/reader", true),
			("http://example.test", false),
		] {
			assert!(matches!(
				server_url(server, allow_http),
				Err(ServerUrlError::Scheme)
			));
		}
		let error = server_url(&format!("https://[{PLACEHOLDER}"), false).unwrap_err();
		assert!(matches!(error, ServerUrlError::Parse(_)));
		assert_redacted(&anyhow::Error::new(error).context("configure upstream"));
	}

	/// Verifies the HTTPS default and explicit HTTP opt-in.
	#[test]
	fn allows_https_and_explicit_development_http() {
		server_url("https://example.test", false).unwrap();
		server_url("http://192.0.2.1:8733", true).unwrap();
	}

	/// Covers the exact raw-byte limit, trimming, and empty input.
	#[test]
	#[expect(
		clippy::manual_assert_eq,
		reason = "assertion failures must not display token contents"
	)]
	fn token_file_enforces_raw_byte_limit_and_trims() -> anyhow::Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join("reader-token");
		let at_limit = format!(
			" {PLACEHOLDER}{}",
			"\n".repeat(MAX_TOKEN_BYTES - PLACEHOLDER.len() - 1)
		);
		std::fs::write(&path, &at_limit)?;
		let token = read_token_file(&path)?;
		assert!(token.expose_secret() == PLACEHOLDER);
		assert!(!format!("{token:?}").contains(PLACEHOLDER));

		std::fs::write(&path, format!("{at_limit}\n"))?;
		let error = read_token_file(&path).unwrap_err();
		assert!(matches!(error, TokenFileError::TooLarge));
		assert_redacted(&anyhow::Error::new(error).context("load reader credential"));

		std::fs::write(&path, " \n\t")?;
		assert!(matches!(read_token_file(&path), Err(TokenFileError::Empty)));
		Ok(())
	}

	/// Separates invalid UTF-8 from header construction failure without disclosure.
	#[test]
	fn invalid_token_encoding_and_bearer_errors_are_redacted() -> anyhow::Result<()> {
		let dir = tempfile::tempdir()?;
		let path = dir.path().join("reader-token");
		let mut malformed = PLACEHOLDER.as_bytes().to_vec();
		malformed.push(0xff);
		std::fs::write(&path, malformed)?;
		let error = read_token_file(&path).unwrap_err();
		assert!(matches!(error, TokenFileError::Read(_)));
		assert_redacted(&anyhow::Error::new(error).context("load reader credential"));

		std::fs::write(&path, format!("{PLACEHOLDER}\ninvalid header"))?;
		let token = read_token_file(&path)?;
		let error = client_builder()
			.no_proxy()
			.build()?
			.get("https://example.test")
			.bearer_auth(token.expose_secret())
			.build()
			.context("build reader request")
			.unwrap_err();
		assert_redacted(&error);
		Ok(())
	}

	/// Opt-in loopback proof that redirect responses are returned rather than followed.
	#[tokio::test]
	#[ignore = "opens a loopback listener"]
	async fn client_returns_302_without_following_location() -> anyhow::Result<()> {
		let listener = TcpListener::bind("127.0.0.1:0").await?;
		let url = format!("http://{}/original", listener.local_addr()?);
		let client = client_builder()
			.no_proxy()
			.timeout(Duration::from_secs(3))
			.build()?;
		let fixture = async {
			let (socket, _) = listener.accept().await?;
			let mut socket = BufReader::new(socket);
			let mut line = String::new();
			loop {
				line.clear();
				assert_ne!(socket.read_line(&mut line).await?, 0);
				if line == "\r\n" {
					break;
				}
			}
			socket
				.get_mut()
				.write_all(b"HTTP/1.1 302 Found\r\nLocation: /redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
				.await
		};
		let (response, served) = tokio::time::timeout(Duration::from_secs(5), async {
			tokio::join!(client.get(&url).send(), fixture)
		})
		.await?;
		served?;
		let response = response?;
		assert_eq!(response.status(), reqwest::StatusCode::FOUND);
		assert_eq!(response.url().path(), "/original");
		assert_eq!(response.headers()[reqwest::header::LOCATION], "/redirected");
		Ok(())
	}
}
