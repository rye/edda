//! Optional self-owned PostgreSQL process fixture. Never uses the host server.
use anyhow::{Context, Result, bail, ensure};
use sqlx::{
	Connection, PgConnection,
	postgres::{PgConnectOptions, PgSslMode},
};
use std::{
	ffi::OsStr,
	fs::{self, File, OpenOptions},
	os::unix::{
		fs::{DirBuilderExt, PermissionsExt},
		process::CommandExt,
	},
	path::{Path, PathBuf},
	process::{Child, Command, Stdio},
	time::{Duration, Instant},
};

const ROOT_PREFIX: &str = "edd-pg-";
const PORT: u16 = 55432;
const ADMIN: &str = "edd_fixture_admin";
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// A PostgreSQL server for one test, with a new directory of its own.
///
/// # What it needs
///
/// - The programs `postgres` and `initdb`, version 15 or later. It looks in the Homebrew
///   folders first, newest version first, then in the folders of `PATH`, where it takes the
///   first that it finds. It installs nothing.
/// - A directory for its data. It creates one inside `EDDINGTON_TEST_PG_SCRATCHPAD`, or
///   `/tmp` if that variable is not set. The path must be short, because a Unix socket goes
///   there too, and the disk needs 512 MiB of free space.
/// - An environment without `PGOPTIONS`.
///
/// # What it is like
///
/// The server is small and made for short tests: 12 connections, no autovacuum, no parallel
/// workers. Clients connect as the superuser `edd_fixture_admin`, without a password, over a
/// Unix socket in the directory. With [`options`](Self::options), a statement is canceled
/// after 5 seconds, and one that waits for a lock after half a second.
///
/// # When it ends
///
/// [`stop`](Self::stop), [`crash`](Self::crash) and [`restart`](Self::restart) keep the
/// data. Dropping the value stops the server and deletes the directory. It blocks for about
/// 3 seconds at most until the server stops, and kills it then. If the test process is
/// killed, both remain.
///
/// `{:?}` prints the directory only.
pub struct IsolatedPostgres {
	root: PathBuf,
	bin: PathBuf,
	child: Option<Child>,
	options: PgConnectOptions,
	loopback: bool,
	/// Server settings beyond the fixture's own, kept across restarts.
	settings: &'static [&'static str],
}

impl std::fmt::Debug for IsolatedPostgres {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("IsolatedPostgres")
			.field("root", &self.root)
			.finish_non_exhaustive()
	}
}

/// A database on an [`IsolatedPostgres`] server.
///
/// It does not keep the server running. When that is dropped, the database is gone.
/// Dropping this value does nothing.
pub struct IsolatedDatabase {
	name: String,
	options: PgConnectOptions,
}

impl std::fmt::Debug for IsolatedDatabase {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("IsolatedDatabase")
			.field("name", &self.name)
			.finish_non_exhaustive()
	}
}

impl IsolatedDatabase {
	/// The name of the database: `edd_test_` and 32 hexadecimal digits.
	#[must_use]
	pub fn name(&self) -> &str {
		&self.name
	}
	/// How to connect to the database: [`IsolatedPostgres::options`] with its name.
	#[must_use]
	pub fn options(&self) -> PgConnectOptions {
		self.options.clone()
	}
	/// Opens a connection with these [`options`](Self::options).
	///
	/// # Errors
	///
	/// Returns an error if the connection fails or takes longer than 3 seconds.
	pub async fn connect(&self) -> Result<PgConnection> {
		Ok(tokio::time::timeout(
			Duration::from_secs(3),
			PgConnection::connect_with(&self.options),
		)
		.await
		.context("isolated database connection timed out")??)
	}
	/// Waits until no session with this application name is left in this database.
	///
	/// Use it after you killed a program that was connected. Its session keeps its locks
	/// until the server notices that the program is gone.
	///
	/// # Errors
	///
	/// Returns an error if a session is left after 10 seconds, or the server can't be asked.
	pub async fn wait_until_gone(&self, application: &str) -> Result<()> {
		let mut db = self.connect().await?;
		let deadline = Instant::now() + Duration::from_secs(10);
		while sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE \
			datname=pg_catalog.current_database() AND application_name=$1)",
		)
		.bind(application)
		.fetch_one(&mut db)
		.await?
		{
			ensure!(
				Instant::now() < deadline,
				"a session of {application} is still open"
			);
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
		Ok(())
	}
}
impl IsolatedPostgres {
	/// Creates a server and starts it. It is ready for connections then.
	///
	/// It listens on its Unix socket only.
	///
	/// # Errors
	///
	/// Returns an error if something that it [needs](Self#what-it-needs) is missing, if the
	/// files are not created within 90 seconds, or if the server does not start. What the
	/// server wrote is deleted with the directory.
	///
	/// # Panics
	///
	/// Panics if the path of the scratch directory is not valid UTF-8.
	pub async fn start() -> Result<Self> {
		Self::start_fixture(Duration::from_secs(90), false, &[]).await
	}

	/// Like [`start`](Self::start), but the server also listens on a free port of 127.0.0.1.
	///
	/// It refuses everybody who logs in there, so it is not for testing connections over
	/// TCP. The free port is also part of the name of the socket, instead of a fixed one.
	/// [`options`](Self::options) use the Unix socket, as after `start`. `init_timeout` is how long creating the files may take.
	///
	/// # Errors
	///
	/// Returns the errors of [`start`](Self::start), with `init_timeout` instead of 90
	/// seconds.
	///
	/// # Panics
	///
	/// Panics if the path of the scratch directory is not valid UTF-8.
	pub async fn start_loopback(init_timeout: Duration) -> Result<Self> {
		Self::start_fixture(init_timeout, true, &[]).await
	}

	/// Like [`start`](Self::start), with further server settings.
	///
	/// Each has the form `name=value` and wins over the setting that the server would have
	/// otherwise. They also apply when it is started again. Use this for settings that can't
	/// be changed later, for example `shared_preload_libraries`.
	///
	/// # Errors
	///
	/// Returns the errors of [`start`](Self::start). The server does not start with a wrong
	/// setting, or if a library is not installed.
	///
	/// # Panics
	///
	/// Panics if the path of the scratch directory is not valid UTF-8.
	pub async fn start_with_settings(settings: &'static [&'static str]) -> Result<Self> {
		Self::start_fixture(Duration::from_secs(90), false, settings).await
	}

	async fn start_fixture(
		init_timeout: Duration,
		loopback: bool,
		settings: &'static [&'static str],
	) -> Result<Self> {
		// SQLx appends builder AND URL options to PGOPTIONS, and exposes no
		// clearing setter. Reject ambient startup options without mutating the
		// process environment, then freeze this sanitized object for all users.
		let options = PgConnectOptions::new_without_pgpass();
		ensure!(
			options.get_options().is_none_or(|v| v.trim().is_empty()),
			"isolated PostgreSQL refuses inherited PGOPTIONS; no ambient startup settings are accepted"
		);
		let bin = discover_bin()?;
		let base = edd_config::environment("EDDINGTON_TEST_PG_SCRATCHPAD")
			.map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
		let base = fs::canonicalize(base)?;
		ensure!(
			fs2::available_space(&base)? >= 512 * 1024 * 1024,
			"isolated PostgreSQL requires 512 MiB free headroom"
		);
		let root = base.join(format!("{ROOT_PREFIX}{}", uuid::Uuid::new_v4().simple()));
		ensure!(
			root.as_os_str().len() < 80,
			"private PostgreSQL socket path would exceed Unix bounds"
		);
		fs::DirBuilder::new().mode(0o700).create(&root)?;
		let options = options
			.host(
				root.join("s")
					.to_str()
					.expect("generated ASCII socket path"),
			)
			.socket(root.join("s"))
			.port(PORT)
			.username(ADMIN)
			.password("")
			.database("postgres")
			.ssl_mode(PgSslMode::Disable)
			.application_name("edd-owned-cluster-proof")
			.options([
				("search_path", "pg_catalog,public"),
				("statement_timeout", "5000"),
				("lock_timeout", "500"),
			]);
		let mut fixture = Self {
			root,
			bin,
			child: None,
			options,
			loopback,
			settings,
		};
		fs::DirBuilder::new()
			.mode(0o700)
			.create(fixture.socket_dir())?;
		let mut init = fixture.base_command("initdb");
		init.arg("-D").arg(fixture.data_dir()).args([
			"--auth-local=trust",
			"--auth-host=reject",
			"--no-instructions",
			"--username",
			ADMIN,
			"--locale=C",
			"--encoding=UTF8",
			"--wal-segsize=1",
		]);
		let log = fixture.log_file()?;
		init.stdout(Stdio::from(log.try_clone()?))
			.stderr(Stdio::from(log));
		let child = init.spawn().context("start fixture-owned initdb")?;
		if let Err(error) = wait_exit(fixture.child.insert(child), init_timeout).await {
			if let Some(mut child) = fixture.child.take() {
				kill_group(&mut child);
			}
			return Err(error.context("fixture initdb failed/timed out"));
		}
		fixture.child.take();
		if loopback {
			let socket = tokio::net::TcpSocket::new_v4()?;
			socket.bind(std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0).into())?;
			fixture.options = fixture.options.clone().port(socket.local_addr()?.port());
		}
		fixture.start_child().await?;
		fixture.assert_storage_bound()?;
		Ok(fixture)
	}
	/// The directory of the server. It holds the [data](Self::data_dir), the
	/// [socket](Self::socket_dir) and the log `postgres.log`, and is deleted in the end.
	///
	/// A test can put its own files there. They count for the
	/// [storage limit](Self::assert_storage_bound).
	#[must_use]
	pub fn root(&self) -> &Path {
		&self.root
	}
	/// The folder of the PostgreSQL programs that the server was started from.
	#[must_use]
	pub fn bin_dir(&self) -> &Path {
		&self.bin
	}
	/// The folder of the Unix socket, to use as `PGHOST`.
	#[must_use]
	pub fn socket_dir(&self) -> PathBuf {
		self.root.join("s")
	}
	/// The data directory of the server, `PGDATA`.
	#[must_use]
	pub fn data_dir(&self) -> PathBuf {
		self.root.join("data")
	}
	/// How to connect to the database `postgres` of the server as its superuser.
	///
	/// These do not depend on the environment. They set the time limits for statements and
	/// locks that are described [above](Self#what-it-is-like).
	#[must_use]
	pub fn options(&self) -> PgConnectOptions {
		self.options.clone()
	}
	/// Opens a connection with these [`options`](Self::options).
	///
	/// # Errors
	///
	/// Returns an error if the connection fails or takes longer than 3 seconds.
	pub async fn connect(&self) -> Result<PgConnection> {
		Ok(tokio::time::timeout(
			Duration::from_secs(3),
			PgConnection::connect_with(&self.options()),
		)
		.await
		.context("owned PostgreSQL connect timeout")??)
	}
	/// Creates an empty database with a random name.
	///
	/// # Errors
	///
	/// Returns an error if the server is stopped or refuses.
	pub async fn create_database(&self) -> Result<IsolatedDatabase> {
		let name = format!("edd_test_{}", uuid::Uuid::new_v4().simple());
		let mut db = self.connect().await?;
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"CREATE DATABASE {name} TEMPLATE template0"
		)))
		.execute(&mut db)
		.await?;
		Ok(IsolatedDatabase {
			name: name.clone(),
			options: self.options().database(&name),
		})
	}
	/// Prepares a PostgreSQL client program that is set up to connect to this server.
	///
	/// `tool` is `psql`, `pg_dump`, `pg_restore`, `pg_basebackup` or `pg_verifybackup`. Add
	/// arguments and start it yourself. It connects to the database `postgres` unless they
	/// name another.
	///
	/// The program sees only the variables that are needed for that, nothing of the test's
	/// own environment. The time limits of [`options`](Self::options) apply to it too.
	///
	/// # Errors
	///
	/// Returns an error for another name, or if the program is not in
	/// [`bin_dir`](Self::bin_dir).
	pub fn command(&self, tool: &str) -> Result<Command> {
		ensure!(
			matches!(
				tool,
				"pg_dump" | "pg_restore" | "psql" | "pg_basebackup" | "pg_verifybackup"
			),
			"unsupported isolated PostgreSQL client tool"
		);
		ensure!(
			self.bin.join(tool).is_file(),
			"isolated PostgreSQL client binary is unavailable"
		);
		Ok(self.base_command(tool))
	}
	fn base_command(&self, tool: &str) -> Command {
		let mut c = Command::new(self.bin.join(tool));
		c.env_clear()
			.env("PATH", &self.bin)
			.env("LANG", "C")
			.env("LC_ALL", "C")
			.env("HOME", &self.root)
			.env("PGHOST", self.socket_dir())
			.env("PGPORT", self.options.get_port().to_string())
			.env("PGUSER", ADMIN)
			.env("PGDATABASE", "postgres")
			.env("PGCONNECT_TIMEOUT", "2")
			.env("PGSSLMODE", "disable")
			.env("PGPASSFILE", self.root.join("no-password-file"))
			.env("PGSERVICEFILE", self.root.join("no-service-file"))
			.env(
				"PGOPTIONS",
				"-c search_path=pg_catalog,public -c statement_timeout=5000 -c lock_timeout=500",
			)
			.stdin(Stdio::null())
			.process_group(0);
		c
	}
	fn log_file(&self) -> Result<File> {
		Ok(OpenOptions::new()
			.create(true)
			.append(true)
			.open(self.root.join("postgres.log"))?)
	}
	async fn start_child(&mut self) -> Result<()> {
		ensure!(
			self.child.is_none(),
			"owned PostgreSQL process already exists"
		);
		self.assert_storage_bound()?;
		let mut command = self.base_command("postgres");
		let listen = if self.loopback { "127.0.0.1" } else { "" };
		command
			.arg("-D")
			.arg(self.data_dir())
			.arg("-k")
			.arg(self.socket_dir())
			.args(["-h", listen, "-p", &self.options.get_port().to_string()]);
		for setting in [
			"unix_socket_permissions=0700",
			"shared_buffers=8MB",
			"work_mem=1MB",
			"maintenance_work_mem=4MB",
			"max_connections=12",
			"superuser_reserved_connections=2",
			"max_worker_processes=0",
			"max_parallel_workers=0",
			"autovacuum=off",
			"jit=off",
			"huge_pages=off",
			"max_wal_size=32MB",
			"min_wal_size=4MB",
			"wal_keep_size=0",
			"max_replication_slots=0",
			"temp_file_limit=16MB",
			"fsync=on",
			"synchronous_commit=on",
			"full_page_writes=on",
			"log_min_messages=warning",
			"logging_collector=off",
		]
		.iter()
		.chain(self.settings)
		{
			command.arg("-c").arg(setting);
		}
		let log = self.log_file()?;
		command
			.stdout(Stdio::from(log.try_clone()?))
			.stderr(Stdio::from(log));
		self.child = Some(
			command
				.spawn()
				.context("start fixture-owned foreground postgres")?,
		);
		let deadline = Instant::now() + Duration::from_secs(10);
		loop {
			if let Some(child) = &mut self.child
				&& let Some(status) = child.try_wait()?
			{
				self.child = None;
				bail!("owned PostgreSQL exited during startup ({status}); inspect fixture log");
			}
			if let Ok(Ok(mut db)) = tokio::time::timeout(
				Duration::from_millis(300),
				PgConnection::connect_with(&self.options()),
			)
			.await
			{
				let actual: String = sqlx::query_scalar("SHOW data_directory")
					.fetch_one(&mut db)
					.await?;
				ensure!(
					fs::canonicalize(actual)? == self.data_dir(),
					"refusing unexpected PostgreSQL process identity"
				);
				let tcp: bool = sqlx::query_scalar("SELECT inet_server_addr() IS NOT NULL")
					.fetch_one(&mut db)
					.await?;
				ensure!(!tcp, "owned fixture unexpectedly connected over TCP");
				let actual: String = sqlx::query_scalar("SHOW listen_addresses")
					.fetch_one(&mut db)
					.await?;
				ensure!(
					actual == listen,
					"unexpected PostgreSQL listener configuration"
				);
				return Ok(());
			}
			ensure!(
				Instant::now() < deadline,
				"owned PostgreSQL startup deadline exceeded"
			);
			tokio::time::sleep(Duration::from_millis(30)).await;
		}
	}
	/// Stops the server in order, and disconnects its clients.
	///
	/// The data stays: see [`start_stopped`](Self::start_stopped). Does nothing if the
	/// server is stopped.
	///
	/// # Errors
	///
	/// Returns an error if the server does not stop within 30 seconds, in which case it is
	/// killed, or if it fails while stopping. It also returns the errors of
	/// [`assert_storage_bound`](Self::assert_storage_bound), after the server has stopped.
	pub async fn stop(&mut self) -> Result<()> {
		if let Some(child) = self.child.as_mut() {
			signal_child(child, libc::SIGINT)?;
			// The server writes everything to disk before it exits. Beside other tests
			// on a slow disk that can take longer than a few seconds.
			if let Err(error) = wait_exit(child, Duration::from_secs(30)).await {
				if let Some(mut child) = self.child.take() {
					kill_group(&mut child);
				}
				return Err(error);
			}
			self.child.take();
		}
		self.assert_storage_bound()?;
		Ok(())
	}
	/// Kills the server, to test what survives a crash.
	///
	/// [`start_stopped`](Self::start_stopped) starts it again. PostgreSQL then recovers what
	/// was committed.
	///
	/// # Errors
	///
	/// Returns the errors of [`assert_storage_bound`](Self::assert_storage_bound), after the
	/// server was killed.
	#[expect(
		clippy::unused_async,
		clippy::unused_async_trait_impl,
		reason = "Public async fixture API used by edd-galaxy and edd-runtime"
	)]
	pub async fn crash(&mut self) -> Result<()> {
		if let Some(mut child) = self.child.take() {
			kill_group(&mut child);
		}
		self.assert_storage_bound()?;
		Ok(())
	}
	/// Stops the server, and starts it again with the same data and settings.
	///
	/// # Errors
	///
	/// Returns the errors of [`stop`](Self::stop) and [`start_stopped`](Self::start_stopped).
	pub async fn restart(&mut self) -> Result<()> {
		self.stop().await?;
		self.start_child().await
	}
	/// Starts the server again after [`stop`](Self::stop) or [`crash`](Self::crash).
	///
	/// # Errors
	///
	/// Returns an error if the server is running, or is not ready within 10 seconds, and the
	/// errors of [`assert_storage_bound`](Self::assert_storage_bound). If it exits while it
	/// starts, `postgres.log` in [`root`](Self::root) tells why.
	pub async fn start_stopped(&mut self) -> Result<()> {
		self.start_child().await
	}
	/// The total length of all files in [`root`](Self::root), in bytes.
	///
	/// The server can change files while they are counted, so the number is approximate.
	///
	/// # Errors
	///
	/// Returns an error if a folder or file can't be examined, or there is something that
	/// does not belong there: a symbolic link, a socket in another folder, a special file, or
	/// more than 20,000 entries.
	pub fn footprint_bytes(&self) -> Result<u64> {
		bounded_tree_bytes(&self.root, false)
	}
	/// The disk space that everything in [`root`](Self::root) takes up, in bytes.
	///
	/// Unlike [`footprint_bytes`](Self::footprint_bytes), it counts whole disk blocks and the
	/// folders, and a file with several hard links once.
	///
	/// # Errors
	///
	/// Returns the errors of [`footprint_bytes`](Self::footprint_bytes).
	pub fn allocated_footprint_bytes(&self) -> Result<u64> {
		bounded_tree_bytes(&self.root, true)
	}
	/// Checks that the server uses at most 256 MiB, and that as much is free on the disk.
	///
	/// The server is not limited while it runs. Starting and stopping check it, and a test
	/// that writes much can call this in between.
	///
	/// # Errors
	///
	/// Returns an error if [`footprint_bytes`](Self::footprint_bytes) or
	/// [`allocated_footprint_bytes`](Self::allocated_footprint_bytes) is above the limit or
	/// fails, or if less is free.
	pub fn assert_storage_bound(&self) -> Result<()> {
		ensure!(
			self.footprint_bytes()?
				.max(self.allocated_footprint_bytes()?)
				<= MAX_BYTES,
			"owned PostgreSQL fixture exceeded 256 MiB footprint"
		);
		ensure!(
			fs2::available_space(&self.root)? >= 256 * 1024 * 1024,
			"owned PostgreSQL fixture disk headroom depleted"
		);
		Ok(())
	}
}
fn discover_bin() -> Result<PathBuf> {
	let mut candidates = vec![];
	for base in ["/opt/homebrew/opt", "/usr/local/opt"] {
		for version in [
			"postgresql@18",
			"postgresql@17",
			"postgresql@16",
			"postgresql@15",
			"postgresql",
		] {
			candidates.push(Path::new(base).join(version).join("bin"));
		}
	}
	if let Some(path) = std::env::var_os("PATH") {
		candidates.extend(std::env::split_paths(&path));
	}
	for candidate in candidates {
		if candidate.join("postgres").is_file() && candidate.join("initdb").is_file() {
			return Ok(fs::canonicalize(candidate)?);
		}
	}
	bail!(
		"isolated PostgreSQL proof unavailable: installed sibling postgres/initdb binaries not found"
	)
}
async fn wait_exit(child: &mut Child, duration: Duration) -> Result<()> {
	let deadline = Instant::now() + duration;
	loop {
		if let Some(status) = child.try_wait()? {
			ensure!(status.success(), "owned child failed: {status}");
			return Ok(());
		}
		ensure!(
			Instant::now() < deadline,
			"owned child shutdown/startup timeout"
		);
		tokio::time::sleep(Duration::from_millis(30)).await;
	}
}
fn signal_child(child: &Child, signal: i32) -> Result<()> {
	ensure!(
		leads_group(i32::try_from(child.id())?),
		"refusing signal to unowned process group"
	);
	crate::signal(Some(child.id()), signal)
}
/// Whether the child still leads the process group that it was started in.
fn leads_group(pid: i32) -> bool {
	// SAFETY: getpgid takes a number and reads no memory of this process.
	unsafe { libc::getpgid(pid) == pid }
}
fn kill_group(child: &mut Child) {
	// Once the child has been waited for, its PID can belong to someone else.
	if matches!(child.try_wait(), Ok(None))
		&& let Ok(pid) = i32::try_from(child.id())
		&& leads_group(pid)
	{
		// SAFETY: kill reads no memory. The child has not been waited for, so the
		// group is still its own.
		unsafe { libc::kill(-pid, libc::SIGKILL) };
	}
	let _ = child.kill();
	let _ = child.wait();
}
fn bounded_tree_bytes(root: &Path, allocated: bool) -> Result<u64> {
	use std::{
		collections::BTreeSet,
		os::unix::fs::{FileTypeExt, MetadataExt},
	};
	let mut dirs = vec![root.to_path_buf()];
	let mut count = 0u32;
	let mut bytes = 0u64;
	let root_meta = root.symlink_metadata()?;
	ensure!(
		root_meta.is_dir() && !root_meta.file_type().is_symlink(),
		"unexpected fixture root"
	);
	let mut seen = BTreeSet::new();
	if allocated {
		seen.insert((root_meta.dev(), root_meta.ino()));
		bytes = root_meta
			.blocks()
			.checked_mul(512)
			.context("owned cluster size overflow")?;
	}
	// PostgreSQL creates, renames and unlinks files while the walk runs, such as
	// `pg_internal.init.<pid>`. An entry that vanishes between listing and
	// inspection no longer occupies space, so the sample skips it.
	let vanished = |error: &std::io::Error| error.kind() == std::io::ErrorKind::NotFound;
	while let Some(dir) = dirs.pop() {
		let entries = match fs::read_dir(&dir) {
			Ok(entries) => entries,
			Err(error) if dir.as_path() != root && vanished(&error) => continue,
			Err(error) => return Err(error.into()),
		};
		for e in entries {
			let e = e?;
			count += 1;
			ensure!(count <= 20000, "owned cluster entry bound exceeded");
			let m = match e.path().symlink_metadata() {
				Ok(m) => m,
				Err(error) if vanished(&error) => continue,
				Err(error) => return Err(error.into()),
			};
			ensure!(
				!m.file_type().is_symlink(),
				"owned cluster contains unexpected symlink"
			);
			if allocated && seen.insert((m.dev(), m.ino())) {
				bytes = bytes
					.checked_add(
						m.blocks()
							.checked_mul(512)
							.context("owned cluster size overflow")?,
					)
					.context("owned cluster size overflow")?;
			}
			if m.is_dir() {
				dirs.push(e.path());
			} else if m.file_type().is_socket() {
				ensure!(
					e.path().parent() == Some(root.join("s").as_path()),
					"unexpected owned cluster socket location"
				);
			} else {
				ensure!(m.is_file(), "unsupported owned cluster entry");
				if !allocated {
					bytes = bytes
						.checked_add(m.len())
						.context("owned cluster size overflow")?;
				}
			}
		}
	}
	Ok(bytes)
}

impl Drop for IsolatedPostgres {
	fn drop(&mut self) {
		if let Some(mut child) = self.child.take() {
			let _ = signal_child(&child, libc::SIGINT);
			let deadline = Instant::now() + Duration::from_secs(3);
			loop {
				match child.try_wait() {
					Ok(Some(_)) => break,
					_ if Instant::now() >= deadline => {
						kill_group(&mut child);
						break;
					}
					_ => std::thread::sleep(Duration::from_millis(20)),
				}
			}
		}
		// Root is generated here, canonical, private, and never caller-reassignable.
		if self
			.root
			.file_name()
			.and_then(OsStr::to_str)
			.and_then(|s| s.strip_prefix(ROOT_PREFIX))
			.is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
			&& fs::symlink_metadata(&self.root)
				.is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o777 == 0o700)
		{
			let _ = fs::remove_dir_all(&self.root);
		}
	}
}

#[cfg(test)]
mod footprint_tests {
	use super::*;
	use std::os::unix::fs::{MetadataExt, symlink};
	#[test]
	fn stopped_fixture_removes_its_private_directory() -> Result<()> {
		let root =
			std::env::temp_dir().join(format!("{ROOT_PREFIX}{}", uuid::Uuid::new_v4().simple()));
		fs::DirBuilder::new().mode(0o700).create(&root)?;
		drop(IsolatedPostgres {
			root: root.clone(),
			bin: PathBuf::new(),
			child: None,
			options: PgConnectOptions::new_without_pgpass(),
			loopback: false,
			settings: &[],
		});
		assert!(!root.try_exists()?);
		Ok(())
	}

	#[test]
	fn allocation_counts_hardlinks_once_and_rejects_symlinks() -> Result<()> {
		struct Owned(PathBuf);
		impl Drop for Owned {
			fn drop(&mut self) {
				let _ = fs::remove_dir_all(&self.0);
			}
		}
		let root = std::env::temp_dir().join(format!("edd-footprint-{}", uuid::Uuid::new_v4()));
		fs::DirBuilder::new().mode(0o700).create(&root)?;
		let _owned = Owned(root.clone());
		let file = root.join("data");
		fs::write(&file, b"fixture allocation")?;
		fs::hard_link(&file, root.join("alias"))?;
		let expected =
			(root.symlink_metadata()?.blocks() + file.symlink_metadata()?.blocks()) * 512;
		assert_eq!(bounded_tree_bytes(&root, true)?, expected);
		assert_eq!(
			bounded_tree_bytes(&root, false)?,
			2 * b"fixture allocation".len() as u64
		);
		symlink(&file, root.join("unexpected-link"))?;
		bounded_tree_bytes(&root, true).unwrap_err();
		Ok(())
	}

	#[test]
	fn walk_skips_entries_removed_while_sampling() -> Result<()> {
		struct Owned(PathBuf);
		impl Drop for Owned {
			fn drop(&mut self) {
				let _ = fs::remove_dir_all(&self.0);
			}
		}
		let root = std::env::temp_dir().join(format!("edd-footprint-{}", uuid::Uuid::new_v4()));
		fs::DirBuilder::new().mode(0o700).create(&root)?;
		let _owned = Owned(root.clone());
		for n in 0..64 {
			fs::write(root.join(format!("stable-{n}")), b"x")?;
		}
		let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
		// Mimic PostgreSQL's temporary files and directories that are renamed
		// or removed while a sample lists them.
		let churn = {
			let (root, stop) = (root.clone(), std::sync::Arc::clone(&stop));
			std::thread::spawn(move || -> std::io::Result<()> {
				while !stop.load(std::sync::atomic::Ordering::Relaxed) {
					for n in 0..16 {
						let temporary = root.join(format!("pg_internal.init.{n}"));
						fs::write(&temporary, b"x")?;
						fs::rename(&temporary, root.join("pg_internal.init"))?;
						let directory = root.join(format!("pgsql_tmp{n}"));
						fs::create_dir(&directory)?;
						fs::write(directory.join("spill"), b"x")?;
						fs::remove_dir_all(&directory)?;
					}
				}
				Ok(())
			})
		};
		let walks = (0..2000).try_for_each(|_| bounded_tree_bytes(&root, true).map(drop));
		stop.store(true, std::sync::atomic::Ordering::Relaxed);
		churn.join().expect("churn thread")?;
		walks
	}
}
