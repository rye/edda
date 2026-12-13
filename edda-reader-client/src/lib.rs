//! Outbound HTTP setup for clients of the private reader API.

use reqwest::{Client, ClientBuilder, Url};
use std::{fmt, fs::File, io, io::Read, path::Path};

const MAX_TOKEN_BYTES: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum ServerUrlError {
	#[error("invalid server URL")]
	Parse(#[source] <Url as std::str::FromStr>::Err),
	#[error("server URL must not contain credentials, query or fragment")]
	PrivateComponents,
	#[error("HTTPS required unless development HTTP is explicitly enabled")]
	Scheme,
}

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

#[derive(Debug, thiserror::Error)]
pub enum TokenFileError {
	#[error("cannot open token file")]
	Open(#[source] io::Error),
	#[error("cannot read token file")]
	Read(#[source] io::Error),
	#[error("token file exceeds 4096 bytes")]
	TooLarge,
	#[error("token file is empty")]
	Empty,
}

pub struct ReaderToken(String);

impl ReaderToken {
	#[must_use]
	pub fn expose_secret(&self) -> &str {
		&self.0
	}
}

impl fmt::Debug for ReaderToken {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("[redacted]")
	}
}

impl fmt::Display for ReaderToken {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		fmt::Debug::fmt(self, f)
	}
}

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
	let token = std::str::from_utf8(&bytes).map_err(|_| {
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

pub fn client_builder() -> ClientBuilder {
	Client::builder().redirect(reqwest::redirect::Policy::none())
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::Context;
	use std::time::Duration;
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	use tokio::net::TcpListener;

	const PLACEHOLDER: &str = "synthetic-reader-secret-46f723";

	fn assert_redacted(error: &anyhow::Error) {
		assert!(!format!("{error:#}").contains(PLACEHOLDER));
		assert!(!format!("{error:?}").contains(PLACEHOLDER));
	}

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

	#[test]
	fn allows_https_and_explicit_development_http() {
		assert!(server_url("https://example.test", false).is_ok());
		assert!(server_url("http://192.0.2.1:8733", true).is_ok());
	}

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
		assert!(!format!("{token}").contains(PLACEHOLDER));

		std::fs::write(&path, format!("{at_limit}\n"))?;
		let error = read_token_file(&path).unwrap_err();
		assert!(matches!(error, TokenFileError::TooLarge));
		assert_redacted(&anyhow::Error::new(error).context("load reader credential"));

		std::fs::write(&path, " \n\t")?;
		assert!(matches!(read_token_file(&path), Err(TokenFileError::Empty)));
		Ok(())
	}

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

	#[tokio::test]
	#[ignore = "opens a loopback listener; run with the process lane or --include-ignored"]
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
