//! The real collector against the API. Build it first: `cargo build -p eddington`.
use super::tests::Setup;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
	fs::{self, OpenOptions},
	io::Write,
	path::PathBuf,
	process::Stdio,
};
use tokio::{
	io::{AsyncBufReadExt, BufReader},
	process::Command,
	task::JoinHandle,
};

#[path = "../../../edd-test-support/src/eddington.rs"]
mod eddington;

struct Pc {
	setup: Setup,
	folder: PathBuf,
	server: String,
	serving: JoinHandle<()>,
}

impl Drop for Pc {
	fn drop(&mut self) {
		self.serving.abort();
	}
}

fn named(event: &str, name: &str, id: &str) -> Value {
	let key = if event == "LoadGame" {
		"Commander"
	} else {
		"Name"
	};
	json!({"timestamp": "2026-05-10T00:00:00Z", "event": event, "FID": id, key: name})
}

fn visit(system: &str) -> Value {
	json!({"timestamp": "2026-05-10T00:00:00Z", "event": "Location", "StarSystem": system,
		"SystemAddress": 7, "StarPos": [1, 2, 3]})
}

impl Pc {
	async fn new() -> Result<Self> {
		let setup = Setup::new().await?;
		let folder = setup.directory.0.join("pc");
		fs::create_dir_all(folder.join("journals"))?;
		fs::write(folder.join("token"), super::tests::TOKEN_FILE)?;
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		let server = format!("http://{}", listener.local_addr()?);
		let router = setup.router.clone();
		let serving = tokio::spawn(async move {
			let _stopped = axum::serve(listener, router).await;
		});
		Ok(Self {
			setup,
			folder,
			server,
			serving,
		})
	}

	fn play(&self, day: u32, lines: &[Value]) -> Result<()> {
		let name = format!("journals/Journal.2026-05-{day}T000000.01.log");
		let mut file = OpenOptions::new()
			.create(true)
			.append(true)
			.open(self.folder.join(name))?;
		for line in lines {
			writeln!(file, "{line}")?;
		}
		Ok(())
	}

	fn command(&self, option: &str) -> Command {
		let mut command = Command::from(eddington::command("collector"));
		command
			.args(["--allow-insecure-http", "--collector-id", "game-pc", option])
			.args(["--server", &self.server, "--token-file"])
			.arg(self.folder.join("token"))
			.arg("--journal-dir")
			.arg(self.folder.join("journals"))
			.arg("--state-dir")
			.arg(self.folder.join("state"))
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::piped())
			.kill_on_drop(true);
		command
	}

	/// Sends everything, and returns what the collector says.
	async fn once(&self) -> Result<(bool, String)> {
		let output = self.command("--once").output().await?;
		let text = String::from_utf8(output.stderr)?;
		ensure!(
			!text.contains(super::tests::TOKEN_FILE),
			"a credential was printed"
		);
		Ok((output.status.success(), text))
	}

	async fn send(&self) -> Result<String> {
		let (is_ok, text) = self.once().await?;
		ensure!(is_ok, "{text}");
		Ok(text)
	}

	/// Starts pairing, answers for the code that the collector shows, and returns
	/// whether it worked and the last thing that it said.
	async fn pair(&self, approve: bool) -> Result<(bool, String)> {
		let mut child = self.command("--pair").spawn()?;
		let mut lines = BufReader::new(child.stderr.take().context("stderr")?).lines();
		let code = loop {
			let line = lines.next_line().await?.context("no code was shown")?;
			if let Some((_, code)) = line.split_once("enter the code ") {
				break code.to_owned();
			}
		};
		let asked = json!({"code": code});
		let shown = self.setup.user("POST", "/v1/account/pairing", &asked);
		ensure!(shown.await?.1["name"] == "game-pc");
		let answer = json!({"code": code, "approve": approve});
		let path = "/v1/account/pairing/answer";
		ensure!(self.setup.user("POST", path, &answer).await?.0 == 204);
		let mut last = String::new();
		while let Some(line) = lines.next_line().await? {
			if !line.is_empty() {
				last = line;
			}
		}
		Ok((child.wait().await?.success(), last))
	}

	async fn context(&self, commander: &str) -> Result<Value> {
		let path = format!("/v1/commander/context?commander={commander}");
		let answer = self.setup.read(&path, super::tests::READER).await?;
		ensure!(answer.0 == 200, "{}", answer.1);
		Ok(answer.1)
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn an_existing_collector_is_paired_and_keeps_two_commanders_apart() -> Result<()> {
	let pc = Pc::new().await?;
	pc.play(
		10,
		&[
			json!({"event": "Fileheader"}),
			named("Commander", "Jameson", "F1"),
		],
	)?;
	pc.play(10, &[visit("Alpha")])?;
	pc.send().await?;
	let before = pc.context("local").await?;
	assert_eq!(before["received_through"], 3, "{before}");

	// It has not sent these when it is paired.
	pc.play(10, &[visit("Alpha"), json!({"event": "Shutdown"})])?;
	pc.play(
		11,
		&[
			json!({"event": "Fileheader"}),
			named("Commander", "Second", "F2"),
			named("LoadGame", "Second", "F2"),
			visit("Beta"),
		],
	)?;
	let (is_ok, said) = pc.pair(false).await?;
	assert!(!is_ok && said.contains("not approved"), "{said}");
	let (is_ok, said) = pc.pair(true).await?;
	assert!(is_ok && said.contains("paired"), "{said}");

	let said = pc.send().await?;
	assert!(said.contains("commander Second (F2) is new"), "{said}");
	assert!(said.contains("https://app.example.com/account"), "{said}");
	let after = pc.context("local").await?;
	assert_eq!(after["received_through"], 5, "{after}");
	assert_eq!(after["transport_gap"], false);
	assert_eq!(pc.setup.system("local").await?, "Alpha");

	pc.setup.accept().await?;
	pc.send().await?;
	let list = pc
		.setup
		.read("/v1/commanders", super::tests::READER)
		.await?
		.1;
	assert_eq!(list["commanders"][1]["name"], "Second", "{list}");
	let second = list["commanders"][1]["id"].as_str().context("an ID")?;
	assert_eq!(pc.setup.system(second).await?, "Beta");
	assert_eq!(pc.context(second).await?["received_through"], 4);

	// Both play on in one file, and each event goes to whoever was active.
	pc.play(11, &[visit("Gamma"), named("Commander", "Jameson", "F1")])?;
	pc.play(11, &[visit("Alpha"), named("Commander", "Second", "F2")])?;
	pc.send().await?;
	let (one, two) = (pc.context("local").await?, pc.context(second).await?);
	assert_eq!(
		(&one["received_through"], &two["received_through"]),
		(&json!(7), &json!(6))
	);
	assert_eq!(pc.setup.system("local").await?, "Alpha");
	assert_eq!(pc.setup.system(second).await?, "Gamma");

	// The next upload after the credential was revoked fails, and loses nothing.
	pc.setup.revoke().await?;
	pc.play(11, &[visit("Beta")])?;
	let (is_ok, said) = pc.once().await?;
	assert!(!is_ok && said.contains("pair it again"), "{said}");
	let (is_ok, _) = pc.pair(true).await?;
	assert!(is_ok);
	pc.send().await?;
	assert_eq!(pc.context(second).await?["received_through"], 7);
	assert_eq!(pc.setup.system(second).await?, "Beta");
	assert_eq!(pc.context("local").await?["received_through"], 7);
	Ok(())
}
