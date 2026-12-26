//! Accounts in a real browser: the command line, the API and the dashboard
//! server run as processes, and Chrome holds a passkey made in software.
#![cfg(all(unix, feature = "services"))]
use anyhow::{Context, Result, bail, ensure};
use edd_test_support::TestDatabase;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
	net::TcpListener,
	path::{Path, PathBuf},
	process::Stdio,
	time::Duration,
};
use tokio::{
	net::TcpStream,
	process::{Child, Command},
	time::{sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

const SOON: Duration = Duration::from_secs(20);

struct Setup {
	database: TestDatabase,
	directory: tempfile::TempDir,
	config: PathBuf,
	origin: String,
}

/// A port that was free a moment ago.
fn free_port() -> Result<u16> {
	Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

impl Setup {
	async fn new() -> Result<Self> {
		let mut database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		let login = format!("{}_api", database.name());
		database.register_role_cleanup(vec![login.clone()])?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {login} LOGIN")))
			.execute(&mut db)
			.await?;
		let directory = tempfile::tempdir()?;
		for name in ["collector", "reader"] {
			let token = format!("synthetic-{name}-token-0123456789");
			std::fs::write(directory.path().join(format!("{name}.token")), token)?;
		}
		let (api, ui) = (free_port()?, free_port()?);
		let origin = format!("http://localhost:{ui}");
		let config = directory.path().join("eddington.toml");
		std::fs::write(
			&config,
			format!(
				"[reader]\nserver = 'http://127.0.0.1:{api}'\ntoken_file = 'reader.token'\n\
				[edd-ingest-api]\nbind = '127.0.0.1:{api}'\ndata_dir = 'data'\n\
				token_file = 'collector.token'\nreader_token_file = 'reader.token'\n\
				collector_id = 'synthetic'\n\
				[edd-ingest-api.accounts]\ndatabase = '{}'\nuser = '{login}'\n\
				domain = 'localhost'\norigin = '{origin}'\n\
				[edd-ui]\nbind = '127.0.0.1:{ui}'\n",
				database.name()
			),
		)?;
		Ok(Self {
			database,
			directory,
			config,
			origin,
		})
	}

	fn command(&self, component: &str) -> Command {
		let mut command = Command::new(env!("CARGO_BIN_EXE_eddington"));
		command
			.arg(component)
			.arg("--config")
			.arg(&self.config)
			.current_dir(self.directory.path())
			.stdin(Stdio::null())
			.kill_on_drop(true);
		command
	}

	async fn accounts(&self, words: &[&str]) -> Result<String> {
		let output = self
			.command("accounts")
			.args(words)
			// The connection's other settings come from the environment.
			.env(
				"DATABASE_URL",
				format!("postgres:///{}", self.database.name()),
			)
			.output()
			.await?;
		ensure!(
			output.status.success(),
			"accounts {words:?}: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		Ok(String::from_utf8(output.stdout)?.trim().to_owned())
	}

	async fn start(&self, component: &str, address: &str) -> Result<Child> {
		let mut child = self
			.command(component)
			.stdout(Stdio::null())
			.stderr(Stdio::inherit())
			.spawn()?;
		timeout(SOON, async {
			while TcpStream::connect(address).await.is_err() {
				if let Some(status) = child.try_wait()? {
					bail!("{component} stopped: {status}");
				}
				sleep(Duration::from_millis(50)).await;
			}
			Ok(())
		})
		.await
		.with_context(|| format!("{component} did not start"))??;
		Ok(child)
	}
}

fn chrome() -> Result<PathBuf> {
	let known = [
		"/usr/bin/google-chrome",
		"/usr/bin/chromium",
		"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
	];
	std::env::var_os("EDDINGTON_TEST_CHROME")
		.into_iter()
		.map(PathBuf::from)
		.chain(known.map(PathBuf::from))
		.find(|path| path.is_file())
		.context("this test needs Chrome: install it, or set EDDINGTON_TEST_CHROME to its path")
}

/// One page of a headless Chrome, driven over the `DevTools` protocol.
struct Page {
	socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
	last: u64,
	_browser: Child,
}

impl Page {
	async fn open(profile: &Path) -> Result<Self> {
		let browser = Command::new(chrome()?)
			.args([
				"--headless=new",
				"--remote-debugging-port=0",
				"--no-first-run",
				"--no-default-browser-check",
				"--disable-background-networking",
				"--use-mock-keychain",
				"--no-sandbox",
			])
			.arg(format!("--user-data-dir={}", profile.display()))
			.arg("about:blank")
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::null())
			.kill_on_drop(true)
			.spawn()?;
		let port = profile.join("DevToolsActivePort");
		let port = timeout(SOON, async {
			loop {
				if let Ok(text) = std::fs::read_to_string(&port)
					&& let Some(line) = text.lines().next().filter(|_| text.contains('\n'))
				{
					return line.to_owned();
				}
				sleep(Duration::from_millis(50)).await;
			}
		})
		.await
		.context("Chrome did not start")?;
		let pages: Value = reqwest::Client::builder()
			.no_proxy()
			.build()?
			.get(format!("http://127.0.0.1:{port}/json/list"))
			.send()
			.await?
			.json()
			.await?;
		let address = pages
			.as_array()
			.into_iter()
			.flatten()
			.find(|page| page["type"] == "page")
			.and_then(|page| page["webSocketDebuggerUrl"].as_str())
			.context("Chrome has no page")?;
		let (socket, _) = connect_async(address).await?;
		Ok(Self {
			socket,
			last: 0,
			_browser: browser,
		})
	}

	async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
		self.last += 1;
		let request = json!({"id": self.last, "method": method, "params": &params});
		self.socket
			.send(Message::Text(request.to_string().into()))
			.await?;
		timeout(SOON, async {
			while let Some(message) = self.socket.next().await {
				let Message::Text(text) = message? else {
					continue;
				};
				let mut answer: Value = serde_json::from_str(&text)?;
				if answer["id"] == self.last {
					ensure!(answer["error"].is_null(), "{method}: {}", answer["error"]);
					return Ok(answer["result"].take());
				}
			}
			bail!("Chrome closed the page")
		})
		.await
		.with_context(|| format!("{method} took too long: {params}"))?
	}

	/// Runs a script as if the user had just clicked.
	async fn run(&mut self, script: &str) -> Result<Value> {
		let mut answer = self
			.call(
				"Runtime.evaluate",
				json!({"expression": script, "awaitPromise": true, "returnByValue": true,
					"userGesture": true}),
			)
			.await?;
		ensure!(
			answer["exceptionDetails"].is_null(),
			"{script}: {}",
			answer["exceptionDetails"]
		);
		Ok(answer["result"]["value"].take())
	}

	async fn go(&mut self, address: &str) -> Result<()> {
		self.call("Page.navigate", json!({"url": address})).await?;
		Ok(())
	}

	async fn text(&mut self) -> Result<String> {
		let text = self.run("document.body?.innerText ?? ''").await?;
		Ok(text.as_str().unwrap_or_default().to_owned())
	}

	async fn shows(&mut self, wanted: &str) -> Result<()> {
		let mut text = String::new();
		for _ in 0..200 {
			text = self.text().await?;
			if text.contains(wanted) {
				return Ok(());
			}
			sleep(Duration::from_millis(50)).await;
		}
		bail!("the page never showed {wanted:?}: {text}")
	}

	async fn click(&mut self, button: &str) -> Result<()> {
		self.shows(button).await?;
		let script = format!(
			"(() => {{ const found = [...document.querySelectorAll('button')]
				.find(button => button.innerText === {} && !button.disabled);
				found?.click(); return Boolean(found); }})()",
			json!(button)
		);
		for _ in 0..200 {
			if self.run(&script).await? == true {
				return Ok(());
			}
			sleep(Duration::from_millis(50)).await;
		}
		bail!("no enabled button {button:?}")
	}

	/// The status that the page gets for a request of its own.
	async fn status(&mut self, path: &str) -> Result<Value> {
		self.run(&format!(
			"fetch({}).then(answer => answer.status)",
			json!(path)
		))
		.await
	}

	async fn add_authenticator(&mut self) -> Result<String> {
		let options = json!({"options": {
			"protocol": "ctap2", "transport": "internal", "hasResidentKey": true,
			"hasUserVerification": true, "isUserVerified": true,
			"automaticPresenceSimulation": true,
		}});
		let added = self
			.call("WebAuthn.addVirtualAuthenticator", options)
			.await?;
		Ok(added["authenticatorId"]
			.as_str()
			.context("an authenticator")?
			.to_owned())
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database and Chrome"]
async fn a_new_user_enrolls_signs_in_and_can_be_shut_out() -> Result<()> {
	const NATIVE: &str = "/v1/dashboard/galaxy/explorer";
	const PROXIED: &str = "/v1/dashboard/eddn/capture";
	let setup = Setup::new().await?;
	setup.accounts(&["install"]).await?;
	let link = setup
		.accounts(&["add", "pilot@example.com", "Test pilot"])
		.await?;
	assert!(link.starts_with(&format!("{}/enroll#", setup.origin)));
	let config: toml::Table = std::fs::read_to_string(&setup.config)?.parse()?;
	let address = |component: &str| config[component]["bind"].as_str().unwrap_or_default();
	let _api = setup.start("ingest-api", address("edd-ingest-api")).await?;
	let _ui = setup.start("ui", address("edd-ui")).await?;

	let mut page = Page::open(&setup.directory.path().join("chrome")).await?;
	page.call("WebAuthn.enable", json!({})).await?;
	let authenticator = page.add_authenticator().await?;
	page.go(&setup.origin).await?;
	page.shows("Sign in with a passkey").await?;
	for path in [NATIVE, PROXIED] {
		assert_eq!(page.status(path).await?, 401, "{path}");
	}

	page.go(&link).await?;
	page.click("Create passkey").await?;
	page.shows("pilot@example.com").await?;
	assert_eq!(
		page.run("location.pathname + location.hash").await?,
		"/account"
	);
	for path in [NATIVE, PROXIED] {
		assert_eq!(page.status(path).await?, 200, "{path}");
	}
	assert_eq!(
		page.run("document.cookie").await?,
		"",
		"scripts must not see the session"
	);
	page.go(&link).await?;
	page.click("Create passkey").await?;
	page.shows("This link has been used").await?;

	page.go(&format!("{}/account", setup.origin)).await?;
	page.click("Sign out").await?;
	page.shows("Sign in with a passkey").await?;
	assert_eq!(page.status(PROXIED).await?, 401);
	page.click("Sign in with a passkey").await?;
	page.shows("pilot@example.com").await?;

	// A second device, after which the first passkey can go.
	page.call(
		"WebAuthn.removeVirtualAuthenticator",
		json!({"authenticatorId": authenticator}),
	)
	.await?;
	page.add_authenticator().await?;
	page.click("Add a passkey").await?;
	page.shows("Added ").await?;
	let listed = setup.accounts(&["list"]).await?;
	assert!(listed.contains("2 passkeys\t1 sessions"), "{listed}");

	setup.accounts(&["disable", "pilot@example.com"]).await?;
	assert_eq!(page.status(PROXIED).await?, 401);
	page.go(&setup.origin).await?;
	page.click("Sign in with a passkey").await?;
	page.shows("This passkey was not accepted").await?;
	Ok(())
}
