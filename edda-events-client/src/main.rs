mod audio;
mod continuation;
mod sse;

use anyhow::{Context, Result, bail, ensure};
use audio::{Audio, Utterance};
use clap::Parser;
use continuation::{BodyMessage, Continuation};
use edda_events::{STREAM_SCHEMA_VERSION, StreamMessage};
use edda_exploration::Opportunity;
use edda_exploration_scoring::{Alert, Category, ScoringState};
use edda_reader_client::{ServerUrlError, TokenFileError};
use std::{
	collections::{BTreeSet, VecDeque},
	fs::OpenOptions,
	path::PathBuf,
	time::{Duration, SystemTime, UNIX_EPOCH},
};

const FOOTFALL_PHRASE: &str = " A prior scan reported no footfall.";
const MAX_SEEN: usize = 4096;
const SCORING_CONTEXT_EVENTS: &[&str] = &[
	"Scan",
	"FSSBodySignals",
	"SAASignalsFound",
	"SAAScanComplete",
	"ScanOrganic",
];
const SYSTEM_CONTEXT_EVENTS: &[&str] = &["Location", "FSDJump", "CarrierJump"];
// Internal context events are received even when they are not announced.
const CARGO_CONTEXT_EVENTS: &[&str] = &[
	"Loadout",
	"ShipyardSwap",
	"ShipyardNew",
	"ModuleBuy",
	"ModuleSell",
	"ModuleStore",
	"ModuleRetrieve",
	"ModuleSwap",
	"MassModuleStore",
];

const CONNECTION: edda_config::Bindings<'static> = edda_config::Bindings {
	root: &[
		edda_config::READER_SERVER,
		edda_config::READER_TOKEN,
		edda_config::READER_HTTP,
	],
	subcommand: None,
};

#[derive(Parser)]
#[command(about = "Private live Edda journal confirmations and exploration suggestions")]
struct Args {
	#[arg(long)]
	server: String,
	#[arg(long)]
	token_file: PathBuf,
	#[arg(
		long,
		default_value = "Bounty,CommitCrime,Touchdown,Docked,FSDJump,LaunchSRV,DockSRV,Scan,FSSDiscoveryScan,FSSBodySignals,FSSAllBodiesFound,SAAScanComplete,SAASignalsFound,ScanOrganic,ColonisationConstructionDepot,ColonisationContribution",
		value_delimiter = ','
	)]
	events: Vec<String>,
	/// Starting cargo capacity until a live Loadout reports CargoCapacity (tonnes).
	#[arg(long, default_value_t = 1265, value_parser = clap::value_parser!(u64).range(1..))]
	construction_load_tonnes: u64,
	/// Opt in to macOS speech. Without this flag, only terminal summaries are printed.
	#[arg(long)]
	speak: bool,
	#[arg(long)]
	no_exploration: bool,
	/// Print structured category scores and reasons alongside normal summaries.
	#[arg(long)]
	score_details: bool,
	#[arg(long, default_value = ".edda/events-client")]
	state_dir: PathBuf,
	#[arg(long)]
	allow_insecure_http: bool,
	#[arg(long, default_value_t = 120)]
	max_age_seconds: u64,
	#[arg(long, default_value_t = 0)]
	min_speech_seconds: u64,
	/// Speech rate in words per minute.
	#[arg(long, default_value_t = 210, value_parser = clap::value_parser!(u32).range(80..=400))]
	speech_rate: u32,
	/// Specific material being sought; enables planetary mining-location reports.
	#[arg(long)]
	material: Option<String>,
}

fn now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default()
		.as_secs()
}

fn timestamp(value: Option<&str>) -> Option<u64> {
	let date = chrono::DateTime::parse_from_rfc3339(value?).ok()?;
	u64::try_from(date.timestamp()).ok()
}

fn component_fresh(observed: u64, time: u64, max_age: u64) -> bool {
	observed <= time.saturating_add(5) && time.saturating_sub(observed) <= max_age
}

fn safe_text(text: &str) -> String {
	text.chars().filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')).take(400).collect()
}

fn body_message(
	event: &serde_json::Value,
	system: Option<&str>,
	text: &str,
) -> Option<BodyMessage> {
	let label = edda_event_narration::scan_body_label(event)?;
	let kind = event.get("event")?.as_str()?;
	let followup = match kind {
		"Scan" => text
			.strip_prefix(&format!("Scanned {label}."))?
			.trim()
			.to_owned(),
		"FSSBodySignals" | "SAASignalsFound" => {
			text.strip_prefix(&format!("{label}."))?.trim().to_owned()
		}
		"SAAScanComplete" => "Detailed surface scan complete.".into(),
		_ => return None,
	};
	Some(BodyMessage {
		system: system?.to_owned(),
		name: event.get("BodyName")?.as_str()?.to_owned(),
		followup: safe_text(&followup),
	})
}

fn decorate_score_alerts(
	event: &serde_json::Value,
	narration: &mut edda_event_narration::Narration,
	body: &mut Option<BodyMessage>,
	alerts: &[Alert],
	system: Option<&str>,
) {
	let label = edda_event_narration::scan_body_label(event).unwrap_or_else(|| "Body".into());
	let mut details = body
		.as_ref()
		.map(|body| body.followup.clone())
		.unwrap_or_else(|| narration.text.clone());
	if alerts
		.iter()
		.any(|alert| alert.category == Category::Biology)
		&& let Some(count) = event
			.get("Signals")
			.and_then(serde_json::Value::as_array)
			.and_then(|rows| {
				rows.iter()
					.find(|row| row["Type"] == "$SAA_SignalType_Biological;")
			})
			.and_then(|row| row["Count"].as_u64())
	{
		details = details
			.strip_prefix(&format!("Biological signals: {count}."))
			.unwrap_or(&details)
			.trim()
			.to_owned();
	}
	let followup = format!(
		"{} {}",
		alerts
			.iter()
			.map(|alert| alert.text.as_str())
			.collect::<Vec<_>>()
			.join(" "),
		details
	)
	.trim()
	.to_owned();
	narration.text = safe_text(&format!("{label}. {followup}"));
	*body = system
		.zip(event.get("BodyName").and_then(serde_json::Value::as_str))
		.map(|(system, name)| BodyMessage {
			system: system.into(),
			name: name.into(),
			followup: safe_text(&followup),
		});
}

fn derived(
	opportunity: &Opportunity,
	cutoff: u64,
	activation: u64,
	time: u64,
	max_age: u64,
	system: Option<(&str, &str)>,
) -> Option<Utterance> {
	let observed = timestamp(opportunity.evidence_change_observed_at.as_deref())?;
	if opportunity.evidence_change_sequence <= cutoff
		|| observed < activation.saturating_sub(5)
		|| !component_fresh(observed, time, max_age)
		|| !component_fresh(
			timestamp(opportunity.landable_observed_at.as_deref())?,
			time,
			max_age,
		)
		|| !component_fresh(
			timestamp(opportunity.biology_observed_at.as_deref())?,
			time,
			max_age,
		) {
		return None;
	}
	let system_name = system
		.filter(|(address, _)| *address == opportunity.system_address)
		.map(|(_, name)| name);
	let label_event =
		serde_json::json!({"BodyName":opportunity.body_name,"StarSystem":system_name});
	let label =
		edda_event_narration::scan_body_label(&label_event).unwrap_or_else(|| "Body".into());
	let mut text = format!(
		"{label}. Alert: Exploration opportunity. {} biological signals. Suggest DSS scan. Landable.",
		opportunity.biological_signals
	);
	if opportunity
		.reason_codes
		.iter()
		.any(|code| code == "FOOTFALL_REPORTED_ABSENT")
		&& timestamp(opportunity.footfall_observed_at.as_deref())
			.is_some_and(|at| component_fresh(at, time, max_age))
	{
		text.push_str(FOOTFALL_PHRASE);
	}
	let id = format!("{}:{}", opportunity.id, opportunity.evidence_key);
	Some(Utterance {
		eligibility_key: Some(id.clone()),
		priority: true,
		id,
		text: safe_text(&text.replace(&label, &edda_event_narration::spoken_label(&label))),
		#[cfg(any(test, target_os = "macos"))]
		observed_at_unix: observed,
		body: Some(BodyMessage {
			system: opportunity.system_address.clone(),
			name: opportunity.body_name.clone(),
			followup: safe_text(text.strip_prefix(&format!("{label}. ")).unwrap_or(&text)),
		}),
	})
}

struct Session {
	cutoff: Option<u64>,
	activation: u64,
	seen: VecDeque<String>,
	greeting_sent: bool,
	session_id: String,
	received_count: u64,
	last_kind: Option<String>,
	cargo_capacity: Option<u64>,
	system_address: Option<String>,
	system_name: Option<String>,
	scans: VecDeque<String>,
	console: Continuation,
	scoring: ScoringState,
}

impl Session {
	fn new() -> Self {
		Self {
			cutoff: None,
			activation: now(),
			seen: VecDeque::new(),
			greeting_sent: false,
			session_id: uuid::Uuid::new_v4().to_string(),
			received_count: 0,
			last_kind: None,
			cargo_capacity: None,
			system_address: None,
			system_name: None,
			scans: VecDeque::new(),
			console: Continuation::default(),
			scoring: ScoringState::default(),
		}
	}
	fn contextual_payload(&mut self, event: &edda_events::JournalEvent) -> serde_json::Value {
		let mut payload = event.payload.clone();
		let address = event.system_address.clone().or_else(|| {
			payload.get("SystemAddress").and_then(|v| {
				v.as_u64()
					.map(|v| v.to_string())
					.or_else(|| v.as_str().map(str::to_owned))
			})
		});
		if address
			.as_ref()
			.is_some_and(|value| Some(value) != self.system_address.as_ref())
			|| SYSTEM_CONTEXT_EVENTS.contains(&event.kind.as_str())
		{
			self.system_name = None;
			self.system_address = None;
			self.scans.clear();
		}
		if address.is_some() {
			self.system_address = address;
		}
		if let Some(name) = payload
			.get("StarSystem")
			.and_then(serde_json::Value::as_str)
			.filter(|name| !name.trim().is_empty())
		{
			self.system_name = Some(name.to_owned());
		} else if let Some(name) = &self.system_name {
			payload["StarSystem"] = serde_json::json!(name);
		}
		if payload.get("SystemAddress").is_none()
			&& let Some(address) = &self.system_address
		{
			payload["SystemAddress"] = serde_json::json!(address);
		}
		payload
	}

	fn new_scan(&mut self, text: &str) -> bool {
		if self.scans.iter().any(|prior| prior == text) {
			return false;
		}
		self.scans.push_back(text.to_owned());
		while self.scans.len() > 128 {
			self.scans.pop_front();
		}
		true
	}

	fn observe_cargo(&mut self, kind: &str, payload: &serde_json::Value) {
		if kind == "Loadout" {
			self.cargo_capacity = payload
				.get("CargoCapacity")
				.and_then(serde_json::Value::as_u64);
		} else if CARGO_CONTEXT_EVENTS.contains(&kind) {
			// Do not keep a previous ship's capacity after a swap or refit.
			self.cargo_capacity = None;
		}
	}
	fn greeting(&mut self) -> Option<Utterance> {
		if self.greeting_sent {
			return None;
		}
		self.greeting_sent = true;
		Some(Utterance {
			id: format!("connection:{}", self.session_id),
			text: "Edda event client connected. Speech enabled.".into(),
			#[cfg(any(test, target_os = "macos"))]
			observed_at_unix: now(),
			eligibility_key: None,
			priority: false,
			body: None,
		})
	}
	fn status(&self) {
		eprintln!(
			"event client status: received={}, last_kind={}",
			self.received_count,
			self.last_kind.as_deref().unwrap_or("none")
		);
	}
	fn remember(&mut self, id: &str) -> bool {
		if self.seen.iter().any(|seen| seen == id) {
			return false;
		}
		self.seen.push_back(id.into());
		while self.seen.len() > MAX_SEEN {
			self.seen.pop_front();
		}
		true
	}

	fn message(
		&mut self,
		message: StreamMessage,
		args: &Args,
		audio: Option<&Audio>,
	) -> Result<()> {
		match message {
			StreamMessage::Ready {
				schema_version,
				live_only,
				latest_sequence,
			} => {
				ensure!(
					schema_version == STREAM_SCHEMA_VERSION && live_only,
					"server event-stream version/live-only contract mismatch"
				);
				self.cargo_capacity = None;
				self.system_name = None;
				self.system_address = None;
				self.scans.clear();
				self.console = Continuation::default();
				self.scoring.clear();
				if let Some(audio) = audio {
					audio.reset_continuation();
				}
				self.cutoff = Some(self.cutoff.unwrap_or(0).max(latest_sequence));
				if let Some(audio) = audio {
					audio.update_eligibility(BTreeSet::new());
					audio.update_scoring_eligibility(BTreeSet::new());
					if let Some(greeting) = self.greeting() {
						audio.offer(greeting);
					}
				}
				eprintln!(
					"event stream connected; latest_sequence={latest_sequence}; subscriptions={}; historical prefix excluded; speech={}",
					args.events.join(","),
					audio.is_some()
				);
			}
			StreamMessage::Event { event } => {
				self.received_count = self.received_count.saturating_add(1);
				self.last_kind = Some(safe_text(&event.kind));
				let cutoff = self.cutoff.context("event received before stream ready")?;
				if event.replay
					|| event.sequence <= cutoff
					|| event
						.payload
						.get("event")
						.and_then(serde_json::Value::as_str)
						!= Some(event.kind.as_str())
					|| event.id.is_empty()
					|| event.id.len() > 256
				{
					return Ok(());
				}
				if !self.remember(&event.id) {
					return Ok(());
				}
				self.observe_cargo(&event.kind, &event.payload);
				let previous_system = self.system_address.clone();
				let mut payload = self.contextual_payload(&event);
				if previous_system != self.system_address
					|| SYSTEM_CONTEXT_EVENTS.contains(&event.kind.as_str())
				{
					self.console = Continuation::default();
					self.scoring.clear();
					if let Some(audio) = audio {
						audio.reset_continuation();
					}
				}
				self.scoring.set_material_target(args.material.as_deref());
				let observation = self.scoring.observe(&payload);
				if let Some(audio) = audio {
					audio.update_scoring_eligibility(if args.no_exploration {
						BTreeSet::new()
					} else {
						self.scoring.eligible_keys().into_iter().collect()
					});
				}
				if let Some(observation) = &observation
					&& payload.get("BodyName").is_none()
					&& let Some(name) = self
						.scoring
						.evidence(observation.body_id)
						.and_then(|e| e.name.as_ref())
				{
					payload["BodyName"] = serde_json::json!(name);
				}
				if !args.events.contains(&event.kind) {
					return Ok(());
				}
				let Some(mut narration) = edda_event_narration::narrate_with_options(
					&payload,
					self.cargo_capacity.unwrap_or(args.construction_load_tonnes),
					args.material.is_some(),
				) else {
					return Ok(());
				};
				if event.kind == "Scan"
					&& !self.new_scan(&narration.text)
					&& observation.as_ref().is_none_or(|o| o.alerts.is_empty())
				{
					return Ok(());
				}
				let mut body = body_message(
					&payload,
					self.system_address.as_deref(),
					&safe_text(&narration.text),
				);
				let mut priority = false;
				let mut scoring_key = None;
				if let Some(observation) = observation {
					if args.score_details {
						println!(
							"Assessment body {}: {}",
							observation.body_id,
							serde_json::to_string(&observation.assessment)?
						);
					}
					let fresh = observation.required_times.iter().all(|time| {
						timestamp(time.as_deref()).is_some_and(|at| {
							at >= self.activation.saturating_sub(5)
								&& component_fresh(at, now(), args.max_age_seconds)
						})
					});
					if !args.no_exploration && fresh && !observation.alerts.is_empty() {
						priority = true;
						scoring_key = Some(observation.eligibility_key.clone());
						decorate_score_alerts(
							&payload,
							&mut narration,
							&mut body,
							&observation.alerts,
							self.system_address.as_deref(),
						);
						self.scoring
							.acknowledge(observation.body_id, &observation.alerts);
					}
				}
				let text = safe_text(&narration.text);
				let at = std::time::Instant::now();
				let display = self.console.text(&text, body.as_ref(), at);
				if !display.is_empty() {
					println!("{}: {}", narration.kind, display);
					self.console.record(body.as_ref(), at);
				}
				if let Some(audio) = audio {
					match timestamp(event.observed_at.as_deref()) {
						Some(observed)
							if observed >= self.activation.saturating_sub(5)
								&& component_fresh(observed, now(), args.max_age_seconds) =>
						{
							audio.offer(Utterance {
								id: event.id,
								text: safe_text(&edda_event_narration::speech_text(
									&payload, &narration,
								)),
								#[cfg(any(test, target_os = "macos"))]
								observed_at_unix: observed,
								eligibility_key: scoring_key,
								priority,
								body: body.map(|mut body| {
									body.followup = safe_text(&edda_event_narration::speech_text(
										&payload,
										&edda_event_narration::Narration {
											kind: narration.kind.clone(),
											text: body.followup,
										},
									));
									body
								}),
							});
						}
						Some(_) => eprintln!(
							"event audio suppressed: kind={} reason=historical_stale_or_future_timestamp",
							narration.kind
						),
						None => eprintln!(
							"event audio suppressed: kind={} reason=missing_or_invalid_timestamp",
							narration.kind
						),
					}
				}
			}
			StreamMessage::Snapshot { snapshot } => {
				let cutoff = self
					.cutoff
					.context("snapshot received before stream ready")?;
				if snapshot.topic != "exploration" {
					return Ok(());
				}
				let values = snapshot
					.payload
					.get("opportunities")
					.and_then(serde_json::Value::as_array)
					.context("invalid exploration snapshot")?;
				ensure!(
					values.len() <= 128,
					"exploration snapshot exceeds candidate limit"
				);
				let mut opportunities = Vec::new();
				for value in values {
					let opportunity: Opportunity = serde_json::from_value(value.clone())?;
					if snapshot.system_address.as_deref()
						== Some(opportunity.system_address.as_str())
					{
						opportunities.push(opportunity);
					}
				}
				let keys = if args.no_exploration {
					BTreeSet::new()
				} else {
					opportunities
						.iter()
						.map(|o| format!("{}:{}", o.id, o.evidence_key))
						.collect()
				};
				if let Some(audio) = audio {
					audio.update_eligibility(keys);
				}
				if args.no_exploration {
					return Ok(());
				}
				for opportunity in opportunities {
					if self
						.scoring
						.has_biology(&opportunity.system_address, opportunity.body_id)
					{
						continue;
					}
					if let Some(item) = derived(
						&opportunity,
						cutoff,
						self.activation,
						now(),
						args.max_age_seconds,
						self.system_address
							.as_deref()
							.zip(self.system_name.as_deref()),
					) && self.remember(&item.id)
					{
						let at = std::time::Instant::now();
						let display = self.console.text(&item.text, item.body.as_ref(), at);
						if !display.is_empty() {
							println!("Exploration: {}", display);
							self.console.record(item.body.as_ref(), at);
						}
						if let Some(audio) = audio {
							audio.offer(item);
						}
					}
				}
			}
			StreamMessage::Lagged { dropped } => {
				if let Some(audio) = audio {
					audio.update_eligibility(BTreeSet::new());
					audio.update_scoring_eligibility(BTreeSet::new());
				}
				eprintln!("event stream missed {dropped} updates; reconnecting live-only");
				bail!("event stream lagged");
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
		.await?;
	ensure!(
		response.status().is_success(),
		"event stream returned {}",
		response.status()
	);
	let content_type = response
		.headers()
		.get(reqwest::header::CONTENT_TYPE)
		.and_then(|v| v.to_str().ok())
		.unwrap_or("");
	ensure!(
		content_type.split(';').next() == Some("text/event-stream"),
		"server response is not SSE"
	);
	let mut response = response;
	let mut decoder = sse::Decoder::new();
	let mut ready = false;
	let mut status = tokio::time::interval(Duration::from_secs(30));
	status.tick().await;
	let mut last_chunk = std::time::Instant::now();
	let mut last_status_count = session.received_count;
	loop {
		let chunk = tokio::select! {
			chunk = response.chunk() => chunk?,
			_ = status.tick() => {
				if session.received_count != last_status_count {
					session.status();
					last_status_count = session.received_count;
				}
				ensure!(last_chunk.elapsed() < Duration::from_secs(60), "event stream heartbeat timed out");
				continue;
			}
		};
		let Some(chunk) = chunk else {
			bail!("event stream disconnected");
		};
		last_chunk = std::time::Instant::now();
		ensure!(
			chunk.len() <= edda_events::MAX_FRAME_BYTES * 2,
			"event stream chunk exceeds limit"
		);
		for frame in decoder.feed(&chunk)? {
			if frame.event != "edda" {
				continue;
			}
			let message: StreamMessage =
				serde_json::from_str(&frame.data).context("invalid event stream message")?;
			if matches!(message, StreamMessage::Ready { .. }) {
				ready = true;
			}
			ensure!(ready, "event stream omitted ready message");
			session.message(message, args, audio)?;
		}
	}
}

#[tokio::main]
async fn main() -> Result<()> {
	let args: Args = edda_config::parse_or_exit(edda_config::try_parse_profile(
		"edda-events-client",
		CONNECTION,
	))?;
	ensure!(
		!args.events.is_empty() && args.events.len() <= 64,
		"subscribe to 1–64 event kinds"
	);
	ensure!(
		args.events.iter().all(|kind| !kind.is_empty()
			&& kind.len() <= 64
			&& kind.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')),
		"event kinds must be bounded ASCII alphanumeric/underscore names"
	);
	ensure!(
		args.max_age_seconds > 0 && args.max_age_seconds <= 3600,
		"max age must be 1–3600 seconds"
	);
	let server = edda_reader_client::server_url(&args.server, args.allow_insecure_http).map_err(
		|error| match error {
			ServerUrlError::Parse(error) => error.into(),
			ServerUrlError::PrivateComponents => anyhow::Error::new(error),
			ServerUrlError::Scheme => anyhow::anyhow!(
				"HTTPS required; HTTP needs explicit --allow-insecure-http for development LAN"
			),
		},
	)?;
	let mut endpoint = server.join("/v1/commander/events")?;
	let mut subscriptions: BTreeSet<_> = args.events.iter().map(String::as_str).collect();
	subscriptions.extend(CARGO_CONTEXT_EVENTS.iter().copied());
	subscriptions.extend(SYSTEM_CONTEXT_EVENTS.iter().copied());
	subscriptions.extend(SCORING_CONTEXT_EVENTS.iter().copied());
	ensure!(
		subscriptions.len() <= 64,
		"subscriptions plus cargo context exceed 64 event kinds"
	);
	endpoint.query_pairs_mut().append_pair(
		"types",
		&subscriptions.into_iter().collect::<Vec<_>>().join(","),
	);
	let token =
		edda_reader_client::read_token_file(&args.token_file).map_err(|error| match error {
			TokenFileError::Open(error) | TokenFileError::Read(error) => {
				anyhow::Error::new(error).context("read token file")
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
		.context("another event client uses this state directory")?;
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
	let client = edda_reader_client::client_builder()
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
				eprintln!("{error}; retrying in {delay}s");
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
	fn opportunity() -> Opportunity {
		serde_json::from_value(serde_json::json!({"id":"bio:1", "evidence_key":"facts", "rule_version":1, "system_address":"42", "body_id":7, "body_name":"Example", "biological_signals":2, "was_mapped":false, "footfall_status":"reported_absent", "reason_codes":["FOOTFALL_REPORTED_ABSENT"], "observed_at":"1970-01-01T00:01:40Z", "source_sequence":11, "evidence_change_sequence":11, "evidence_change_observed_at":"1970-01-01T00:01:40Z", "landable_observed_at":"1970-01-01T00:01:39Z", "biology_observed_at":"1970-01-01T00:01:38Z", "footfall_observed_at":"1970-01-01T00:01:37Z", "explanation":"", "speech_text":format!("Consider a detailed surface scan.{FOOTFALL_PHRASE}")})).unwrap()
	}
	#[test]
	fn score_alerts_lead_without_repeating_signal_counts() {
		let mut state = ScoringState::default();
		state.observe(&serde_json::json!({"event":"Scan","SystemAddress":42,"BodyID":15,"PlanetClass":"Rocky body","Landable":true}));
		let event = serde_json::json!({"event":"FSSBodySignals","BodyName":"Example A 5 a","StarSystem":"Example","SystemAddress":42,"BodyID":15,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":6},{"Type":"$PlanetaryMiningLocation_Name;","Count":9}]});
		let observation = state.observe(&event).unwrap();
		let mut narration = edda_event_narration::narrate(&event).unwrap();
		let mut body = body_message(&event, Some("42"), &narration.text);
		decorate_score_alerts(
			&event,
			&mut narration,
			&mut body,
			&observation.alerts,
			Some("42"),
		);
		assert!(
			narration
				.text
				.starts_with("Body A 5 a. Alert: Biology priority.")
		);
		assert_eq!(narration.text.matches("biological signals").count(), 1);
		assert!(!narration.text.contains("mining"));
		assert!(body.unwrap().followup.starts_with("Alert:"));
	}

	#[test]
	fn body_followups_preserve_observations_and_alerts() {
		let mut event = serde_json::json!({"event":"Scan", "StarSystem":"Example", "BodyName":"Example A 5 a", "PlanetClass":"Rocky body", "Landable":true});
		let text = edda_event_narration::narrate(&event).unwrap().text;
		let scan = body_message(&event, Some("42"), &text).unwrap();
		assert_eq!(scan.followup, "Rocky. Landable.");
		assert!(body_message(&event, None, &text).is_none());
		event["event"] = serde_json::json!("FSSBodySignals");
		event["Signals"] = serde_json::json!([{"Type":"$SAA_SignalType_Biological;", "Count":6}]);
		let text = edda_event_narration::narrate(&event).unwrap().text;
		let signal = body_message(&event, Some("42"), &text).unwrap();
		assert_eq!(signal.followup, "Biological signals: 6.");
		let mut opportunity = opportunity();
		opportunity.body_name = "Example A 5 a".into();
		let alert = derived(&opportunity, 10, 100, 101, 30, Some(("42", "Example"))).unwrap();
		let at = std::time::Instant::now();
		let mut context = Continuation::default();
		context.record(Some(&scan), at);
		assert_eq!(
			context.text(&text, Some(&signal), at),
			"Biological signals: 6."
		);
		assert!(
			context
				.text(&alert.text, alert.body.as_ref(), at)
				.starts_with("Alert: Exploration opportunity.")
		);
		event["event"] = serde_json::json!("SAAScanComplete");
		let text = edda_event_narration::narrate(&event).unwrap().text;
		let complete = body_message(&event, Some("42"), &text).unwrap();
		assert_eq!(
			context.text(&text, Some(&complete), at),
			"Detailed surface scan complete."
		);
	}

	#[test]
	fn signal_labels_follow_live_system_context_and_clear_on_departure() {
		let mut session = Session::new();
		let mut event = edda_events::JournalEvent {
			id: "test".into(),
			sequence: 1,
			kind: "FSDJump".into(),
			observed_at: None,
			received_at_unix: 0,
			system_address: Some("42".into()),
			replay: false,
			payload: serde_json::json!({"event":"FSDJump", "StarSystem":"Antliae Sector RD-T b3-3"}),
		};
		session.contextual_payload(&event);
		event.kind = "FSSBodySignals".into();
		event.payload = serde_json::json!({"event":"FSSBodySignals", "BodyName":"Antliae Sector RD-T b3-3 A 5 a", "Signals":[{"Type":"$SAA_SignalType_Biological;", "Count":6}]});
		let payload = session.contextual_payload(&event);
		assert_eq!(
			edda_event_narration::narrate(&payload).unwrap().text,
			"Body A 5 a. Biological signals: 6."
		);
		assert!(session.new_scan("Scanned Star A. Type M."));
		assert!(!session.new_scan("Scanned Star A. Type M."));
		assert!(session.new_scan("Scanned Body A 1. Rocky. Landable."));
		assert!(session.new_scan("Scanned Body A 1. Rocky. Not landable."));
		event.system_address = Some("43".into());
		let payload = session.contextual_payload(&event);
		assert!(payload.get("StarSystem").is_none());
		assert!(session.new_scan("Scanned Star A. Type M."));
	}

	#[test]
	fn exploration_alert_leads_with_shorthand_and_action_without_payout_claims() {
		let mut opportunity = opportunity();
		opportunity.body_name = "Antliae Sector RD-T b3-3 A 5 a".into();
		opportunity.biological_signals = 6;
		let item = derived(
			&opportunity,
			10,
			100,
			101,
			30,
			Some(("42", "Antliae Sector RD-T b3-3")),
		)
		.unwrap();
		assert!(item.text.starts_with(
			"Body \"A\" five \"a\". Alert: Exploration opportunity. 6 biological signals. Suggest DSS scan."
		));
		assert!(!item.text.contains("payout"));
		assert!(!item.text.contains("Antliae"));
		let item = derived(
			&opportunity,
			10,
			100,
			101,
			30,
			Some(("43", "Antliae Sector RD-T b3-3")),
		)
		.unwrap();
		assert!(item.text.contains("Antliae"));
	}

	#[test]
	fn live_loadout_updates_context_without_an_announcement_subscription() {
		let args = Args::try_parse_from([
			"edda-events-client",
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
				StreamMessage::Ready {
					schema_version: STREAM_SCHEMA_VERSION,
					live_only: true,
					latest_sequence: 10,
				},
				&args,
				None,
			)
			.unwrap();
		let mut loadout = edda_events::JournalEvent {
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
				StreamMessage::Event {
					event: loadout.clone(),
				},
				&args,
				None,
			)
			.unwrap();
		assert_eq!(session.cargo_capacity, None);
		loadout.replay = false;
		session
			.message(
				StreamMessage::Event {
					event: loadout.clone(),
				},
				&args,
				None,
			)
			.unwrap();
		assert_eq!(session.cargo_capacity, Some(784));
		loadout.payload["CargoCapacity"] = serde_json::json!(64);
		session
			.message(StreamMessage::Event { event: loadout }, &args, None)
			.unwrap();
		assert_eq!(session.cargo_capacity, Some(784)); // duplicate IDs cannot replace capacity
	}

	#[test]
	fn cargo_capacity_follows_loadout_and_invalidates_after_ship_or_module_changes() {
		let mut session = Session::new();
		assert_eq!(session.cargo_capacity, None);
		session.observe_cargo("Loadout", &serde_json::json!({"CargoCapacity":1265}));
		assert_eq!(session.cargo_capacity, Some(1265));
		session.observe_cargo("Docked", &serde_json::json!({}));
		assert_eq!(session.cargo_capacity, Some(1265));
		for kind in CARGO_CONTEXT_EVENTS
			.iter()
			.filter(|kind| **kind != "Loadout")
		{
			session.observe_cargo(kind, &serde_json::json!({}));
			assert_eq!(session.cargo_capacity, None);
			session.observe_cargo("Loadout", &serde_json::json!({"CargoCapacity":64}));
			assert_eq!(session.cargo_capacity, Some(64));
		}
		session.observe_cargo("Loadout", &serde_json::json!({"CargoCapacity":0}));
		assert_eq!(session.cargo_capacity, Some(0));
		session.observe_cargo("Loadout", &serde_json::json!({"CargoCapacity":-1}));
		assert_eq!(session.cargo_capacity, None);
	}

	#[test]
	fn derived_requires_live_meaningful_change_and_independent_fresh_components() {
		let mut opportunity = opportunity();
		assert!(derived(&opportunity, 10, 100, 101, 30, None).is_some());
		assert!(derived(&opportunity, 11, 100, 101, 30, None).is_none());
		opportunity.biology_observed_at = Some("1970-01-01T00:00:01Z".into());
		assert!(derived(&opportunity, 10, 100, 101, 30, None).is_none());
		opportunity.biology_observed_at = None;
		assert!(derived(&opportunity, 10, 100, 101, 30, None).is_none());
	}
	#[test]
	fn stale_footfall_phrase_is_omitted_without_losing_fresh_biology_suggestion() {
		let mut opportunity = opportunity();
		opportunity.footfall_observed_at = Some("1970-01-01T00:00:01Z".into());
		let speech = derived(&opportunity, 10, 100, 101, 30, None).unwrap();
		assert!(!speech.text.contains("footfall"));
	}

	#[test]
	fn connection_confirmation_is_once_per_client_process_not_per_reconnect() {
		let mut session = Session::new();
		let greeting = session.greeting().unwrap();
		assert_eq!(
			greeting.text,
			"Edda event client connected. Speech enabled."
		);
		assert!(greeting.eligibility_key.is_none());
		assert!(session.greeting().is_none());
		assert_ne!(Session::new().greeting().unwrap().id, greeting.id);
	}
}
#[test]
fn default_subscriptions_include_hotspots_but_omit_embark_and_disembark() {
	let args = Args::try_parse_from([
		"edda-events-client",
		"--server",
		"http://127.0.0.1:8733",
		"--token-file",
		"synthetic.token",
	])
	.unwrap();
	for kind in [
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
		"edda-events-client",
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
			root.join("edda.toml"),
			include_str!("../../edda.example.toml"),
		)
		.unwrap();
		let parse = |args: &[&str], env: Option<&str>| {
			edda_config::try_parse_profile_from::<Args>(
				"edda-events-client",
				root,
				std::iter::once("edda-events-client")
					.chain(args.iter().copied())
					.map(Into::into),
				CONNECTION,
				|key| {
					(key == "EDDA_READER_TOKEN_FILE")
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
