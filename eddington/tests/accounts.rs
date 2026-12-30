//! Accounts in a real browser: the command line, the API and the dashboard
//! server run as processes, and Chrome holds a passkey made in software.
#![cfg(all(unix, feature = "services"))]
use anyhow::{Context, Result, bail, ensure};
use edd_test_support::{MailServer, TestDatabase};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
	net::TcpListener,
	path::{Path, PathBuf},
	process::Stdio,
	sync::atomic::{AtomicU32, Ordering},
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
	mail: MailServer,
	directory: tempfile::TempDir,
	config: PathBuf,
	login: String,
	/// Of the API and the dashboard.
	ports: (u16, u16),
}

/// Stops servers that `serve` started, so that others can take their ports.
async fn stop(servers: [Child; 2]) -> Result<()> {
	for mut server in servers {
		server.kill().await?;
	}
	Ok(())
}

/// A free port, another one at each call. It is below the ports that a system
/// hands out to programs that ask for any, such as Chrome. One of those would
/// otherwise take it before the server does, and answer in its place.
fn free_port() -> Result<u16> {
	static NEXT: AtomicU32 = AtomicU32::new(0);
	const PER_PROCESS: u32 = 20;
	// Tests that run at the same time have process ids close to each other.
	let first = 10_000 + std::process::id() % 1_000 * PER_PROCESS;
	loop {
		let number = NEXT.fetch_add(1, Ordering::Relaxed);
		ensure!(number < PER_PROCESS, "no port from {first} on is free");
		let port = u16::try_from(first + number)?;
		if TcpListener::bind(("127.0.0.1", port)).is_ok() {
			return Ok(port);
		}
	}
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
		let mail = MailServer::start().await?;
		let directory = tempfile::tempdir()?;
		for name in ["collector", "reader"] {
			let token = format!("synthetic-{name}-token-0123456789");
			std::fs::write(directory.path().join(format!("{name}.token")), token)?;
		}
		let setup = Self {
			config: directory.path().join("eddington.toml"),
			ports: (free_port()?, free_port()?),
			database,
			mail,
			directory,
			login,
		};
		setup.configure("localhost", None)?;
		Ok(setup)
	}

	fn origin(&self, domain: &str) -> String {
		format!("http://{domain}:{}", self.ports.1)
	}

	/// Writes the settings for a sign-in domain, and the one it replaces.
	fn configure(&self, domain: &str, earlier: Option<&str>) -> Result<()> {
		let (api, ui) = self.ports;
		let earlier = earlier.map_or_else(String::new, |earlier| {
			format!(
				"earlier = [{{ domain = '{earlier}', origin = '{}' }}]\n",
				self.origin(earlier)
			)
		});
		std::fs::write(
			&self.config,
			format!(
				"[reader]\nserver = 'http://127.0.0.1:{api}'\ntoken_file = 'reader.token'\n\
				[edd-ingest-api]\nbind = '127.0.0.1:{api}'\ndata_dir = 'data'\n\
				token_file = 'collector.token'\nreader_token_file = 'reader.token'\n\
				collector_id = 'synthetic'\n\
				[edd-ingest-api.accounts]\ndatabase = '{}'\nuser = '{}'\n\
				domain = '{domain}'\norigin = '{}'\n{earlier}\
				[edd-ingest-api.accounts.mail]\nserver = '127.0.0.1'\nport = {}\n\
				security = 'none'\nfrom = 'Eddington <no-reply@example.com>'\n\
				[edd-ui]\nbind = '127.0.0.1:{ui}'\n",
				self.database.name(),
				self.login,
				self.origin(domain),
				self.mail.port()
			),
		)?;
		Ok(())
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
		let mut command = self.command("accounts");
		command.args(words).env_remove("DATABASE_URL");
		if words == ["install"] {
			// The connection's other settings come from the environment.
			let url = format!("postgres:///{}", self.database.name());
			command.env("DATABASE_URL", url);
		}
		let output = command.output().await?;
		ensure!(
			output.status.success(),
			"accounts {words:?}: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		Ok(String::from_utf8(output.stdout)?.trim().to_owned())
	}

	fn log(&self, component: &str) -> PathBuf {
		self.directory.path().join(format!("{component}.log"))
	}

	/// Starts the API and the dashboard.
	async fn serve(&self) -> Result<[Child; 2]> {
		let config: toml::Table = std::fs::read_to_string(&self.config)?.parse()?;
		let address = |component: &str| config[component]["bind"].as_str().unwrap_or_default();
		Ok([
			self.start("ingest-api", address("edd-ingest-api")).await?,
			self.start("ui", address("edd-ui")).await?,
		])
	}

	async fn start(&self, component: &str, address: &str) -> Result<Child> {
		let mut child = self
			.command(component)
			.stdout(Stdio::null())
			.stderr(std::fs::File::create(self.log(component))?)
			.spawn()?;
		timeout(SOON, async {
			while TcpStream::connect(address).await.is_err() {
				if let Some(status) = child.try_wait()? {
					let log = std::fs::read_to_string(self.log(component))?;
					bail!("{component} stopped: {status}\n{log}");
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

	/// Enters text in the field with this label, as React expects it.
	async fn fill(&mut self, label: &str, text: &str) -> Result<()> {
		self.shows(label).await?;
		let script = format!(
			"(() => {{ const field = [...document.querySelectorAll('label')]
				.find(label => label.innerText.trim() === {})?.querySelector('input:enabled');
				if (!field) return false;
				Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(field, {});
				field.dispatchEvent(new Event('input', {{ bubbles: true }})); return true; }})()",
			json!(label),
			json!(text)
		);
		ensure!(
			self.run(&script).await? == true,
			"no enabled field {label:?}"
		);
		Ok(())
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
	const PROXIED: &str = "/v1/dashboard/galaxy/density";
	const ADMINISTRATORS: &str = "/v1/dashboard/eddn/capture";
	let setup = Setup::new().await?;
	setup.accounts(&["install"]).await?;
	let link = setup
		.accounts(&["add", "pilot@example.com", "Test pilot"])
		.await?;
	assert!(link.starts_with(&format!("{}/enroll#", setup.origin("localhost"))));
	let _servers = setup.serve().await?;

	let mut page = Page::open(&setup.directory.path().join("chrome")).await?;
	page.call("WebAuthn.enable", json!({})).await?;
	let authenticator = page.add_authenticator().await?;
	page.go(&setup.origin("localhost")).await?;
	page.shows("Sign in with a passkey").await?;
	for path in [NATIVE, PROXIED, ADMINISTRATORS] {
		assert_eq!(page.status(path).await?, 401, "{path}");
	}

	page.go(&link).await?;
	page.click("Create passkey").await?;
	page.shows("Where you're signed in").await?;
	assert_eq!(
		page.run("location.pathname + location.hash").await?,
		"/account"
	);
	for path in [NATIVE, PROXIED] {
		assert_eq!(page.status(path).await?, 200, "{path}");
	}
	assert_eq!(page.status(ADMINISTRATORS).await?, 403);
	assert_eq!(
		page.run("document.cookie").await?,
		"",
		"scripts must not see the session"
	);
	page.go(&link).await?;
	page.shows("This link has been used").await?;

	page.go(&format!("{}/account", setup.origin("localhost")))
		.await?;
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
	page.go(&setup.origin("localhost")).await?;
	page.click("Sign in with a passkey").await?;
	page.shows("This passkey was not accepted").await?;
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database and Chrome"]
async fn links_by_email_invite_recover_and_confirm_an_address() -> Result<()> {
	let setup = Setup::new().await?;
	setup.accounts(&["install"]).await?;
	let first = setup
		.accounts(&["add", "admin@example.com", "Admin", "--admin"])
		.await?;
	let _servers = setup.serve().await?;
	let mut admin = Page::open(&setup.directory.path().join("admin")).await?;
	let mut user = Page::open(&setup.directory.path().join("user")).await?;
	for page in [&mut admin, &mut user] {
		page.call("WebAuthn.enable", json!({})).await?;
	}
	admin.add_authenticator().await?;
	admin.go(&first).await?;
	admin.click("Create passkey").await?;
	admin.shows("People").await?;
	// Browsers would wait for someone to answer.
	admin.run("window.confirm = () => true").await?;

	admin.fill("Address", "pilot@example.com").await?;
	admin.fill("Name of the person", "Test pilot").await?;
	admin.click("Send invite").await?;
	admin.shows("Sent a link to pilot@example.com").await?;
	let mail = setup.mail.next().await?;
	let page = format!("{}/enroll#", setup.origin("localhost"));
	let invite = mail.word(&page).context("an invite")?.to_owned();
	let lost = user.add_authenticator().await?;
	user.go(&invite).await?;
	user.shows("This is for Test pilot, pilot@example.com")
		.await?;
	user.click("Create passkey").await?;
	user.shows("Where you're signed in").await?;

	user.call(
		"WebAuthn.removeVirtualAuthenticator",
		json!({"authenticatorId": lost}),
	)
	.await?;
	user.add_authenticator().await?;
	admin
		.go(&format!("{}/account", setup.origin("localhost")))
		.await?;
	admin.shows("pilot@example.com").await?;
	admin.run("window.confirm = () => true").await?;
	admin
		.run("[...document.querySelectorAll('tr')].find(row => row.innerText.includes('pilot@')).querySelector('button').click()")
		.await?;
	admin.shows("Sent a link to pilot@example.com").await?;
	let mail = setup.mail.next().await?;
	let recover = mail.word(&page).context("a recovery link")?.to_owned();
	user.go(&recover).await?;
	user.shows("Get back into your account").await?;
	user.click("Create passkey").await?;
	user.shows("You're back in").await?;
	let notice = setup.mail.next().await?;
	assert_eq!(notice.to, "pilot@example.com");

	user.fill("New address", "moved@example.com").await?;
	user.click("Change address").await?;
	let mail = setup.mail.next().await?;
	assert_eq!(mail.to, "moved@example.com");
	let page = format!("{}/confirm#", setup.origin("localhost"));
	let confirm = mail.word(&page).context("a link to confirm")?.to_owned();
	user.go(&confirm).await?;
	user.click("Use this address").await?;
	user.shows("Your address is now moved@example.com").await?;
	assert_eq!(setup.mail.next().await?.to, "pilot@example.com");
	admin
		.go(&format!("{}/account", setup.origin("localhost")))
		.await?;
	admin.shows("moved@example.com").await?;
	admin.run("window.confirm = () => true").await?;
	assert!(!user.text().await?.contains("Make administrator"));
	admin.click("Make administrator").await?;
	admin.shows("Test pilot is an administrator").await?;
	let listed = setup.accounts(&["list"]).await?;
	assert!(
		listed.contains("moved@example.com\tTest pilot\tadmin\t2 passkeys\t1 sessions"),
		"{listed}"
	);
	setup
		.accounts(&["remove-admin", "moved@example.com"])
		.await?;
	let history = setup.accounts(&["history"]).await?;
	let latest = history.lines().next().unwrap_or_default();
	assert!(
		latest.contains("moved@example.com\tadmin_removed\tby operator"),
		"{history}"
	);

	for component in ["ingest-api", "ui"] {
		let log = std::fs::read_to_string(setup.log(component))?;
		for link in [&first, &invite, &recover, &confirm] {
			let (_, token) = link.split_once('#').context("a token")?;
			assert!(!log.contains(token), "{component} logged a token");
		}
	}
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database and Chrome"]
async fn an_account_moves_to_a_new_domain() -> Result<()> {
	const OLD: &str = "old.localhost";
	const NEW: &str = "new.localhost";
	let setup = Setup::new().await?;
	let [old, new] = [OLD, NEW].map(|domain| format!("{}/account", setup.origin(domain)));
	setup.configure(OLD, None)?;
	setup.accounts(&["install"]).await?;
	let servers = setup.serve().await?;
	let mut pages = Vec::new();
	for (email, name) in [("one@example.com", "One"), ("two@example.com", "Two")] {
		let link = setup.accounts(&["add", email, name]).await?;
		let mut page = Page::open(&setup.directory.path().join(name)).await?;
		page.call("WebAuthn.enable", json!({})).await?;
		page.add_authenticator().await?;
		page.go(&link).await?;
		page.click("Create passkey").await?;
		page.shows("Where you're signed in").await?;
		pages.push(page);
	}
	let [mut moves, mut stays]: [Page; 2] = pages.try_into().ok().context("two browsers")?;
	stop(servers).await?;

	setup.configure(NEW, Some(OLD))?;
	let servers = setup.serve().await?;
	moves.go(&old).await?;
	moves.click("Move my account").await?;
	moves.shows("Move your account here").await?;
	moves.shows("This is for One, one@example.com").await?;
	assert_eq!(moves.run("location.origin").await?, setup.origin(NEW));
	moves.click("Create passkey").await?;
	moves.click("Sign in with a passkey").await?;
	moves.shows("Where you're signed in").await?;
	assert!(!moves.text().await?.contains("Eddington has moved"));
	assert_eq!(setup.mail.next().await?.to, "one@example.com");

	// Until the earlier domain is gone, its passkey still opens the same account.
	moves.go(&old).await?;
	moves.shows("Open the new address").await?;
	moves.click("Sign out").await?;
	moves.click("Sign in with a passkey").await?;
	moves.shows("one@example.com").await?;
	let listed = setup.accounts(&["list"]).await?;
	assert!(
		listed.contains("one@example.com\tOne\tuser\t2 passkeys"),
		"{listed}"
	);
	stop(servers).await?;

	setup.configure(NEW, None)?;
	let _servers = setup.serve().await?;
	moves.go(&new).await?;
	moves.shows("Where you're signed in").await?;
	for page in [&mut moves, &mut stays] {
		page.go(&old).await?;
		page.click("Sign in with a passkey").await?;
		page.shows("Open the dashboard at its sign-in address")
			.await?;
	}
	let link = setup.accounts(&["link", "two@example.com"]).await?;
	assert!(link.starts_with(&setup.origin(NEW)));
	stays.go(&link).await?;
	stays.click("Create passkey").await?;
	stays.shows("two@example.com").await?;
	stays.shows("Where you're signed in").await?;
	Ok(())
}
