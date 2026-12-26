//! Asks a signed-in user to approve this collector, with the OAuth 2.0 device
//! authorization flow (RFC 8628), and keeps the credential that it gets.
use crate::{State, sync_directory};
use anyhow::{Context, Result, anyhow, bail};
use oauth2::{
	AuthType, ClientId, DeviceAuthorizationUrl, DeviceCodeErrorResponseType, RequestTokenError,
	Scope, StandardDeviceAuthorizationResponse, TokenResponse, TokenUrl, basic::BasicClient,
};
use std::{
	fs,
	io::Write,
	path::Path,
	time::{Duration, Instant},
};

const FILE: &str = "collector.credential";

/// Shows an address and a code, and waits until somebody has answered.
pub(crate) async fn pair(
	client: &reqwest::Client,
	server: &reqwest::Url,
	state: &State,
) -> Result<String> {
	let url = |path| Ok::<_, anyhow::Error>(server.join(path)?);
	let oauth = BasicClient::new(ClientId::new("eddington-collector".into()))
		.set_auth_type(AuthType::RequestBody)
		.set_device_authorization_url(DeviceAuthorizationUrl::from_url(url("/v1/collector/pair")?))
		.set_token_uri(TokenUrl::from_url(url("/v1/collector/token")?));
	let started: StandardDeviceAuthorizationResponse = oauth
		.exchange_device_code()
		.add_scope(Scope::new("upload".into()))
		.add_extra_param("collector", state.collector_id.as_str())
		.add_extra_param("installation", state.stream_id.as_str())
		.request_async(client)
		.await
		.map_err(|error| match error {
			RequestTokenError::ServerResponse(answer) => match answer.error().as_ref() {
				"accounts_off" => anyhow!("this server has no accounts, so set token_file"),
				"temporarily_unavailable" => {
					anyhow!("the server can't pair a collector now; try again in a few minutes")
				}
				other => anyhow!("the server refused to pair this collector: {other}"),
			},
			RequestTokenError::Parse(..) => {
				anyhow!("the server can't pair collectors: update it, or set token_file")
			}
			other => anyhow::Error::new(other).context("cannot reach the server to pair"),
		})?;
	let page = started.verification_uri();
	let code = started.user_code().secret();
	eprintln!(
		"\nTo pair this collector, open {}\nand enter the code {code}\n\nIt works for {} minutes. Approve it only for the collector {}.\n",
		page.as_str(),
		started.expires_in().as_secs() / 60,
		state.collector_id,
	);
	let deadline = Instant::now() + started.expires_in();
	loop {
		let left = deadline.saturating_duration_since(Instant::now());
		let answer = oauth
			.exchange_device_access_token(&started)
			.request_async(client, tokio::time::sleep, Some(left))
			.await;
		let refusal = match answer {
			Ok(token) => return Ok(token.access_token().secret().clone()),
			Err(RequestTokenError::ServerResponse(answer)) => answer,
			Err(error) => return Err(error).context("cannot pair this collector"),
		};
		match refusal.error() {
			DeviceCodeErrorResponseType::AccessDenied => {
				bail!("the collector was not approved")
			}
			DeviceCodeErrorResponseType::ExpiredToken => {
				bail!("the code has expired; start again to get a new one")
			}
			// The approval is still there.
			other if other.as_ref() == "temporarily_unavailable" && !left.is_zero() => {
				tokio::time::sleep(started.interval().max(Duration::from_secs(1))).await;
			}
			_ => bail!("the code no longer works; start again to get a new one"),
		}
	}
}

/// The credential of a paired collector.
pub(crate) fn load(state_dir: &Path) -> Result<Option<String>> {
	let path = state_dir.join(FILE);
	match fs::symlink_metadata(&path) {
		Ok(_) => crate::read_credential_file(&path).map(Some),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
		Err(error) => Err(error).context("cannot inspect the credential of the paired collector"),
	}
}

/// Writes it so that only the user of this program can read it.
pub(crate) fn save(state_dir: &Path, token: &str) -> Result<()> {
	let new = state_dir.join(format!("{FILE}.new"));
	match fs::remove_file(&new) {
		Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
		_ => {}
	}
	let mut options = fs::OpenOptions::new();
	options.write(true).create_new(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.mode(0o600);
	}
	let mut file = options
		.open(&new)
		.context("cannot store the credential in the state directory")?;
	#[cfg(windows)]
	restrict(&new)?;
	writeln!(file, "{token}")?;
	file.sync_all()?;
	drop(file);
	fs::rename(&new, state_dir.join(FILE))?;
	sync_directory(state_dir)
}

/// Removes all access and gives this user full control. The file's owner may be the
/// group of administrators, if the program was started as one.
#[cfg(windows)]
fn restrict(path: &Path) -> Result<()> {
	let root = std::env::var_os("SystemRoot").context("SystemRoot is not set")?;
	let program = |name| std::process::Command::new(Path::new(&root).join("System32").join(name));
	let user = program("whoami.exe")
		.args(["/user", "/fo", "csv", "/nh"])
		.output()
		.context("cannot run whoami to protect the credential")?;
	// "computer\user","S-1-5-21-…"
	let user = String::from_utf8_lossy(&user.stdout);
	let user = user.trim().rsplit(',').next().unwrap_or_default();
	let user = user.trim_matches('"');
	anyhow::ensure!(
		user.starts_with("S-1-"),
		"whoami did not name the user whose credential this is"
	);
	let grant = format!("*{user}:F");
	// A new file can have entries of its own, for the system and the administrators.
	// Only the reset removes those, and only the second command what is inherited.
	for change in [&["/reset"][..], &["/inheritance:r", "/grant:r", &grant]] {
		let output = program("icacls.exe").arg(path).args(change).output();
		let output = output.context("cannot run icacls to protect the credential")?;
		anyhow::ensure!(
			output.status.success(),
			"icacls could not protect the credential"
		);
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use axum::{Json, Router, http::StatusCode, routing::post};
	use serde_json::json;
	use std::sync::atomic::{AtomicUsize, Ordering};

	/// Pairs with a server that answers like this, one after another.
	async fn answered(answers: &'static [(u16, &'static str)]) -> Result<String> {
		static ASKED: AtomicUsize = AtomicUsize::new(0);
		ASKED.store(0, Ordering::Relaxed);
		let start = async || {
			Json(
				json!({"device_code": "d", "user_code": "BCDF-GHJK", "expires_in": 600,
				"verification_uri": "https://app.example.com/pair", "interval": 0}),
			)
		};
		let token = async move |form: String| {
			assert!(form.contains("client_id=eddington-collector"), "{form}");
			let (status, answer) = answers[ASKED.fetch_add(1, Ordering::Relaxed)];
			let body = if status == 200 {
				json!({"access_token": answer, "token_type": "Bearer"})
			} else {
				json!({"error": answer})
			};
			(StatusCode::from_u16(status).unwrap(), Json(body))
		};
		let router = Router::new()
			.route("/v1/collector/pair", post(start))
			.route("/v1/collector/token", post(token));
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		let server = format!("http://{}", listener.local_addr()?).parse()?;
		let serving = tokio::spawn(async move { axum::serve(listener, router).await });
		let paired = pair(&reqwest::Client::new(), &server, &State::default()).await;
		serving.abort();
		paired
	}

	#[tokio::test]
	async fn every_answer_has_a_clear_message() -> Result<()> {
		let token = answered(&[
			(400, "authorization_pending"),
			(503, "temporarily_unavailable"),
			(200, "the-token"),
		]);
		assert_eq!(token.await?, "the-token");
		for (code, message) in [
			(&[(400, "access_denied")], "not approved"),
			(&[(400, "expired_token")], "has expired"),
			(&[(400, "invalid_grant")], "no longer works"),
		] {
			let error = answered(code).await.unwrap_err();
			assert!(error.to_string().contains(message), "{error}");
		}
		Ok(())
	}

	#[test]
	fn a_credential_is_replaced_and_only_its_owner_reads_it() -> Result<()> {
		let directory = std::env::temp_dir().join(format!("edd-pair-{}", uuid::Uuid::new_v4()));
		fs::create_dir(&directory)?;
		assert_eq!(load(&directory)?, None);
		for token in ["a".repeat(43), "b".repeat(43)] {
			save(&directory, &token)?;
			assert_eq!(load(&directory)?, Some(token));
		}
		assert_eq!(fs::read_dir(&directory)?.count(), 1);
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let mode = fs::metadata(directory.join(FILE))?.permissions().mode();
			assert_eq!(mode & 0o777, 0o600);
		}
		#[cfg(windows)]
		{
			let output = std::process::Command::new("icacls")
				.arg(directory.join(FILE))
				.output()?;
			let list = String::from_utf8_lossy(&output.stdout);
			assert_eq!(list.matches(":(").count(), 1, "{list}");
		}
		fs::remove_dir_all(directory)?;
		Ok(())
	}
}
