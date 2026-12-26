//! A paired collector beside a commander in the SQL store.
use super::history_replay::recovery::{prepare_backup, tools};
use super::*;
use edd_runtime::backup::{BackupLimits, BackupOptions, backup};
use sha2::{Digest, Sha256};

const ORIGIN: &str = "https://app.example.com";

/// Accounts in a database of their own, with somebody who is signed in.
async fn add_accounts(f: &mut Fixture) -> Result<(IsolatedDatabase, String)> {
	let database = f.cluster.create_database().await?;
	let mut db = database.connect().await?;
	let login = format!("{}_accounts", database.name());
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {login} LOGIN")))
		.execute(&mut db)
		.await?;
	edd_accounts::install(&mut db, &login).await?;
	// 32 zero bytes in the text form of a token.
	let token = "A".repeat(43);
	sqlx::query(
		"WITH a AS (INSERT INTO edd_account.account(email, name, is_admin)
			VALUES ('user@example.com', 'Test pilot', false) RETURNING id),
		p AS (INSERT INTO edd_account.passkey(account_id, domain, credential_id, name, credential)
			SELECT id, 'example.com', 'id', 'Laptop', '{}' FROM a RETURNING id, account_id)
		INSERT INTO edd_account.session(token_hash, account_id, passkey_id, device, expires_at)
		SELECT $1, account_id, id, 'Test', now() + interval '1 hour' FROM p",
	)
	.bind(Sha256::digest(&token).as_slice())
	.execute(&mut db)
	.await?;
	db.close().await?;
	let settings = f.root.join("edda.toml");
	let table = format!(
		"[edd-ingest-api.accounts]\ndatabase = \"{}\"\nuser = \"{login}\"\ndomain = \"example.com\"\norigin = \"{ORIGIN}\"\n",
		database.name()
	);
	write(&settings, table.as_bytes())?;
	f.settings = Some(settings);
	Ok((database, format!("__Host-eddington_session={token}")))
}

struct Browser<'a> {
	f: &'a Fixture,
	cookie: String,
}

impl Browser<'_> {
	async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value> {
		let request = request
			.header("host", "app.example.com")
			.header("origin", ORIGIN)
			.header("cookie", &self.cookie);
		json_of(request.send().await?).await
	}
	async fn post(&self, path: &str, body: &Value) -> Result<Value> {
		let url = format!("{}/v1/account{path}", self.f.base);
		self.send(self.f.client.post(url).json(body)).await
	}
}

async fn json_of(response: reqwest::Response) -> Result<Value> {
	let status = response.status();
	let bytes = response.bytes().await?;
	ensure!(
		status.is_success(),
		"{status}: {}",
		String::from_utf8_lossy(&bytes)
	);
	Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn form(f: &Fixture, path: &str, body: String) -> Result<Value> {
	let request = f
		.client
		.post(format!("{}/v1/collector/{path}", f.base))
		.header("content-type", "application/x-www-form-urlencoded");
	json_of(request.body(body).send().await?).await
}

/// Pairs a collector and accepts the commander that it finds.
async fn add_commander(f: &Fixture, cookie: String) -> Result<(String, String)> {
	let browser = Browser { f, cookie };
	let client = "client_id=eddington-collector";
	let id = uuid::Uuid::new_v4();
	let started = form(
		f,
		"pair",
		format!("{client}&collector=deck&installation={id}"),
	)
	.await?;
	let answer = json!({"code": started["user_code"], "approve": true});
	browser.post("/pairing/answer", &answer).await?;
	let device = started["device_code"].as_str().context("a device code")?;
	let grant = "grant_type=urn:ietf:params:oauth:grant-type:device_code";
	let paired = form(f, "token", format!("{client}&{grant}&device_code={device}")).await?;
	let token = paired["access_token"]
		.as_str()
		.context("a token")?
		.to_owned();
	let report = async || {
		let url = format!("{}/v1/collector/commanders", f.base);
		let found = json!({"frontier_id": "F1", "name": "Deck", "stream_id": "deck"});
		let request = f.client.post(url).bearer_auth(&token).json(&found);
		json_of(request.send().await?).await
	};
	ensure!(report().await?["status"] == "waiting");
	let list = f.client.get(format!("{}/v1/account/collectors", f.base));
	let list = browser.send(list).await?;
	let collector = list["collectors"][0]["id"].as_str().context("an ID")?;
	let accept = json!({"frontier_id": "F1", "accept": true});
	let path = format!("/collectors/{collector}/commanders");
	browser.post(&path, &accept).await?;
	let commander = report().await?["commander"]
		.as_str()
		.context("an ID")?
		.to_owned();
	Ok((token, commander))
}

#[tokio::test]
#[ignore = "isolated PostgreSQL, an API process, and a backup of its SQL commander"]
async fn an_added_commander_leaves_the_backup_of_the_first_one_alone() -> Result<()> {
	let mut f = Fixture::new().await?;
	let (_accounts, cookie) = add_accounts(&mut f).await?;
	f.start().await?;
	f.post(&batch(vec![record(1, json!({"event": "Music"}))]))
		.await?;
	let (token, commander) = add_commander(&f, cookie).await?;
	let mut upload = batch(vec![record(1, json!({"event": "Music"}))]);
	(upload.collector_id, upload.stream_id) = ("deck".into(), "deck".into());
	let url = format!("{}/v1/collector/events?commander={commander}", f.base);
	let request = f.client.post(url).bearer_auth(token).json(&upload);
	ensure!(json_of(request.send().await?).await?["received_through"] == 1);
	f.stop(true).await?;

	let added = f.root.join("raw-commanders").join(&commander);
	ensure!(
		added.join("store.lock").is_file(),
		"not in {}",
		added.display()
	);
	let profile = read_profile(&mut f.admin).await?;
	let (_public, authorization) = prepare_backup(&mut f, profile.profile_id).await?;
	let output = f.root.join("backup");
	let mut options = BackupOptions {
		further: Vec::new(),
		local: tools(&f.cluster),
		archive_dir: f.raw.clone(),
		output_dir: output,
		limits: BackupLimits::default(),
		service_connect: vec![authorization],
	};
	let captured = backup(&mut f.admin, &options).await?;
	ensure!(captured["raw_records"] == 1, "{captured}");

	// Inside the archive, the same directory would stop every backup.
	directory(&f.raw.join("commanders"))?;
	options.output_dir = f.root.join("second-backup");
	let refused = backup(&mut f.admin, &options).await.err();
	let refused = refused.context("the archive had an unknown directory")?;
	ensure!(
		format!("{refused:#}").contains("unexpected archive root entry"),
		"{refused:#}"
	);
	Ok(())
}
