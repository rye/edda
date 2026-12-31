use crate::{
	MAX_SPOOL_BYTES, Store, pairing,
	sending::{Access, Collector, main_commander},
	survey::Survey,
};
use anyhow::{Context, Result, ensure};
use clap::Parser;
use std::{io::Read, path::PathBuf, time::Duration};

#[cfg(unix)]
pub(crate) type Interrupt = tokio::signal::unix::Signal;
#[cfg(windows)]
pub(crate) type Interrupt = tokio::signal::windows::CtrlC;

#[cfg(unix)]
pub(crate) fn listen_for_interrupt() -> std::io::Result<Interrupt> {
	tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
}

#[cfg(windows)]
pub(crate) use tokio::signal::windows::ctrl_c as listen_for_interrupt;

pub(crate) fn retry_delay(base_seconds: u64) -> Result<Duration> {
	// Equal jitter avoids both synchronized retries and zero-delay retry storms.
	let max_millis = base_seconds.clamp(1, 60) * 1000;
	let minimum = max_millis / 2;
	let mut random = [0u8; 8];
	getrandom::fill(&mut random).context("retry jitter random source unavailable")?;
	Ok(Duration::from_millis(
		minimum + u64::from_le_bytes(random) % (max_millis - minimum + 1),
	))
}

#[derive(Parser)]
#[command(about = "Send the journal of Elite Dangerous from this PC to an Eddington server")]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is a switch of its own on the command line"
)]
pub(crate) struct Args {
	/// The address of the Eddington server. It must begin with https:// unless you use
	/// --allow-insecure-http.
	#[arg(long)]
	pub(crate) server: String,
	/// The name of this collector, at most 128 characters. Don't change it later, because
	/// the state directory belongs to it. If the collector isn't paired, the server's
	/// settings must have the same name.
	#[arg(long)]
	pub(crate) collector_id: String,
	/// The folder where the game writes its journal files (Journal.*.log).
	#[arg(long)]
	pub(crate) journal_dir: PathBuf,
	/// The folder where the collector keeps lines that aren't sent yet, and how far it
	/// has read. It is created if it doesn't exist. Never delete it or bring back an old
	/// copy.
	#[arg(long)]
	pub(crate) state_dir: PathBuf,
	/// A file with the secret of a collector that isn't paired. A paired collector
	/// doesn't use it. Without it, the collector shows a code that a signed-in user must
	/// approve.
	#[arg(long)]
	pub(crate) token_file: Option<PathBuf>,
	/// Pair this collector again, then exit. Stop the running collector first.
	#[arg(long)]
	pair: bool,
	/// The Frontier ID of the commander whose journal this state directory has sent so
	/// far. Pairing needs it only if the journal files don't tell.
	#[arg(long, value_name = "FRONTIER_ID")]
	pub(crate) commander: Option<String>,
	/// A PEM file with the certificate authority of your own server, if the system
	/// doesn't know it. Those that the system knows still work.
	#[arg(long)]
	ca_file: Option<PathBuf>,
	/// Allow an http:// address. Only for development, since nothing is encrypted then.
	#[arg(long)]
	allow_insecure_http: bool,
	/// Send the complete lines that are there now, then exit.
	#[arg(long)]
	pub(crate) once: bool,
	/// How long to wait before looking for new lines again, in seconds.
	#[arg(long, default_value_t = 2)]
	pub(crate) poll_seconds: u64,
	/// How much the collector may keep for sending in the state directory of each
	/// commander, in bytes: 2 to 64 MiB. When it is full, new lines stay in the journal
	/// files until the server has received some.
	#[arg(long, default_value_t = 16 * 1024 * 1024)]
	pub(crate) max_spool_bytes: usize,
	/// More JSON files from the journal folder to send, as names without a folder,
	/// separated by commas. The usual ones, such as Cargo.json and Market.json, are sent
	/// anyway.
	#[arg(long, value_delimiter = ',')]
	pub(crate) companion_files: Vec<String>,
	/// Send only the journal, not the JSON files beside it. An older server doesn't
	/// accept those.
	#[arg(long)]
	pub(crate) no_companion_files: bool,
}

fn http_client(args: &Args, server: &reqwest::Url) -> Result<reqwest::Client> {
	let mut client = reqwest::Client::builder()
		.connect_timeout(Duration::from_secs(10))
		.timeout(Duration::from_secs(30))
		.redirect(reqwest::redirect::Policy::none());
	if let Some(path) = &args.ca_file {
		ensure!(
			server.scheme() == "https",
			"--ca-file needs a server address that begins with https://"
		);
		let meta = std::fs::symlink_metadata(path)?;
		ensure!(
			meta.is_file() && meta.len() > 0 && meta.len() <= 256 * 1024,
			"the file for --ca-file must be a PEM file of at most 256 KiB, not a link"
		);
		let mut options = std::fs::OpenOptions::new();
		options.read(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
		}
		let mut file = options.open(path)?;
		ensure!(file.metadata()?.is_file(), "CA file must be regular");
		#[cfg(unix)]
		{
			use std::os::unix::fs::MetadataExt;
			let opened = file.metadata()?;
			ensure!(
				opened.dev() == meta.dev() && opened.ino() == meta.ino(),
				"CA file changed during open"
			);
		}
		let mut bytes = Vec::new();
		(&mut file).take(256 * 1024 + 1).read_to_end(&mut bytes)?;
		ensure!(bytes.len() <= 256 * 1024, "CA file exceeds bound");
		let certs = reqwest::Certificate::from_pem_bundle(&bytes)
			.context("the file for --ca-file is not valid PEM")?;
		ensure!(
			!certs.is_empty() && certs.len() <= 8,
			"the file for --ca-file must have 1 to 8 certificates"
		);
		for cert in certs {
			client = client.add_root_certificate(cert);
		}
	}
	Ok(client.build()?)
}

/// Runs the collector until it is interrupted, or only once or only to pair if asked to.
///
/// `input` is the whole command line, including the program name. Settings that it lacks
/// are taken from the configuration file of Eddington. Wrong arguments and `--help` end
/// the whole process. Messages for the person at the PC go to standard error.
///
/// While the server cannot be reached, the collector tries again at growing intervals and
/// loses nothing. If the state directory is paused, this says so and returns without an
/// error.
///
/// If several commanders play on the PC, a problem with one of them does not stop the
/// others. That one waits for the next start. This returns an error when all have
/// stopped, or at the end if it should run only once. But it returns at once if the server
/// no longer accepts a paired collector, if the journal folder cannot be read, or if a
/// journal line is too long.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the address is not HTTPS and that was not allowed,
/// - the state directory is in use, or belongs to another collector ID,
/// - the server refuses the credential or a record,
/// - a journal line cannot be sent, because it is not UTF-8 or too long,
/// - the server cannot be reached and the collector should run only once.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args: Args = edd_config::parse_from("edd-collector", input)?;
	ensure!(args.poll_seconds > 0, "--poll-seconds must be at least 1");
	ensure!(
		(2 * 1024 * 1024..=MAX_SPOOL_BYTES).contains(&args.max_spool_bytes),
		"--max-spool-bytes must be 2097152 to 67108864 (2 to 64 MiB)"
	);
	let server = reqwest::Url::parse(&args.server).context("invalid server URL")?;
	ensure!(
		server.username().is_empty()
			&& server.password().is_none()
			&& server.query().is_none()
			&& server.fragment().is_none(),
		"server URL must not contain credentials, query or fragment"
	);
	ensure!(
		server.scheme() == "https" || (server.scheme() == "http" && args.allow_insecure_http),
		"HTTPS required; use --allow-insecure-http only for local development"
	);
	// Preserve credential validation before NEW state creation. Existing paused
	// state is inspected under its lock before credentials, source files or HTTP.
	let existing = Store::open_if_initialized(&args.state_dir)?;
	if let Some(store) = &existing
		&& store.is_paused()
		&& !args.pair
	{
		report_pause(store);
		return Ok(());
	}
	// Pairing replaces the credential, so it need not be readable.
	let access = if args.pair {
		None
	} else {
		Access::load(&args)?
	};
	let client = http_client(&args, &server)?;
	let mut store = match existing {
		Some(store) => store,
		None => Store::open(&args.state_dir)?,
	};
	// Also honor a pause committed while credentials were being read for a new
	// state directory. Enrollment never clears an existing pause.
	if store.is_paused() && !args.pair {
		report_pause(&store);
		return Ok(());
	}
	store.enroll(&args.collector_id)?;
	// Keep SIGINTs received between cancellable operations pending for the next wait.
	let mut interrupt = listen_for_interrupt().context("register collector interrupt handler")?;
	let access = if let Some(access) = access {
		access
	} else {
		ensure!(
			args.pair || !args.once,
			"the collector isn't paired: run it once with --pair, or set token_file"
		);
		// Ask now, and not when the collector runs unattended.
		let mut survey = Survey::default();
		survey.update(&args.journal_dir)?;
		let main = main_commander(&args, &survey, &store)?;
		let token = tokio::select! {
			token = pairing::pair(&client, &server, &store.state) => token?,
			_ = interrupt.recv() => return Ok(()),
		};
		pairing::save(&args.state_dir, &token)?;
		if let Some(main) = main {
			store.bind(&main)?;
		}
		eprintln!("The collector is paired. Its credential is in the state directory");
		if args.pair {
			return Ok(());
		}
		Access::Paired(token)
	};
	eprintln!(
		"The collector is ready. Stream ID: {}. Journal lines waiting to be sent: {}",
		store.state.stream_id,
		store.state.pending.len()
	);
	eprintln!(
		"Looking for new lines in the journal folder {}, up to 256 at a time",
		args.journal_dir.display()
	);
	Collector::new(args, client, server, access, store, interrupt)
		.run()
		.await
}

fn report_pause(store: &Store) {
	eprintln!(
		"The collector is paused and sends nothing. Journal lines waiting to be sent: {}. To go on, start the collector again after this command: {}",
		store.state.pending.len(),
		store.admin_command("resume")
	);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn collector_resolves_its_example_table() -> Result<()> {
		let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
			.parent()
			.unwrap();
		let args: Args = edd_config::try_parse_from(
			"edd-collector",
			[
				"edd-collector".into(),
				"--config".into(),
				root.join("eddington.example.toml").into_os_string(),
			],
		)?;
		assert_eq!(args.collector_id, "example-collector");
		assert_eq!(args.journal_dir, root.join("path/to/journals"));
		assert_eq!(args.token_file, Some(root.join("path/to/collector.token")));
		Ok(())
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn interrupt_between_waits_is_retained() -> Result<()> {
		let mut interrupt = listen_for_interrupt()?;
		let mut witness = listen_for_interrupt()?;
		tokio::select! {
			biased;
			_ = interrupt.recv() => panic!("unexpected initial interrupt"),
			() = std::future::ready(()) => {}
		}
		// Signal this test process while the collector has no receive future.
		// SAFETY: raise takes a number, and Tokio handles SIGINT in this process.
		assert_eq!(unsafe { libc::raise(libc::SIGINT) }, 0);
		assert_eq!(
			tokio::time::timeout(Duration::from_secs(3), witness.recv()).await?,
			Some(())
		);
		tokio::select! {
			biased;
			got = interrupt.recv() => assert_eq!(got, Some(())),
			() = std::future::ready(()) => panic!("interrupt lost between waits"),
		}
		Ok(())
	}
}
