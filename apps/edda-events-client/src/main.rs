mod audio;
mod sse;

use anyhow::{Context, Result, bail, ensure};
use audio::{Audio, Utterance};
use clap::Parser;
use edda_events::{STREAM_SCHEMA_VERSION, StreamMessage};
use edda_exploration::Opportunity;
use std::{
    collections::{BTreeSet, VecDeque},
    fs::OpenOptions,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const FOOTFALL_PHRASE: &str = " A prior scan reported no footfall.";
const MAX_SEEN: usize = 4096;

#[derive(Parser)]
#[command(about = "Private live Edda journal confirmations and exploration suggestions")]
struct Args {
    #[arg(long)]
    server: String,
    #[arg(long)]
    token_file: PathBuf,
    #[arg(
        long,
        default_value = "Bounty,CommitCrime,Touchdown,Docked,FSDJump,LaunchSRV,DockSRV,Scan,FSSDiscoveryScan,FSSBodySignals,FSSAllBodiesFound,SAAScanComplete,SAASignalsFound,ScanOrganic",
        value_delimiter = ','
    )]
    events: Vec<String>,
    /// Opt in to macOS speech. Without this flag, only terminal summaries are printed.
    #[arg(long)]
    speak: bool,
    #[arg(long)]
    no_exploration: bool,
    #[arg(long, default_value = ".edda/events-client")]
    state_dir: PathBuf,
    #[arg(long)]
    allow_insecure_http: bool,
    #[arg(long, default_value_t = 120)]
    max_age_seconds: u64,
    #[arg(long, default_value_t = 2)]
    min_speech_seconds: u64,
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

fn derived(
    opportunity: &Opportunity,
    cutoff: u64,
    activation: u64,
    time: u64,
    max_age: u64,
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
        )
    {
        return None;
    }
    let mut text = opportunity.speech_text.replace(FOOTFALL_PHRASE, "");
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
        id,
        text: safe_text(&text.replace(
            &opportunity.body_name,
            &edda_event_narration::spoken_label(&opportunity.body_name),
        )),
        observed_at_unix: observed,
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
            observed_at_unix: now(),
            eligibility_key: None,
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
                self.cutoff = Some(self.cutoff.unwrap_or(0).max(latest_sequence));
                if let Some(audio) = audio {
                    audio.update_eligibility(BTreeSet::new());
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
                    || !args.events.contains(&event.kind)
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
                let Some(narration) = edda_event_narration::narrate(&event.payload) else {
                    return Ok(());
                };
                if !self.remember(&event.id) {
                    return Ok(());
                }
                let text = safe_text(&narration.text);
                println!("{}: {}", narration.kind, text);
                if let Some(audio) = audio {
                    match timestamp(event.observed_at.as_deref()) {
                        Some(observed)
                            if observed >= self.activation.saturating_sub(5)
                                && component_fresh(observed, now(), args.max_age_seconds) =>
                        {
                            audio.offer(Utterance {
                                id: event.id,
                                text: safe_text(&edda_event_narration::speech_text(
                                    &event.payload,
                                    &narration,
                                )),
                                observed_at_unix: observed,
                                eligibility_key: None,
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
                    if let Some(item) = derived(
                        &opportunity,
                        cutoff,
                        self.activation,
                        now(),
                        args.max_age_seconds,
                    ) && self.remember(&item.id)
                    {
                        println!("Exploration: {}", item.text);
                        if let Some(audio) = audio {
                            audio.offer(item);
                        }
                    }
                }
            }
            StreamMessage::Lagged { dropped } => {
                if let Some(audio) = audio {
                    audio.update_eligibility(BTreeSet::new());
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
    loop {
        let chunk = tokio::select! {
            chunk = response.chunk() => chunk?,
            _ = status.tick() => {
                session.status();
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
    let args: Args = edda_config::parse("edda-events-client")?;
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
    let server = reqwest::Url::parse(&args.server)?;
    ensure!(
        server.username().is_empty()
            && server.password().is_none()
            && server.query().is_none()
            && server.fragment().is_none(),
        "server URL must not contain credentials, query or fragment"
    );
    ensure!(
        server.scheme() == "https" || (server.scheme() == "http" && args.allow_insecure_http),
        "HTTPS required; HTTP needs explicit --allow-insecure-http for development LAN"
    );
    let mut endpoint = server.join("/v1/commander/events")?;
    endpoint
        .query_pairs_mut()
        .append_pair("types", &args.events.join(","));
    let token = std::fs::read_to_string(&args.token_file).context("read token file")?;
    let token = token.trim();
    ensure!(!token.is_empty(), "token file is empty");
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
        )?)
    } else {
        None
    };
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut session = Session::new();
    let work = async {
        let mut delay = 1;
        loop {
            if let Err(error) = connection(
                &client,
                &endpoint,
                token,
                &mut session,
                &args,
                audio.as_ref(),
            )
            .await
            {
                if let Some(audio) = &audio {
                    audio.update_eligibility(BTreeSet::new());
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
    fn derived_requires_live_meaningful_change_and_independent_fresh_components() {
        let mut opportunity = opportunity();
        assert!(derived(&opportunity, 10, 100, 101, 30).is_some());
        assert!(derived(&opportunity, 11, 100, 101, 30).is_none());
        opportunity.biology_observed_at = Some("1970-01-01T00:00:01Z".into());
        assert!(derived(&opportunity, 10, 100, 101, 30).is_none());
        opportunity.biology_observed_at = None;
        assert!(derived(&opportunity, 10, 100, 101, 30).is_none());
    }
    #[test]
    fn stale_footfall_phrase_is_omitted_without_losing_fresh_biology_suggestion() {
        let mut opportunity = opportunity();
        opportunity.footfall_observed_at = Some("1970-01-01T00:00:01Z".into());
        let speech = derived(&opportunity, 10, 100, 101, 30).unwrap();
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
    for kind in ["LaunchSRV", "DockSRV", "SAASignalsFound"] {
        assert!(args.events.iter().any(|subscribed| subscribed == kind));
    }
    for kind in ["Disembark", "Embark"] {
        assert!(!args.events.iter().any(|subscribed| subscribed == kind));
    }
    assert!(!args.speak);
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
