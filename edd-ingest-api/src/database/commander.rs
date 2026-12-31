//! The commander's private tables, through one login for each task.
use super::Connection;
use anyhow::{Context, Result, ensure};
use edd_commander::{ApiAuthority, CommanderProfile};
use edd_pg_session::CauseLog;
use edd_runtime::{CommanderCapability, verify_commander_service};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{
	PgConnection, PgPool, Row,
	postgres::{PgConnectOptions, PgPoolOptions, PgRow, PgSslMode},
	types::Json,
};
use std::{
	fs::{self, OpenOptions},
	io::Read,
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};

/// The connections of one login. Each is audited before its first use.
#[derive(Clone)]
pub(crate) struct ScopedPool(PgPool);

impl ScopedPool {
	pub(crate) async fn acquire(&self) -> Result<Connection> {
		Ok(self.0.acquire().await?)
	}
}

pub(crate) struct CommanderDatabase {
	pub(crate) authority: ApiAuthority,
	pub(crate) writer: ScopedPool,
	pub(crate) reader: ScopedPool,
	pub(crate) interest: ScopedPool,
}

impl CommanderDatabase {
	pub(crate) async fn open(path: &Path) -> Result<Self> {
		let config: Config = serde_json::from_slice(&private_file(path, 16384)?)?;
		ensure!(
			config.writer.username != config.reader.username
				&& config.writer.username != config.interest.username
				&& config.reader.username != config.interest.username,
			"commander_sql_config needs three different logins: writer, reader and interest"
		);
		Ok(Self {
			writer: config
				.connect(&config.writer, CommanderCapability::Ingest, 1)
				.await?,
			reader: config
				.connect(&config.reader, CommanderCapability::Reader, 2)
				.await?,
			interest: config
				.connect(&config.interest, CommanderCapability::Interest, 1)
				.await?,
			authority: config.authority,
		})
	}

	/// The fixed profile of the login that writes.
	pub(crate) async fn ingest_profile(db: &mut Connection) -> Result<CommanderProfile> {
		let Json(profile) = sqlx::query_scalar("SELECT edda_commander.ingest_profile()")
			.fetch_one(&mut **db)
			.await?;
		Ok(profile)
	}

	/// How far the journal is processed. It reads small indexed metadata only: no
	/// checkpoint or raw history.
	pub(crate) async fn fence(db: &mut Connection) -> Result<FenceRow> {
		Ok(sqlx::query(
			"SELECT generation_id::pg_catalog.text,processed_through::pg_catalog.text,\
			received_through::pg_catalog.text,transport_gap \
			FROM edda_commander.active_context",
		)
		.try_map(|row: PgRow| {
			Ok(FenceRow {
				generation_id: row.try_get("generation_id")?,
				processed_through: row.try_get("processed_through")?,
				received_through: row.try_get("received_through")?,
				transport_gap: row.try_get("transport_gap")?,
			})
		})
		.fetch_one(&mut **db)
		.await?)
	}

	pub(crate) async fn interest(db: &mut Connection) -> Result<Option<InterestRow>> {
		Ok(sqlx::query(
			"SELECT commander_id,source_generation,source_revision::pg_catalog.text,\
			confirmed_position,observed_at,received_at_unix::pg_catalog.text,\
			transport_gap FROM edda_commander.active_interest",
		)
		.try_map(|row: PgRow| {
			Ok(InterestRow {
				commander_id: row.try_get("commander_id")?,
				source_generation: row.try_get("source_generation")?,
				source_revision: row.try_get("source_revision")?,
				confirmed_position: row.try_get("confirmed_position")?,
				observed_at: row.try_get("observed_at")?,
				received_at_unix: row.try_get("received_at_unix")?,
				transport_gap: row.try_get("transport_gap")?,
			})
		})
		.fetch_optional(&mut **db)
		.await?)
	}

	/// The sequence of each of these events that is already stored, by event ID.
	pub(crate) async fn event_sequences(db: &mut Connection, events: &[&String]) -> Result<Value> {
		Ok(
			sqlx::query_scalar("SELECT edda_commander.lookup_event_sequences($1)")
				.bind(json!(events))
				.fetch_one(&mut **db)
				.await?,
		)
	}
}

pub(crate) struct FenceRow {
	pub(crate) generation_id: String,
	pub(crate) processed_through: String,
	pub(crate) received_through: String,
	pub(crate) transport_gap: bool,
}

pub(crate) struct InterestRow {
	pub(crate) commander_id: String,
	pub(crate) source_generation: String,
	pub(crate) source_revision: String,
	pub(crate) confirmed_position: Option<Vec<f64>>,
	pub(crate) observed_at: Option<String>,
	pub(crate) received_at_unix: Option<String>,
	pub(crate) transport_gap: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
	username: String,
	password_file: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
	version: u32,
	authority: ApiAuthority,
	socket_dir: PathBuf,
	port: u16,
	database: String,
	writer: Login,
	reader: Login,
	interest: Login,
}
fn private_file(path: &Path, max: u64) -> Result<Vec<u8>> {
	let metadata = fs::symlink_metadata(path)?;
	ensure!(
		metadata.file_type().is_file() && metadata.len() <= max,
		"commander_sql_config and its password files must be regular files, of at most 16 KiB and 4 KiB"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::{MetadataExt, PermissionsExt};
		ensure!(
			metadata.nlink() == 1 && metadata.permissions().mode().trailing_zeros() >= 6,
			"commander_sql_config and its password files must be accessible only to their owner, and have no hard links"
		);
	}
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW);
	}
	let file = options.open(path)?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let opened = file.metadata()?;
		ensure!(
			opened.ino() == metadata.ino() && opened.dev() == metadata.dev() && opened.nlink() == 1,
			"commander_sql_config or a password file changed while it was opened"
		);
	}
	let mut bytes = Vec::new();
	file.take(max + 1).read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() as u64 <= max && bytes.len() as u64 == metadata.len(),
		"commander_sql_config or a password file changed while it was read"
	);
	Ok(bytes)
}
impl Config {
	fn options(&self, login: &Login) -> Result<PgConnectOptions> {
		let options = PgConnectOptions::new_without_pgpass();
		ensure!(
			options.get_options().is_none_or(|v| v.trim().is_empty()),
			"the index of a commander can't be used while the environment variable PGOPTIONS is set"
		);
		ensure!(
			self.version == 1
				&& self.authority.version == 1
				&& self.port > 0
				&& self.socket_dir.is_absolute()
				&& fs::symlink_metadata(&self.socket_dir)?.file_type().is_dir(),
			"commander_sql_config needs version 1, a port above 0, and in socket_dir the absolute path of a folder"
		);
		ensure!(
			!self.database.is_empty()
				&& self.database.len() <= 63
				&& (login.username.starts_with("edda_") || login.username.starts_with("edd_"))
				&& login.username.len() <= 63
				&& login
					.username
					.bytes()
					.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
			"commander_sql_config has an invalid database or username. A username begins with edd_ or edda_, and has only a-z, 0-9 and _"
		);
		let password = match &login.password_file {
			None => String::new(),
			Some(path) => {
				let raw = String::from_utf8(private_file(path, 4096)?)?;
				raw.trim_end_matches(['\r', '\n']).to_owned()
			}
		};
		let commander = self.authority.profile_id.to_string();
		let socket = fs::canonicalize(&self.socket_dir)?;
		Ok(options
			.host(socket.to_str().context("SQL socket path must be UTF8")?)
			.socket(&socket)
			.port(self.port)
			.database(&self.database)
			.username(&login.username)
			.password(&password)
			.ssl_mode(PgSslMode::Disable)
			.application_name("edd-private-commander-api")
			.options([
				("search_path", "pg_catalog,public"),
				("edda.commander", &commander),
				("statement_timeout", "5000"),
				("lock_timeout", "500"),
				("idle_in_transaction_session_timeout", "5000"),
			]))
	}

	async fn connect(
		&self,
		login: &Login,
		cap: CommanderCapability,
		maximum: u32,
	) -> Result<ScopedPool> {
		let expected = self.authority.clone();
		let log = Arc::new(CauseLog::default());
		let pool = PgPoolOptions::new()
			.max_connections(maximum)
			.min_connections(0)
			.acquire_timeout(Duration::from_millis(750))
			.max_lifetime(Some(Duration::from_secs(300)))
			.idle_timeout(Some(Duration::from_secs(30)))
			.after_connect(move |db, _| {
				let expected = expected.clone();
				let log = Arc::clone(&log);
				Box::pin(async move {
					// The pool keeps this error to itself and tries again until its
					// timeout, so a refusal would look like a busy pool.
					if let Err(error) = audit(db, cap, &expected).await {
						if let Some(cause) = log.failed(&error) {
							let login = match cap {
								CommanderCapability::Ingest => "writer",
								CommanderCapability::Reader => "reader",
								CommanderCapability::Interest => "interest",
							};
							eprintln!(
								"warning: the login \"{login}\" in the file of commander_sql_config cannot use the index of a commander: {cause}"
							);
						}
						return Err(sqlx::Error::Protocol(
							"commander SQL connection refused".into(),
						));
					}
					log.succeeded();
					Ok(())
				})
			})
			.connect_with(self.options(login)?)
			.await?;
		Ok(ScopedPool(pool))
	}
}

async fn audit(
	db: &mut PgConnection,
	cap: CommanderCapability,
	expected: &ApiAuthority,
) -> Result<()> {
	let status = verify_commander_service(db, cap).await.context(
		"cannot confirm that the login has the right access and that the index is ready for the server",
	)?;
	ensure!(
		status.profile_id == expected.profile_id
			&& status.active_generation == Some(expected.generation_id),
		"the authority in commander_sql_config is not the one in the database"
	);
	Ok(())
}
