//! Build HTTP requests to Eddington's private reader API.
//!
//! Private reads, such as commander events, require a reader bearer token
//! obtained from the operator. This crate centralizes three client-side
//! safeguards: validate the server URL with [`server_url`], load the credential
//! with [`read_token_file`], and use [`client_builder`] to prevent redirects
//! from moving an authenticated request to an unexpected endpoint.
//!
//! The crate does not issue tokens, select a reader endpoint, contact the server,
//! validate authorization, or interpret responses. The caller controls request
//! paths, timeouts, proxies, query parameters, and response handling. Use a
//! reader token, not a collector or administrative credential. HTTPS is required
//! by default; the explicit development HTTP opt-in is only for a trusted
//! environment, because credentials and private data then travel unencrypted.
//!
//! # Example: construct a private reader request
//!
//! This example uses a temporary file with a synthetic token. Building the
//! request checks that its bearer value can be represented in an HTTP header;
//! it deliberately does not send the request or establish authentication.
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
//!
//! Handle [`ServerUrlError`] and [`TokenFileError`] before constructing requests.
//! Handle errors from reqwest's builder separately; a successfully loaded token
//! is not necessarily a valid bearer header. Redacted token debug output is not
//! a guarantee against disclosure by caller logs or request inspection.

use reqwest::{Client, ClientBuilder, Url};
use std::{fmt, fs::File, io, io::Read, path::Path};

/// Maximum raw credential file length, before trimming whitespace.
const MAX_TOKEN_BYTES: usize = 4096;

/// Why a configured server URL was rejected before any request was made.
///
/// Errors describe the rejected category rather than echoing the configured URL,
/// which might contain credentials.
#[derive(Debug, thiserror::Error)]
pub enum ServerUrlError {
	/// URL syntax was invalid; the source is the URL parser's error.
	#[error("invalid server URL")]
	Parse(
		/// The parser's reason, without the original configured URL.
		#[source]
		<Url as std::str::FromStr>::Err,
	),
	/// The URL included a username, password, query string, or fragment.
	#[error("server URL must not contain credentials, query or fragment")]
	PrivateComponents,
	/// The scheme was neither HTTPS nor explicitly opted-in HTTP.
	#[error("HTTPS required unless development HTTP is explicitly enabled")]
	Scheme,
}

/// Parses a server URL and enforces the reader transport policy.
///
/// `server` is an absolute URL which may have a path but must not include
/// credentials, a query, or a fragment. Build endpoint paths and query
/// parameters separately. [`Url::join`] with a path that starts with a slash
/// replaces any path of the server URL, so reject a server URL with a path if
/// the endpoints are joined that way.
///
/// If `allow_insecure_http` is false, only HTTPS passes; if true, HTTP is also
/// accepted. This opt-in does not restrict the host, verify that the network is
/// trusted, or weaken TLS verification.
///
/// Success means that syntax and policy checks passed, not that a server is
/// reachable or the bearer is authorized.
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
/// // Joining an absolute path drops the path of the server URL.
/// let server = server_url("https://example.test/prefix", false)?;
/// let endpoint = server.join("/v1/commander/events")?;
/// assert_eq!(endpoint.path(), "/v1/commander/events");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
/// Returns an error for an invalid URL, prohibited private components, or a
/// scheme disallowed by the selected transport policy.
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

/// Why a local credential file could not be used.
///
/// The file contents are not included in these errors. The caller can
/// distinguish a missing/unreadable file from an oversized or empty one.
#[derive(Debug, thiserror::Error)]
pub enum TokenFileError {
	/// Opening the path failed; the source is the filesystem error.
	#[error("cannot open token file")]
	Open(
		/// The operating system's file-open error.
		#[source]
		io::Error,
	),
	/// Reading failed or the bytes were not valid UTF-8.
	#[error("cannot read token file")]
	Read(
		/// The I/O error or an invalid-data error for non-UTF-8 input.
		#[source]
		io::Error,
	),
	/// More than 4096 raw bytes were present, including whitespace.
	#[error("token file exceeds 4096 bytes")]
	TooLarge,
	/// No token remained after trimming leading and trailing whitespace.
	#[error("token file is empty")]
	Empty,
}

/// An owned reader bearer token loaded from a bounded file.
///
/// The secret is intentionally absent from `Debug` output. The type does not
/// implement `Display`, because reqwest's `bearer_auth` accepts any `Display`
/// value and would then send the redacted placeholder as the credential. Pass
/// the borrowed value from [`Self::expose_secret`] directly to a request builder.
/// This is protection from incidental formatting, not encryption, memory
/// zeroization, or a guarantee that callers cannot log it.
pub struct ReaderToken(
	/// Trimmed credential text, kept private so access requires an explicit call.
	String,
);

impl ReaderToken {
	/// Borrows the actual secret for constructing an authorization header.
	///
	/// Use it only where a credential is necessary, such as reqwest's
	/// `bearer_auth`. Do not log, display, or put this string in a URL. Loading a
	/// token does not validate the syntax of an HTTP header or establish that
	/// the server will accept it.
	#[must_use]
	pub fn expose_secret(&self) -> &str {
		&self.0
	}
}

impl fmt::Debug for ReaderToken {
	/// Formats a fixed placeholder without inspecting or showing the secret.
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("[redacted]")
	}
}

/// Loads an owned bearer token from a local UTF-8 file.
///
/// Reads at most 4097 bytes to detect input exceeding the 4096-byte limit;
/// whitespace counts toward that limit. Trims leading and trailing whitespace,
/// allowing a normal trailing newline, and rejects an empty result. Internal
/// whitespace is not removed or validated as a header. The caller is responsible
/// for choosing and protecting the file and for constructing the actual request.
///
/// # Errors
/// Returns an error if the file cannot be opened or read, exceeds the byte
/// limit, contains invalid UTF-8, or has no token after trimming.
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

/// Creates a reqwest client builder that does not follow redirects.
///
/// A redirect may point somewhere other than the intended reader endpoint. The
/// client built with this policy surfaces the redirect response to the caller
/// rather than following it. That response is not an error: reqwest's
/// `error_for_status` rejects only 4xx and 5xx, so check that the status is a
/// success before using the body. Keep this policy when adding timeouts or other
/// client options.
///
/// Proxies configured in the environment still apply, as in any reqwest client.
/// A proxy can read the bearer token and the response of a plain HTTP request.
/// Call [`ClientBuilder::no_proxy`] if requests must not go through one.
///
/// The builder does not validate request URLs or add authentication; use
/// [`server_url`] and [`ReaderToken::expose_secret`] for those steps. Building or
/// using the client can still fail with ordinary reqwest errors.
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
