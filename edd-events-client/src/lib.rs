//! The command `eddington events`: prints a commander's live events and can speak them.
//!
//! It connects to the API server at `/v1/commander/events` and reads the stream that
//! `edd-events` describes. `edd-announcements` decides which messages are worth a sentence and
//! writes that sentence. The command prints it. With `--speak` it also reads it aloud, which
//! works on macOS only. A program has one entry point here, [`run_cli`].
//!
//! # Options
//!
//! The server (`--server`), the file with the token (`--token-file`) and the commander
//! (`--commander`) can come from the command line, the environment or `eddington.toml`. The
//! server must use HTTPS unless `--allow-insecure-http` is given.
//!
//! # What it follows
//!
//! The command shows what happens while it is connected. It does not ask for events that it
//! missed, neither after a start nor after a lost connection. The journal on the server has them.
//!
//! It drops the connection and makes a new one if
//!
//! - nothing arrives for 60 to 90 seconds, not even a sign of life from the server,
//! - the server reports that messages were dropped, or
//! - the stream does not begin as expected, for example with an unknown version.
//!
//! It waits 1 second before the next attempt, then longer each time, up to 30 seconds. It treats
//! a refused token or too many subscribers in the same way: it prints the error and tries again
//! until it is stopped.
//!
//! # What it stores
//!
//! The state directory has a lock file, so that one directory serves one client at a time. With
//! `--speak` it also has `audio-ledger.json`. This file lists what was already spoken, so that a
//! restart does not repeat it. Events are not stored.
mod audio;
mod sse;

use anyhow::{Context, Result, anyhow, bail, ensure};
use audio::{Audio, Utterance};
use clap::Parser;
use edd_announcements::{Config, Continuation, Policy, RecentIds, safe_text};
#[cfg(test)]
use edd_events::STREAM_SCHEMA_VERSION;
use edd_events::StreamMessage;
use edd_reader_client::{ServerUrlError, TokenFileError};
use std::{
	collections::BTreeSet,
	fs::OpenOptions,
	path::PathBuf,
	time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CONNECTION: edd_config::Bindings<'static> = edd_config::Bindings {
	root: &[
		edd_config::READER_SERVER,
		edd_config::READER_TOKEN,
		edd_config::READER_HTTP,
		edd_config::READER_COMMANDER,
	],
	subcommand: None,
};

#[derive(Parser)]
#[command(about = "Show what happens to a commander while it happens, and speak it on a Mac")]
#[expect(
	clippy::struct_excessive_bools,
	reason = "The established CLI exposes independent feature switches"
)]
struct Args {
	/// Address of the API server, as a URL.
	#[arg(long)]
	server: String,
	/// File with the token for reading the commander's private data.
	#[arg(long)]
	token_file: PathBuf,
	/// ID of the commander to follow. Needed only if the server has several.
	#[arg(long)]
	commander: Option<String>,
	/// Types of journal events to show, separated by commas.
	#[arg(
		long,
		default_value = edd_announcements::DEFAULT_EVENTS,
		value_delimiter = ','
	)]
	events: Vec<String>,
	/// Cargo capacity of the ship in tonnes, to count the loads that a construction site
	/// still needs. Used until the game reports the capacity of the ship.
	#[arg(long, default_value_t = edd_announcements::DEFAULT_CONSTRUCTION_LOAD_TONNES, value_parser = clap::value_parser!(u64).range(1..))]
	construction_load_tonnes: u64,
	/// Also speak the announcements. This works on macOS only.
	#[arg(long)]
	speak: bool,
	/// Leave out suggestions about bodies worth exploring.
	#[arg(long)]
	no_exploration: bool,
	/// Leave out what is said about first footfalls, but keep other suggestions about
	/// bodies.
	#[arg(long)]
	no_footfall: bool,
	/// Also print how each scanned body was rated and why, as JSON.
	#[arg(long)]
	score_details: bool,
	/// Directory for the lock and for the list of what was already spoken.
	#[arg(long, default_value_os_t = PathBuf::from(edd_config::state_root(std::path::Path::new("."))).join("events-client"))]
	state_dir: PathBuf,
	/// Allow a server address without HTTPS. The token and the events then travel unencrypted.
	#[arg(long)]
	allow_insecure_http: bool,
	/// Do not speak events that are older than this, in seconds: 1 to 3600. They are still
	/// printed.
	#[arg(long, default_value_t = edd_announcements::DEFAULT_MAX_AGE_SECONDS)]
	max_age_seconds: u64,
	/// Shortest time between the starts of two spoken announcements, in seconds.
	#[arg(long, default_value_t = 0)]
	min_speech_seconds: u64,
	/// Speech rate in words per minute: 80 to 400.
	#[arg(long, default_value_t = 210, value_parser = clap::value_parser!(u32).range(80..=400))]
	speech_rate: u32,
	/// A material that you look for, such as yttrium. Bodies that have it are announced,
	/// and so are reports of mining locations on planets.
	#[arg(long)]
	material: Option<String>,
}

fn now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default()
		.as_secs()
}

impl Args {
	fn policy_config(&self) -> Config {
		Config {
			events: self.events.clone(),
			construction_load_tonnes: self.construction_load_tonnes,
			max_age_seconds: self.max_age_seconds,
			no_exploration: self.no_exploration,
			no_footfall: self.no_footfall,
			score_details: self.score_details,
			material: self.material.clone(),
		}
	}
}

/// Why an event is not spoken, in words. See `Observation::suppression`.
fn spoken(reason: &str) -> &str {
	match reason {
		"historical_stale_or_future_timestamp" => {
			"it is too old, happened before the start, or lies in the future"
		}
		"missing_or_invalid_timestamp" => "its time is not known",
		other => other,
	}
}

struct Session {
	policy: Option<Policy>,
	activation: u64,
	greeting_sent: bool,
	#[cfg(any(test, target_os = "macos"))]
	id: String,
	received_count: u64,
	last_kind: Option<String>,
	console: Continuation<Instant>,
}

impl Session {
	fn new() -> Self {
		Self {
			policy: None,
			activation: now(),
			greeting_sent: false,
			#[cfg(any(test, target_os = "macos"))]
			id: uuid::Uuid::new_v4().to_string(),
			received_count: 0,
			last_kind: None,
			console: Continuation::default(),
		}
	}
	fn greeting(&mut self) -> Option<Utterance> {
		if self.greeting_sent {
			return None;
		}
		self.greeting_sent = true;
		Some(Utterance {
			#[cfg(any(test, target_os = "macos"))]
			id: format!("connection:{}", self.id),
			#[cfg(any(test, target_os = "macos"))]
			text: "Eddington event client connected. Speech enabled.".into(),
			#[cfg(any(test, target_os = "macos"))]
			observed_at_unix: now(),
			eligibility_key: None,
			priority: false,
			#[cfg(any(test, target_os = "macos"))]
			body: None,
		})
	}
	fn status(&self) {
		eprintln!(
			"Events received so far: {}. The last one: {}",
			self.received_count,
			self.last_kind.as_deref().unwrap_or("none")
		);
	}

	fn message(
		&mut self,
		message: &StreamMessage,
		args: &Args,
		audio: Option<&Audio>,
	) -> Result<()> {
		if let StreamMessage::Event { event } = message {
			self.received_count = self.received_count.saturating_add(1);
			self.last_kind = Some(safe_text(&event.kind));
		}
		let update = self
			.policy
			.get_or_insert_with(|| {
				Policy::with_seen(args.policy_config(), self.activation, RecentIds::default())
			})
			.update(message, now())?;
		if update.reset_continuation {
			self.console = Continuation::default();
			if let Some(audio) = audio {
				audio.reset_continuation();
			}
		}
		if let Some(audio) = audio {
			if let Some(keys) = update.snapshot_keys {
				audio.update_eligibility(keys);
			}
			if let Some(keys) = update.scoring_keys {
				audio.update_scoring_eligibility(keys);
			}
		}
		match message {
			StreamMessage::Ready {
				latest_sequence, ..
			} => {
				if let Some(audio) = audio
					&& let Some(greeting) = self.greeting()
				{
					audio.offer(greeting);
				}
				eprintln!(
					"Connected to the server. Speech is {}. Only events after number {latest_sequence} are shown, of these types: {}",
					if audio.is_some() { "on" } else { "off" },
					args.events.join(", ")
				);
			}
			StreamMessage::Lagged { dropped } => {
				eprintln!("warning: {dropped} updates were missed and will not be shown");
				bail!("the connection could not keep up with the server");
			}
			_ => {}
		}
		if let Some((body, assessment)) = update.assessment {
			println!("Rating of body {body}: {assessment}");
		}
		for observation in update.observations {
			let at = Instant::now();
			let display = self
				.console
				.text(&observation.display, observation.body.as_ref(), at);
			if !display.is_empty() {
				println!("{}: {}", observation.kind, display);
				self.console.record(observation.body.as_ref(), at);
			}
			if let Some(audio) = audio {
				if let Some(speech) = observation.speech {
					audio.offer(speech.into());
				} else if let Some(reason) = observation.suppression {
					eprintln!(
						"Not spoken: {}, because {}",
						observation.kind,
						spoken(reason)
					);
				}
			}
		}
		Ok(())
	}
}

async fn connection(
	client: &reqwest::Client,
	endpoint: &reqwest::Url,
	token: &str,
	session: &mut Session,
	args: &Args,
	audio: Option<&Audio>,
) -> Result<()> {
	let response = client
		.get(endpoint.clone())
		.bearer_auth(token)
		.header("Accept", "text/event-stream")
		.send()
		.await
		.map_err(|error| {
			// The address is long, since it names all events.
			let cause = anyhow::Error::new(error.without_url());
			let server = endpoint.origin().ascii_serialization();
			anyhow!("cannot reach the server {server}: {cause:#}")
		})?;
	let status = response.status();
	ensure!(
		status.is_success(),
		"the server answered {status}{}",
		if matches!(status.as_u16(), 400 | 404) {
			". Name one of its commanders with --commander"
		} else {
			""
		}
	);
	let content_type = response
		.headers()
		.get(reqwest::header::CONTENT_TYPE)
		.and_then(|v| v.to_str().ok())
		.unwrap_or("");
	ensure!(
		content_type.split(';').next() == Some("text/event-stream"),
		"the server did not answer with events. Check the address in --server"
	);
	let mut response = response;
	let mut decoder = sse::Decoder::new();
	let mut ready = false;
	let mut status = tokio::time::interval(Duration::from_secs(30));
	status.tick().await;
	let mut last_chunk = Instant::now();
	let mut last_status_count = session.received_count;
	loop {
		let chunk = tokio::select! {
			chunk = response.chunk() => {
				chunk.map_err(|error| anyhow!("the connection broke: {}", error.without_url()))?
			}
			_ = status.tick() => {
				if session.received_count != last_status_count {
					session.status();
					last_status_count = session.received_count;
				}
				ensure!(last_chunk.elapsed() < Duration::from_secs(60), "the server has sent nothing for 60 seconds");
				continue;
			}
		};
		let Some(chunk) = chunk else {
			bail!("the server ended the connection");
		};
		last_chunk = Instant::now();
		ensure!(
			chunk.len() <= edd_events::MAX_FRAME_BYTES * 2,
			"the server sent too much at once"
		);
		for frame in decoder.feed(&chunk)? {
			if frame.event != "edda" {
				continue;
			}
			let message: StreamMessage = serde_json::from_str(&frame.data)
				.context("the server sent something that this version does not understand")?;
			if matches!(message, StreamMessage::Ready { .. }) {
				ready = true;
			}
			ensure!(ready, "the server did not begin as expected");
			session.message(&message, args, audio)?;
		}
	}
}

/// The stream of the events that the client announces.
fn endpoint(args: &Args) -> Result<reqwest::Url> {
	let server =
		edd_reader_client::server_url(&args.server, args.allow_insecure_http).map_err(|error| {
			match error {
				ServerUrlError::Parse(error) => error.into(),
				ServerUrlError::PrivateComponents => anyhow::Error::new(error),
				ServerUrlError::Scheme => {
					anyhow!("HTTPS required; use --allow-insecure-http only for local development")
				}
			}
		})?;
	let mut endpoint = server.join("/v1/commander/events")?;
	let policy_config = args.policy_config();
	let subscriptions = policy_config.subscriptions();
	ensure!(
		subscriptions.len() <= 64,
		"--events has too many types. There may be at most 64, together with those that the client needs itself"
	);
	endpoint.query_pairs_mut().append_pair(
		"types",
		&subscriptions.into_iter().collect::<Vec<_>>().join(","),
	);
	if let Some(commander) = &args.commander {
		endpoint
			.query_pairs_mut()
			.append_pair("commander", commander);
	}
	Ok(endpoint)
}

/// Follows the events of a commander and announces them, until Ctrl-C.
///
/// `input` is the command line, with the name of the program first. If the options are wrong or
/// help was asked for, this prints the text and ends the process.
///
/// A lost connection is not an error: the command connects again.
///
/// # Errors
/// Returns an error if the settings are invalid, the token file cannot be read, or another
/// client uses the state directory.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args: Args = edd_config::parse_or_exit(edd_config::try_parse_profile_from(
		"edd-events-client",
		std::path::Path::new(""),
		input,
		CONNECTION,
		|key| std::env::var_os(key),
	))?;
	ensure!(
		!args.events.is_empty() && args.events.len() <= 64,
		"--events needs 1 to 64 types of events"
	);
	ensure!(
		args.events.iter().all(|kind| !kind.is_empty()
			&& kind.len() <= 64
			&& kind.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')),
		"each type in --events must have 1 to 64 letters, digits or underscores"
	);
	ensure!(
		args.max_age_seconds > 0 && args.max_age_seconds <= 3600,
		"--max-age-seconds must be 1 to 3600"
	);
	let endpoint = endpoint(&args)?;
	let token =
		edd_reader_client::read_token_file(&args.token_file).map_err(|error| match error {
			TokenFileError::Open(error) | TokenFileError::Read(error) => {
				anyhow::Error::new(error).context("cannot read the token file")
			}
			TokenFileError::TooLarge | TokenFileError::Empty => anyhow::Error::new(error),
		})?;
	std::fs::create_dir_all(&args.state_dir)?;
	let lock = OpenOptions::new()
		.create(true)
		.truncate(false)
		.read(true)
		.write(true)
		.open(args.state_dir.join("client.lock"))?;
	fs2::FileExt::try_lock_exclusive(&lock)
		.context("another event client is using this state directory")?;
	let audio = if args.speak {
		Some(Audio::mac(
			args.state_dir.join("audio-ledger.json"),
			args.max_age_seconds,
			args.min_speech_seconds,
			args.speech_rate,
		)?)
	} else {
		None
	};
	let client = edd_reader_client::client_builder()
		.connect_timeout(Duration::from_secs(10))
		.build()?;
	let mut session = Session::new();
	let work = async {
		let mut delay = 1;
		loop {
			if let Err(error) = connection(
				&client,
				&endpoint,
				token.expose_secret(),
				&mut session,
				&args,
				audio.as_ref(),
			)
			.await
			{
				if let Some(audio) = &audio {
					audio.update_eligibility(BTreeSet::new());
					audio.update_scoring_eligibility(BTreeSet::new());
				}
				eprintln!("warning: {error}. Connecting again in {delay} s");
			}
			tokio::time::sleep(Duration::from_secs(delay)).await;
			delay = (delay * 2).min(30);
		}
	};
	tokio::select! { _ = work => {}, _ = tokio::signal::ctrl_c() => {} }
	// Dropping Audio stops the queue, kills/reaps any owned say child and joins its worker.
	drop(audio);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn a_live_loadout_without_an_announcement_subscription_is_accepted() {
		let args = Args::try_parse_from([
			"edd-events-client",
			"--server",
			"http://127.0.0.1:8733",
			"--token-file",
			"synthetic.token",
			"--events",
			"ColonisationConstructionDepot",
		])
		.unwrap();
		let mut session = Session::new();
		session
			.message(
				&StreamMessage::Ready {
					schema_version: STREAM_SCHEMA_VERSION,
					live_only: true,
					latest_sequence: 10,
				},
				&args,
				None,
			)
			.unwrap();
		let mut loadout = edd_events::JournalEvent {
			id: "loadout-11".into(),
			sequence: 11,
			kind: "Loadout".into(),
			observed_at: None,
			received_at_unix: 0,
			system_address: None,
			payload: serde_json::json!({"event":"Loadout", "CargoCapacity":784}),
			replay: true,
		};
		session
			.message(
				&StreamMessage::Event {
					event: loadout.clone(),
				},
				&args,
				None,
			)
			.unwrap();
		loadout.replay = false;
		session
			.message(
				&StreamMessage::Event {
					event: loadout.clone(),
				},
				&args,
				None,
			)
			.unwrap();
		loadout.payload["CargoCapacity"] = serde_json::json!(64);
		session
			.message(&StreamMessage::Event { event: loadout }, &args, None)
			.unwrap();
		assert_eq!(session.received_count, 3);
		assert_eq!(session.last_kind.as_deref(), Some("Loadout"));
	}

	#[test]
	fn connection_confirmation_is_once_per_client_process_not_per_reconnect() {
		let mut session = Session::new();
		let greeting = session.greeting().unwrap();
		assert_eq!(
			greeting.text,
			"Eddington event client connected. Speech enabled."
		);
		assert!(greeting.eligibility_key.is_none());
		assert!(session.greeting().is_none());
		assert_ne!(Session::new().greeting().unwrap().id, greeting.id);
	}
}
#[test]
fn default_subscriptions_include_hotspots_but_omit_embark_and_disembark() {
	let args = Args::try_parse_from([
		"edd-events-client",
		"--server",
		"http://127.0.0.1:8733",
		"--token-file",
		"synthetic.token",
	])
	.unwrap();
	for kind in [
		"CrimeBountyPayoff",
		"LaunchSRV",
		"DockSRV",
		"SAASignalsFound",
		"ColonisationConstructionDepot",
		"ColonisationContribution",
	] {
		assert!(args.events.iter().any(|subscribed| subscribed == kind));
	}
	for kind in ["Disembark", "Embark"] {
		assert!(!args.events.iter().any(|subscribed| subscribed == kind));
	}
	assert!(!args.speak);
	assert_eq!(args.speech_rate, 210);
	assert_eq!(args.min_speech_seconds, 0);
	assert!(args.material.is_none());
	assert_eq!(args.construction_load_tonnes, 1265);
	let explicit = Args::try_parse_from([
		"edd-events-client",
		"--server",
		"http://127.0.0.1:8733",
		"--token-file",
		"synthetic.token",
		"--events",
		"Bounty",
	])
	.unwrap();
	assert_eq!(explicit.events, vec!["Bounty"]); // explicit choices remain explicit
}

#[cfg(test)]
mod profile_tests {
	use super::*;

	#[test]
	fn example_profile_resolves_events_options_and_keeps_speech_opt_in() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		std::fs::write(
			root.join("eddington.toml"),
			include_str!("../../eddington.example.toml"),
		)
		.unwrap();
		let parse = |args: &[&str], env: Option<&str>| {
			edd_config::try_parse_profile_from::<Args>(
				"edd-events-client",
				root,
				std::iter::once("edd-events-client")
					.chain(args.iter().copied())
					.map(Into::into),
				CONNECTION,
				|key| {
					(key == "EDDINGTON_READER_TOKEN_FILE")
						.then_some(env)
						.flatten()
						.map(Into::into)
				},
			)
			.unwrap()
		};
		let args = parse(&[], None);
		assert_eq!(args.server, "http://127.0.0.1:8733");
		assert_eq!(args.token_file, root.join("path/to/reader.token"));
		assert_eq!(args.state_dir, root.join("path/to/events-state"));
		assert!(args.allow_insecure_http);
		assert!(!args.speak);

		std::fs::write(
			root.join("config.toml"),
			"server='https://config.example.test'\ntoken_file='config.token'",
		)
		.unwrap();
		let args = parse(&["--config=config.toml"], Some("environment.token"));
		assert_eq!(args.server, "https://config.example.test");
		assert_eq!(args.token_file, PathBuf::from("environment.token"));
		let args = parse(
			&[
				"--server",
				"https://cli.example.test",
				"--token-file=cli.token",
				"--speak",
			],
			Some("environment.token"),
		);
		assert_eq!(args.server, "https://cli.example.test");
		assert_eq!(args.token_file, PathBuf::from("cli.token"));
		assert!(args.speak);
	}
}
