//! Turns a commander's live events into short English announcements, for a screen or a
//! voice.
//!
//! While somebody plays, the server sends what the game reports as a stream of
//! [`StreamMessage`]s. This crate decides which of them are worth a sentence, words it,
//! and says until when it may be spoken. It also notices when an earlier announcement no
//! longer holds, for example because the commander has left the system.
//!
//! It only computes. It reads no stream, plays no sound and has no clock: the caller
//! passes the messages and the current time. The sentences for single journal events come
//! from [`edd_event_narration`], the scores of bodies from [`edd_exploration_scoring`].
//!
//! # Terms
//!
//! - The **display** text is for a screen, the **spoken** text for a voice. They say the
//!   same, but a voice needs `Body "A" five "a"` where a screen shows `Body A 5 a`.
//! - An **alert** suggests something to do, for example to scan a body with many
//!   biological signals. An ordinary announcement only confirms what happened.
//! - A **follow-up** is the shorter text for a second announcement in a row about the
//!   same body. It leaves out the body's name. See [`Continuation`].
//! - **First footfall** is what the game credits to the commander who walks on a body
//!   before anybody else.
//! - An **opportunity** is something that may be worth doing at a body, for example to map
//!   it, or to be the first to walk there. So the word covers more here than the type
//!   [`edd_exploration::Opportunity`], which is only about mapping a body for its life.
//! - A **snapshot** is a message with everything that holds at the moment, for example all
//!   opportunities. A journal event says only what has just happened.
//!
//! # Use
//!
//! 1. Make a [`Config`], and ask the server for the event types in
//!    [`Config::subscriptions`].
//! 2. Make one [`Policy`] for the commander with [`Policy::with_seen`].
//! 3. Pass every message of the stream to the policy, in order, beginning with
//!    [`StreamMessage::Ready`]. Use one of the two functions below for all of them.
//! 4. After [`StreamMessage::Lagged`] messages are missing. The old connection would go on,
//!    but only a new one begins with the current snapshot. So connect again and go on with
//!    the same policy. It takes the new `Ready` message and does not repeat events it has
//!    already seen. Events from between the two connections are never announced.
//!
//! The two functions suit different voices:
//!
//! - [`Policy::commands`] returns [`Command`]s that can be carried out as they are. Use
//!   it when the voice is somewhere else, such as in a browser.
//! - [`Policy::update`] returns an [`Update`] with display and spoken text, and with the
//!   reasons for silence. The caller then keeps the queue, applies [`Continuation`] when
//!   it speaks, and drops what no longer holds.
//!
//! ```
//! use edd_announcements::{Command, Config, Policy, RecentIds};
//! use edd_events::{STREAM_SCHEMA_VERSION, StreamMessage};
//! use serde_json::json;
//!
//! let started = 1_800_000_000; // Unix seconds: 2027-01-15T08:00:00Z
//! let mut policy = Policy::with_seen(Config::default(), started, RecentIds::default());
//!
//! let ready = StreamMessage::Ready {
//!     schema_version: STREAM_SCHEMA_VERSION,
//!     live_only: true,
//!     latest_sequence: 10,
//! };
//! assert!(policy.commands(&ready, started)?.is_empty());
//!
//! let docked: StreamMessage = serde_json::from_value(json!({
//!     "type": "event",
//!     "event": {
//!         "id": "example-11",
//!         "sequence": 11,
//!         "kind": "Docked",
//!         "observed_at": "2027-01-15T08:00:05Z",
//!         "received_at_unix": started + 6,
//!         "system_address": "42",
//!         "payload": { "event": "Docked", "StationName": "Synthetic Port" },
//!         "replay": false,
//!     },
//! }))?;
//! assert_eq!(
//!     policy.commands(&docked, started + 6)?,
//!     [Command::Speak {
//!         id: "example-11".into(),
//!         text: "Docking confirmed at Synthetic Port.".into(),
//!         priority: 0,
//!         expires_at: started + 125,
//!     }],
//! );
//! # Ok::<(), anyhow::Error>(())
//! ```
mod continuation;
mod footfall;
pub use continuation::{BodyMessage, Continuation, Moment};

use anyhow::{Context, Result, ensure};
use edd_event_narration::{Narration, NarrationOptions};
use edd_events::{JournalEvent, STREAM_SCHEMA_VERSION, StreamMessage};
use edd_exploration::Opportunity;
use edd_exploration_scoring::{Alert, Category, Observation as Scored, ScoringState};
use serde::{Deserialize, Serialize};
use std::{
	collections::{BTreeMap, BTreeSet, VecDeque},
	num::NonZeroU64,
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
const FOOTFALL_EVENTS: &[&str] = &["Disembark", "FSSAllBodiesFound", "Touchdown"];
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

/// The default of [`Config::construction_load_tonnes`].
pub const DEFAULT_CONSTRUCTION_LOAD_TONNES: u64 = 1265;
/// The default of [`Config::max_age_seconds`]: two minutes.
pub const DEFAULT_MAX_AGE_SECONDS: u64 = 120;
/// The default of [`Config::events`], as one text with commas between the names.
pub const DEFAULT_EVENTS: &str = "Bounty,CommitCrime,CrimeBountyPayoff,Touchdown,Docked,FSDJump,LaunchSRV,DockSRV,Scan,FSSDiscoveryScan,FSSBodySignals,FSSAllBodiesFound,SAAScanComplete,SAASignalsFound,ScanOrganic,ColonisationConstructionDepot,ColonisationContribution";

/// What a [`Policy`] announces.
///
/// The default announces the events in [`DEFAULT_EVENTS`] and all alerts except those for
/// a material.
#[derive(Debug)]
pub struct Config {
	/// The types of journal events to announce, by the names that the game uses, such as
	/// `Docked`.
	///
	/// A type for which there is no sentence of its own is announced as "Journal event X
	/// received."
	///
	/// Some alerts come with the announcement of an event, so they need its type here too.
	/// For alerts about scores these are `Scan`, `FSSBodySignals`, `SAASignalsFound`,
	/// `SAAScanComplete` and `ScanOrganic`. For reminders of a first footfall they are
	/// `Touchdown` and `SAAScanComplete`. Alerts from a snapshot need no type.
	pub events: Vec<String>,
	/// How much the ship is assumed to carry, in tonnes, as long as its capacity is not
	/// known.
	///
	/// It is used to say how many loads a construction site still needs. A live `Loadout`
	/// event gives the real capacity. After a change of ship or modules, or a new
	/// connection, the assumption counts again until the next `Loadout`. With 0, the
	/// number of loads is said to be unavailable.
	pub construction_load_tonnes: u64,
	/// For how many seconds after something happened it may still be announced.
	///
	/// See [`Freshness`] for how the time is compared.
	pub max_age_seconds: u64,
	/// Leaves out every alert: about scores, exploration opportunities and first
	/// footfalls.
	///
	/// Ordinary announcements stay, also those of scans.
	pub no_exploration: bool,
	/// Leaves out what concerns first footfalls. The other alerts stay.
	pub no_footfall: bool,
	/// Whether [`Update::assessment`] is filled.
	///
	/// It makes no difference for [`Policy::commands`], which does not return it.
	pub score_details: bool,
	/// A material that the commander is looking for, to be told about bodies that have
	/// it.
	///
	/// It is the name in the game's code, as for
	/// [`assess_with_target`](edd_exploration_scoring::assess_with_target). With a
	/// material, planetary mining locations are announced too, which are otherwise left
	/// out.
	pub material: Option<String>,
}

impl Default for Config {
	fn default() -> Self {
		Self {
			events: DEFAULT_EVENTS.split(',').map(str::to_owned).collect(),
			construction_load_tonnes: DEFAULT_CONSTRUCTION_LOAD_TONNES,
			max_age_seconds: DEFAULT_MAX_AGE_SECONDS,
			no_exploration: false,
			no_footfall: false,
			score_details: false,
			material: None,
		}
	}
}

impl Config {
	/// The event types to ask the server for.
	///
	/// These are the [`events`](Self::events), and others that the policy needs to follow
	/// the commander, for example to know the system and the ship's capacity. The others
	/// are not announced. Unless alerts about first footfalls are turned off, the list
	/// has `FootfallContext`. That is not an event type of the game: it asks the server
	/// to add snapshots about first footfalls to the stream.
	#[must_use]
	pub fn subscriptions(&self) -> BTreeSet<&str> {
		let mut types: BTreeSet<_> = self.events.iter().map(String::as_str).collect();
		types.extend(CARGO_CONTEXT_EVENTS.iter().copied());
		types.extend(SYSTEM_CONTEXT_EVENTS.iter().copied());
		types.extend(SCORING_CONTEXT_EVENTS.iter().copied());
		if !self.no_exploration && !self.no_footfall {
			types.extend(FOOTFALL_EVENTS.iter().copied());
			types.insert("FootfallContext");
		}
		types
	}
}

/// Remembers which announcements were already considered, so that none is made twice.
///
/// [`RecentIds`] does it in memory. Write your own to remember them for longer than the
/// program runs.
pub trait Seen: Send {
	/// Stores an ID, and returns whether it was new.
	///
	/// The policy asks once for each live event, even if it then stays silent, and once
	/// for each exploration opportunity that it is about to announce. If the answer is
	/// `false`, it skips the event or the opportunity.
	fn remember(&mut self, id: &str) -> bool;
}

/// Keeps the last 4096 IDs in memory.
#[derive(Debug, Default)]
pub struct RecentIds(VecDeque<String>);

impl Seen for RecentIds {
	fn remember(&mut self, id: &str) -> bool {
		if self.0.iter().any(|seen| seen == id) {
			return false;
		}
		self.0.push_back(id.into());
		while self.0.len() > MAX_SEEN {
			self.0.pop_front();
		}
		true
	}
}

/// What a voice has to do, from [`Policy::commands`].
///
/// In JSON the field `type` names the variant: `speak` or `retract`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
	/// Say something.
	Speak {
		/// Identifies the announcement, for a later [`Retract`](Self::Retract).
		id: String,
		/// The words to speak.
		text: String,
		/// 1 for an alert and 0 for an ordinary announcement.
		///
		/// If the queue is full, give up an ordinary announcement first.
		priority: u8,
		/// When it is too late to begin speaking, in Unix seconds.
		expires_at: u64,
	},
	/// Do not say it any more, because its reason no longer holds.
	///
	/// It may have been spoken already, or be playing now.
	Retract {
		/// The ID of the earlier [`Speak`](Self::Speak).
		id: String,
	},
}

/// One announcement for a voice, with what a caller needs to queue it.
///
/// Before you speak it, check three things: that `expires_at` has not passed, that the
/// [`eligibility_key`](Self::eligibility_key) still holds, and with [`Continuation`]
/// whether the follow-up is enough.
#[derive(Debug)]
pub struct Utterance {
	/// Identifies the announcement.
	///
	/// It is the ID of the event, or an ID made from the opportunity that it is about.
	pub id: String,
	/// The spoken text in full, with the name of the body.
	pub text: String,
	/// When the reason for it happened, in Unix seconds.
	///
	/// This is the game's time. The summary of first-footfall opportunities from the
	/// commander's own scans has the time at which it was made instead, by the caller's
	/// clock.
	pub observed_at_unix: u64,
	/// When it is too late to begin speaking, in Unix seconds.
	pub expires_at: u64,
	/// What must still hold when it is spoken.
	///
	/// The announcement holds as long as this key is in the newest
	/// [`Update::snapshot_keys`] or the newest [`Update::scoring_keys`]. `None` means
	/// that nothing but the time limits it.
	pub eligibility_key: Option<String>,
	/// Whether it is an alert. Speak alerts first, and drop them last.
	pub priority: bool,
	/// The body that it is about, with the spoken follow-up, for [`Continuation`].
	pub body: Option<BodyMessage>,
}

/// What one message of the stream changes, from [`Policy::update`].
///
/// Apply the fields in their order: first forget and replace, then announce.
#[derive(Debug, Default)]
pub struct Update {
	/// Whether to begin with a new [`Continuation`].
	///
	/// It is `true` after a new connection, after missing messages, and when an event
	/// reports the commander's location or names another system.
	pub reset_continuation: bool,
	/// The exploration opportunities that hold now, as keys for
	/// [`Utterance::eligibility_key`].
	///
	/// `Some` replaces the set from before, also if it is empty. `None` leaves it as it
	/// was.
	pub snapshot_keys: Option<BTreeSet<String>>,
	/// The scores and first-footfall opportunities that hold now.
	///
	/// The set works like [`snapshot_keys`](Self::snapshot_keys), but is separate from
	/// it.
	pub scoring_keys: Option<BTreeSet<String>>,
	/// The number of the scanned body in its system, and its scores as JSON.
	///
	/// The JSON is an [`Assessment`](edd_exploration_scoring::Assessment). It is only
	/// here with [`Config::score_details`], and if the event says something about a body
	/// and its type is in [`Config::events`]. The event may be too old to speak.
	pub assessment: Option<(u64, String)>,
	/// What there is to show and to say, in order.
	pub observations: Vec<Observation>,
}

/// Something worth showing, and its announcement for a voice if that is still in time.
#[derive(Debug)]
pub struct Observation {
	/// The type of the journal event, or `Exploration` or `FirstFootfall` for an alert
	/// that comes from a snapshot.
	pub kind: String,
	/// The text for a screen in full, with the name of the body.
	pub display: String,
	/// The body that it is about, with the follow-up for a screen.
	///
	/// [`Utterance::body`] has the follow-up for a voice.
	pub body: Option<BodyMessage>,
	/// The announcement for a voice. `None` if there is a reason to stay silent.
	pub speech: Option<Utterance>,
	/// If there is no [`speech`](Self::speech), a code that says why.
	///
	/// `historical_stale_or_future_timestamp` means that the event is too old, happened
	/// before the announcements started, or lies in the future.
	/// `missing_or_invalid_timestamp` means that its time is not known.
	pub suppression: Option<&'static str>,
}

fn timestamp(value: Option<&str>) -> Option<u64> {
	let date = chrono::DateTime::parse_from_rfc3339(value?).ok()?;
	u64::try_from(date.timestamp()).ok()
}

/// Decides whether something is recent enough to announce.
///
/// It compares the time of an event, which comes from the game, with the caller's clock.
/// The two may differ by five seconds. All times are in Unix seconds.
#[derive(Clone, Copy, Debug)]
pub struct Freshness {
	/// The time now, by the caller's clock.
	pub now: u64,
	/// When announcements started. What happened before stays silent.
	pub activation: u64,
	/// For how many seconds something stays recent.
	pub max_age: u64,
}
impl Freshness {
	const CLOCK_SKEW: u64 = 5;

	/// Whether something that was observed at that time is recent, and not in the future.
	#[must_use]
	pub fn is_recent(self, observed: u64) -> bool {
		observed <= self.now.saturating_add(Self::CLOCK_SKEW)
			&& self.now.saturating_sub(observed) <= self.max_age
	}

	/// Whether it is recent, and happened since the [`activation`](Self::activation).
	#[must_use]
	pub fn is_news(self, observed: u64) -> bool {
		observed >= self.activation.saturating_sub(Self::CLOCK_SKEW) && self.is_recent(observed)
	}

	/// When it is too late to announce something that was observed at that time.
	#[must_use]
	pub fn expiry(self, observed: u64) -> u64 {
		observed.saturating_add(self.max_age)
	}
}

/// Shortens a text to 400 characters, without control characters and invisible ones.
///
/// Among the invisible ones are those that change the direction of writing. Use it for
/// text that contains names from the game.
#[must_use]
pub fn safe_text(text: &str) -> String {
	let is_invisible = |c: char| {
		matches!(
			c,
			'\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
		)
	};
	text.chars()
		.filter(|&c| !c.is_control() && !is_invisible(c))
		.take(400)
		.collect()
}

fn body_message(
	event: &serde_json::Value,
	system: Option<&str>,
	text: &str,
) -> Option<BodyMessage> {
	let label = edd_event_narration::scan_body_label(event)?;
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
	narration: &mut Narration,
	body: &mut Option<BodyMessage>,
	alerts: &[Alert],
	system: Option<&str>,
) {
	let label = edd_event_narration::scan_body_label(event).unwrap_or_else(|| "Body".into());
	let mut details = body
		.as_ref()
		.map_or_else(|| narration.text.clone(), |body| body.followup.clone());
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
	freshness: Freshness,
	system: Option<(&str, &str)>,
) -> Option<Utterance> {
	let observed = timestamp(opportunity.evidence_change_observed_at.as_deref())?;
	let landable = timestamp(opportunity.landable_observed_at.as_deref())?;
	let biology = timestamp(opportunity.biology_observed_at.as_deref())?;
	if opportunity.evidence_change_sequence <= cutoff
		|| !freshness.is_news(observed)
		|| !freshness.is_recent(landable)
		|| !freshness.is_recent(biology)
	{
		return None;
	}
	let system_name = system
		.filter(|(address, _)| *address == opportunity.system_address)
		.map(|(_, name)| name);
	let label_event =
		serde_json::json!({"BodyName":opportunity.body_name,"StarSystem":system_name});
	let label = edd_event_narration::scan_body_label(&label_event).unwrap_or_else(|| "Body".into());
	let mut text = format!(
		"{label}. Alert: Exploration opportunity. {} biological signals. Suggest DSS scan. Landable.",
		opportunity.biological_signals
	);
	if opportunity
		.reason_codes
		.iter()
		.any(|code| code == "FOOTFALL_REPORTED_ABSENT")
		&& timestamp(opportunity.footfall_observed_at.as_deref())
			.is_some_and(|at| freshness.is_recent(at))
	{
		text.push_str(FOOTFALL_PHRASE);
	}
	let id = format!("{}:{}", opportunity.id, opportunity.evidence_key);
	Some(Utterance {
		eligibility_key: Some(id.clone()),
		priority: true,
		id,
		text: safe_text(&text.replace(&label, &edd_event_narration::spoken_label(&label))),
		observed_at_unix: observed,
		expires_at: freshness.expiry(observed.min(landable).min(biology)),
		body: Some(BodyMessage {
			system: opportunity.system_address.clone(),
			name: opportunity.body_name.clone(),
			followup: safe_text(text.strip_prefix(&format!("{label}. ")).unwrap_or(&text)),
		}),
	})
}

/// An alert about a scored body that an announcement tells.
struct RaisedAlert {
	/// For [`Utterance::eligibility_key`].
	key: String,
	/// When the oldest fact behind it is too old.
	expires_at: u64,
}

/// Whether there is an alert, and all facts behind it are recent enough to announce it.
fn is_fresh(scored: &Scored, freshness: Freshness) -> bool {
	!scored.alerts.is_empty()
		&& scored
			.required_times
			.iter()
			.all(|time| timestamp(time.as_deref()).is_some_and(|at| freshness.is_news(at)))
}

/// Whether the event is no replay, and its parts agree with each other.
fn is_live_and_complete(event: &JournalEvent) -> bool {
	let kind = event.payload.get("event").and_then(|kind| kind.as_str());
	!event.replay && kind == Some(event.kind.as_str()) && (1..=256).contains(&event.id.len())
}

fn spoken(payload: &serde_json::Value, narration: &Narration) -> String {
	safe_text(&edd_event_narration::speech_text(payload, narration))
}

/// The same body, with its follow-up as a voice says it.
fn spoken_body(
	payload: &serde_json::Value,
	narration: &Narration,
	body: &BodyMessage,
) -> BodyMessage {
	let followup = Narration {
		kind: narration.kind.clone(),
		text: body.followup.clone(),
	};
	BodyMessage {
		followup: spoken(payload, &followup),
		..body.clone()
	}
}

/// Decides what to announce to one commander.
///
/// It follows the stream: where the commander is, what the ship can carry, which bodies
/// were scanned and what was already said. Keep one for each voice, also across
/// connections. The [crate page](crate) shows the use.
pub struct Policy {
	args: Config,
	cutoff: Option<u64>,
	activation: u64,
	seen: Box<dyn Seen>,
	cargo_capacity: Option<u64>,
	system_address: Option<String>,
	system_name: Option<String>,
	scans: VecDeque<String>,
	scoring: ScoringState,
	footfalls: footfall::Footfalls,
	continuation: Continuation<u64>,
	snapshot_keys: BTreeSet<String>,
	scoring_keys: BTreeSet<String>,
	retractable: BTreeMap<String, (String, u64)>,
}

impl std::fmt::Debug for Policy {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Policy")
			.field("args", &self.args)
			.field("cutoff", &self.cutoff)
			.field("activation", &self.activation)
			.finish_non_exhaustive()
	}
}

impl Policy {
	/// Makes a policy that has not seen a message yet.
	///
	/// `activation` is the time from which on events count, in Unix seconds. Usually it
	/// is the time now. `seen` remembers what was considered, for example a
	/// [`RecentIds`].
	#[must_use]
	pub fn with_seen(args: Config, activation: u64, seen: impl Seen + 'static) -> Self {
		Self {
			args,
			cutoff: None,
			activation,
			seen: Box::new(seen),
			cargo_capacity: None,
			system_address: None,
			system_name: None,
			scans: VecDeque::new(),
			scoring: ScoringState::default(),
			footfalls: footfall::Footfalls::default(),
			continuation: Continuation::default(),
			snapshot_keys: BTreeSet::new(),
			scoring_keys: BTreeSet::new(),
			retractable: BTreeMap::new(),
		}
	}

	/// Applies a message of the stream, and returns what a voice has to do now.
	///
	/// `now` is the time in Unix seconds. Carry out the commands in order. The follow-ups
	/// are already chosen, as if each announcement were spoken at once. A caller that
	/// knows when it really speaks can use [`update`](Self::update) instead. Use only one
	/// of the two with a policy.
	///
	/// An alert is retracted when it no longer holds. The policy forgets about an alert
	/// some time after it expired, so a caller also has to check `expires_at`.
	///
	/// # Errors
	/// The same as for [`update`](Self::update).
	pub fn commands(&mut self, message: &StreamMessage, now: u64) -> Result<Vec<Command>> {
		let update = self.update(message, now)?;
		if update.reset_continuation {
			self.continuation = Continuation::default();
		}
		if let Some(keys) = update.snapshot_keys {
			self.snapshot_keys = keys;
		}
		if let Some(keys) = update.scoring_keys {
			self.scoring_keys = keys;
		}
		let mut commands = Vec::new();
		self.retractable.retain(|id, (key, expiry)| {
			if !self.snapshot_keys.contains(key) && !self.scoring_keys.contains(key) {
				commands.push(Command::Retract { id: id.clone() });
				false
			} else {
				// An item may have started just before expiry. Retain its
				// cancellation address for the bounded playback window.
				now <= expiry.saturating_add(30)
			}
		});
		for item in update
			.observations
			.into_iter()
			.filter_map(|observation| observation.speech)
		{
			let text = self.continuation.text(&item.text, item.body.as_ref(), now);
			if text.is_empty() {
				continue;
			}
			commands.push(Command::Speak {
				id: item.id.clone(),
				text: text.into(),
				priority: u8::from(item.priority),
				expires_at: item.expires_at,
			});
			self.continuation.record(item.body.as_ref(), now);
			if let Some(key) = item.eligibility_key {
				self.retractable.insert(item.id, (key, item.expires_at));
			}
		}
		Ok(commands)
	}

	fn contextual_payload(&mut self, event: &JournalEvent) -> serde_json::Value {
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
	/// Applies a message of the stream, and returns what there is to announce.
	///
	/// `now` is the time in Unix seconds. An event is skipped if it is a replay, if it is
	/// not newer than the `latest_sequence` of the `Ready` message, if [`Seen`] already
	/// knows it, or if it is malformed, for example without an ID. An event that is not in
	/// [`Config::events`] can still change which alerts hold.
	///
	/// # Errors
	/// Returns an error if a `Ready` message has another version than
	/// [`STREAM_SCHEMA_VERSION`] or is not `live_only`, if an event or a snapshot comes
	/// before the first `Ready` message, or if the list of opportunities in an
	/// exploration snapshot is missing, too long or not readable. End the connection
	/// then.
	pub fn update(&mut self, message: &StreamMessage, now: u64) -> Result<Update> {
		let mut update = self.base_update(message, now)?;
		if self.args.no_exploration || self.args.no_footfall {
			return Ok(update);
		}
		let freshness = self.freshness(now);
		match message {
			StreamMessage::Ready { .. } | StreamMessage::Lagged { .. } => {
				self.footfalls = footfall::Footfalls::default();
			}
			StreamMessage::Snapshot { snapshot } => {
				if let Some(item) =
					self.footfalls
						.snapshot(snapshot, self.cutoff.unwrap_or_default(), freshness)
				{
					update.observations.push(item);
				}
			}
			StreamMessage::Event { event } if update.scoring_keys.is_some() => {
				let fresh =
					timestamp(event.observed_at.as_deref()).filter(|at| freshness.is_news(*at));
				self.footfalls.event(event, &mut update, fresh);
			}
			StreamMessage::Event { .. } => return Ok(update),
		}
		let keys = update
			.scoring_keys
			.get_or_insert_with(|| self.scoring.eligible_keys().into_iter().collect());
		keys.extend(self.footfalls.keys());
		Ok(update)
	}

	fn freshness(&self, now: u64) -> Freshness {
		Freshness {
			now,
			activation: self.activation,
			max_age: self.args.max_age_seconds,
		}
	}

	fn base_update(&mut self, message: &StreamMessage, now: u64) -> Result<Update> {
		let mut update = Update::default();
		match message {
			StreamMessage::Ready {
				schema_version,
				live_only,
				latest_sequence,
			} => {
				ensure!(
					*schema_version == STREAM_SCHEMA_VERSION && *live_only,
					"server event-stream version/live-only contract mismatch"
				);
				self.cargo_capacity = None;
				self.system_name = None;
				self.system_address = None;
				self.scans.clear();
				self.scoring.clear();
				self.cutoff = Some(self.cutoff.unwrap_or(0).max(*latest_sequence));
				update.reset_continuation = true;
				update.snapshot_keys = Some(BTreeSet::new());
				update.scoring_keys = Some(BTreeSet::new());
			}
			StreamMessage::Event { event } => return self.event_update(event, now),
			StreamMessage::Snapshot { snapshot } => return self.snapshot_update(snapshot, now),
			StreamMessage::Lagged { .. } => {
				update.reset_continuation = true;
				update.snapshot_keys = Some(BTreeSet::new());
				update.scoring_keys = Some(BTreeSet::new());
			}
		}
		Ok(update)
	}

	fn event_update(&mut self, event: &JournalEvent, now: u64) -> Result<Update> {
		let mut update = Update::default();
		let cutoff = self.cutoff.context("event received before stream ready")?;
		let is_news = event.sequence > cutoff && is_live_and_complete(event);
		if !is_news || !self.seen.remember(&event.id) {
			return Ok(update);
		}
		self.observe_cargo(&event.kind, &event.payload);
		let mut payload = self.enter_system(event, &mut update);
		let scored = self.score(&mut payload, &mut update);
		if !self.args.events.contains(&event.kind) {
			return Ok(update);
		}
		let Some(mut narration) = self.narrate(&payload) else {
			return Ok(update);
		};
		let has_alerts = scored
			.as_ref()
			.is_some_and(|scored| !scored.alerts.is_empty());
		if event.kind == "Scan" && !self.new_scan(&narration.text) && !has_alerts {
			return Ok(update);
		}

		let mut body = body_message(
			&payload,
			self.system_address.as_deref(),
			&safe_text(&narration.text),
		);
		if let Some(scored) = &scored
			&& self.args.score_details
		{
			update.assessment = Some((scored.body_id, serde_json::to_string(&scored.assessment)?));
		}
		let freshness = self.freshness(now);
		let alert = scored
			.filter(|scored| !self.args.no_exploration && is_fresh(scored, freshness))
			.map(|scored| self.raise_alert(scored, freshness, &payload, &mut narration, &mut body));

		let (speech, suppression) = match timestamp(event.observed_at.as_deref()) {
			None => (None, Some("missing_or_invalid_timestamp")),
			Some(observed) if !freshness.is_news(observed) => {
				(None, Some("historical_stale_or_future_timestamp"))
			}
			Some(observed) => {
				let mut speech = Utterance {
					id: event.id.clone(),
					text: spoken(&payload, &narration),
					observed_at_unix: observed,
					expires_at: freshness.expiry(observed),
					eligibility_key: None,
					priority: false,
					body: body
						.as_ref()
						.map(|body| spoken_body(&payload, &narration, body)),
				};
				if let Some(alert) = alert {
					speech.priority = true;
					speech.expires_at = speech.expires_at.min(alert.expires_at);
					speech.eligibility_key = Some(alert.key);
				}
				(Some(speech), None)
			}
		};
		update.observations.push(Observation {
			kind: narration.kind,
			display: safe_text(&narration.text),
			body,
			speech,
			suppression,
		});
		Ok(update)
	}

	/// Notes where the event happened. Returns its payload, with the system filled in if the
	/// game left it out. In another system, the scores and alerts from before are over.
	fn enter_system(&mut self, event: &JournalEvent, update: &mut Update) -> serde_json::Value {
		let previous = self.system_address.clone();
		let payload = self.contextual_payload(event);
		if previous != self.system_address || SYSTEM_CONTEXT_EVENTS.contains(&event.kind.as_str()) {
			self.scoring.clear();
			update.reset_continuation = true;
			update.snapshot_keys = Some(BTreeSet::new());
		}
		payload
	}

	/// Scores the body that the event is about, if there is one. Gives the payload the name
	/// of the body if an earlier event told it.
	fn score(&mut self, payload: &mut serde_json::Value, update: &mut Update) -> Option<Scored> {
		self.scoring
			.set_material_target(self.args.material.as_deref());
		let scored = self.scoring.observe(payload);
		update.scoring_keys = Some(if self.args.no_exploration {
			BTreeSet::new()
		} else {
			self.scoring.eligible_keys().into_iter().collect()
		});
		if let Some(scored) = &scored
			&& payload.get("BodyName").is_none()
			&& let Some(evidence) = self.scoring.evidence(scored.body_id)
			&& let Some(name) = &evidence.name
		{
			payload["BodyName"] = serde_json::json!(name);
		}
		scored
	}

	fn narrate(&self, payload: &serde_json::Value) -> Option<Narration> {
		let load = self
			.cargo_capacity
			.unwrap_or(self.args.construction_load_tonnes);
		let options = NarrationOptions {
			load_tonnes: NonZeroU64::new(load),
			mining_locations: self.args.material.is_some(),
		};
		edd_event_narration::narrate_with(payload, &options)
	}

	/// Puts the alerts of a body into the texts, and marks them as told.
	fn raise_alert(
		&mut self,
		scored: Scored,
		freshness: Freshness,
		payload: &serde_json::Value,
		narration: &mut Narration,
		body: &mut Option<BodyMessage>,
	) -> RaisedAlert {
		decorate_score_alerts(
			payload,
			narration,
			body,
			&scored.alerts,
			self.system_address.as_deref(),
		);
		self.scoring.acknowledge(scored.body_id, &scored.alerts);
		let oldest = scored
			.required_times
			.iter()
			.filter_map(|time| timestamp(time.as_deref()))
			.min();
		RaisedAlert {
			key: scored.eligibility_key,
			expires_at: oldest.map_or(u64::MAX, |oldest| freshness.expiry(oldest)),
		}
	}

	fn snapshot_update(
		&mut self,
		snapshot: &edd_events::StateSnapshot,
		now: u64,
	) -> Result<Update> {
		let mut update = Update::default();
		let cutoff = self
			.cutoff
			.context("snapshot received before stream ready")?;
		if snapshot.topic != "exploration" {
			return Ok(update);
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
			if snapshot.system_address.as_deref() == Some(opportunity.system_address.as_str()) {
				opportunities.push(opportunity);
			}
		}
		let keys = if self.args.no_exploration {
			BTreeSet::new()
		} else {
			opportunities
				.iter()
				.map(|o| format!("{}:{}", o.id, o.evidence_key))
				.collect()
		};
		update.snapshot_keys = Some(keys);
		if self.args.no_exploration {
			return Ok(update);
		}
		for mut opportunity in opportunities {
			// New servers batch footfall separately, including during FSS.
			if self.args.no_footfall || snapshot.payload.get("footfall").is_some() {
				opportunity.footfall_observed_at = None;
			}
			if self
				.scoring
				.has_biology(&opportunity.system_address, opportunity.body_id)
			{
				continue;
			}
			if let Some(item) = derived(
				&opportunity,
				cutoff,
				self.freshness(now),
				self.system_address
					.as_deref()
					.zip(self.system_name.as_deref()),
			) && self.seen.remember(&item.id)
			{
				update.observations.push(Observation {
					kind: "Exploration".into(),
					display: item.text.clone(),
					body: item.body.clone(),
					speech: Some(item),
					suppression: None,
				});
			}
		}
		Ok(update)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	type Session = Policy;

	impl Policy {
		fn new() -> Self {
			Self::with_seen(Config::default(), 100, RecentIds::default())
		}
	}

	fn opportunity() -> Opportunity {
		serde_json::from_value(serde_json::json!({"id":"bio:1", "evidence_key":"facts", "rule_version":1, "system_address":"42", "body_id":7, "body_name":"Example", "biological_signals":2, "was_mapped":false, "footfall_status":"reported_absent", "reason_codes":["FOOTFALL_REPORTED_ABSENT"], "observed_at":"1970-01-01T00:01:40Z", "source_sequence":11, "evidence_change_sequence":11, "evidence_change_observed_at":"1970-01-01T00:01:40Z", "landable_observed_at":"1970-01-01T00:01:39Z", "biology_observed_at":"1970-01-01T00:01:38Z", "footfall_observed_at":"1970-01-01T00:01:37Z", "explanation":"", "speech_text":format!("Consider a detailed surface scan.{FOOTFALL_PHRASE}")})).unwrap()
	}

	const FRESHNESS: Freshness = Freshness {
		now: 101,
		activation: 100,
		max_age: 30,
	};

	#[test]
	fn old_and_future_observations_are_no_news() {
		let freshness = |now| Freshness { now, ..FRESHNESS };
		assert!(freshness(101).is_news(100));
		assert!(!freshness(101).is_news(90), "before the activation");
		assert!(freshness(101).is_recent(90));
		assert!(!freshness(140).is_recent(100), "too old");
		assert!(!freshness(100).is_recent(110), "from the future");
	}

	/// The registry in `edd-commander-state` is the published list of live uses.
	#[test]
	fn event_registry_names_the_live_uses() {
		use edd_commander_state::event_support::{JOURNAL_EVENTS, LiveUse};
		for event in JOURNAL_EVENTS {
			let kind = event.kind;
			let generic = format!("Journal event {kind} received.");
			// Signal reports without signals stay silent.
			let narrated = edd_event_narration::narrate(&serde_json::json!({
				"event":kind, "Signals":[{"Type":"$SAA_SignalType_Biological;","Count":2}],
			}))
			.is_some_and(|narration| narration.text != generic);
			for (live, used) in [
				(
					LiveUse::Alerts,
					SCORING_CONTEXT_EVENTS.contains(&kind)
						|| SYSTEM_CONTEXT_EVENTS.contains(&kind)
						|| FOOTFALL_EVENTS.contains(&kind),
				),
				(LiveUse::LoadSize, CARGO_CONTEXT_EVENTS.contains(&kind)),
				(LiveUse::Narrated, narrated),
			] {
				assert_eq!(event.live.contains(&live), used, "{kind} {live:?}");
			}
		}
		let registered = |kind: &&str| edd_commander_state::event_support::find(kind).is_some();
		// Try every quoted word in the narrator as a kind, so that one with its own
		// sentence can't be left out of the registry.
		for word in include_str!("../../edd-event-narration/src/lib.rs")
			.split('"')
			.filter(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric()))
		{
			let generic = format!("Journal event {word} received.");
			let own = edd_event_narration::narrate(&serde_json::json!({"event":word}))
				.is_some_and(|narration| narration.text != generic);
			assert!(!own || registered(&word), "{word}");
		}
		assert!(SCORING_CONTEXT_EVENTS.iter().all(registered));
		assert!(SYSTEM_CONTEXT_EVENTS.iter().all(registered));
		assert!(CARGO_CONTEXT_EVENTS.iter().all(registered));
		assert!(DEFAULT_EVENTS.split(',').all(|kind| registered(&kind)));
	}
	#[test]
	fn score_alerts_lead_without_repeating_signal_counts() {
		let mut state = ScoringState::default();
		state.observe(&serde_json::json!({"event":"Scan","SystemAddress":42,"BodyID":15,"PlanetClass":"Rocky body","Landable":true}));
		let event = serde_json::json!({"event":"FSSBodySignals","BodyName":"Example A 5 a","StarSystem":"Example","SystemAddress":42,"BodyID":15,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":6},{"Type":"$PlanetaryMiningLocation_Name;","Count":9}]});
		let observation = state.observe(&event).unwrap();
		let mut narration = edd_event_narration::narrate(&event).unwrap();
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
		let text = edd_event_narration::narrate(&event).unwrap().text;
		let scan = body_message(&event, Some("42"), &text).unwrap();
		assert_eq!(scan.followup, "Rocky. Landable.");
		assert!(body_message(&event, None, &text).is_none());
		event["event"] = serde_json::json!("FSSBodySignals");
		event["Signals"] = serde_json::json!([{"Type":"$SAA_SignalType_Biological;", "Count":6}]);
		let text = edd_event_narration::narrate(&event).unwrap().text;
		let signal = body_message(&event, Some("42"), &text).unwrap();
		assert_eq!(signal.followup, "Biological signals: 6.");
		let mut opportunity = opportunity();
		opportunity.body_name = "Example A 5 a".into();
		let alert = derived(&opportunity, 10, FRESHNESS, Some(("42", "Example"))).unwrap();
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
		let text = edd_event_narration::narrate(&event).unwrap().text;
		let complete = body_message(&event, Some("42"), &text).unwrap();
		assert_eq!(
			context.text(&text, Some(&complete), at),
			"Detailed surface scan complete."
		);
	}

	#[test]
	fn signal_labels_follow_live_system_context_and_clear_on_departure() {
		let mut session = Session::new();
		let mut event = JournalEvent {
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
			edd_event_narration::narrate(&payload).unwrap().text,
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
			FRESHNESS,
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
			FRESHNESS,
			Some(("43", "Antliae Sector RD-T b3-3")),
		)
		.unwrap();
		assert!(item.text.contains("Antliae"));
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
	fn only_a_new_live_loadout_event_sets_the_cargo_capacity() {
		let mut session = Session::new();
		let ready = StreamMessage::Ready {
			schema_version: STREAM_SCHEMA_VERSION,
			live_only: true,
			latest_sequence: 10,
		};
		session.update(&ready, 100).unwrap();
		let mut loadout = JournalEvent {
			id: "loadout-11".into(),
			sequence: 11,
			kind: "Loadout".into(),
			observed_at: None,
			received_at_unix: 0,
			system_address: None,
			payload: serde_json::json!({"event":"Loadout", "CargoCapacity":784}),
			replay: true,
		};
		let mut capacity_after = |event: &JournalEvent| {
			let event = event.clone();
			session
				.update(&StreamMessage::Event { event }, 100)
				.unwrap();
			session.cargo_capacity
		};
		assert_eq!(capacity_after(&loadout), None);
		loadout.replay = false;
		assert_eq!(capacity_after(&loadout), Some(784));
		loadout.payload["CargoCapacity"] = serde_json::json!(64);
		// A repeated ID cannot replace the capacity.
		assert_eq!(capacity_after(&loadout), Some(784));
	}

	#[test]
	fn derived_requires_live_meaningful_change_and_independent_fresh_components() {
		let mut opportunity = opportunity();
		assert!(derived(&opportunity, 10, FRESHNESS, None).is_some());
		assert!(derived(&opportunity, 11, FRESHNESS, None).is_none());
		opportunity.biology_observed_at = Some("1970-01-01T00:00:01Z".into());
		assert!(derived(&opportunity, 10, FRESHNESS, None).is_none());
		opportunity.biology_observed_at = None;
		assert!(derived(&opportunity, 10, FRESHNESS, None).is_none());
	}

	#[test]
	fn stale_footfall_phrase_is_omitted_without_losing_fresh_biology_suggestion() {
		let mut opportunity = opportunity();
		opportunity.footfall_observed_at = Some("1970-01-01T00:00:01Z".into());
		let speech = derived(&opportunity, 10, FRESHNESS, None).unwrap();
		assert!(!speech.text.contains("footfall"));
	}

	#[test]
	#[expect(
		clippy::too_many_lines,
		reason = "the fixture checks continuation and retraction across one ordered event stream"
	)]
	fn live_frames_produce_ordered_commands_with_age_continuation_and_retraction() {
		let mut policy = Policy::with_seen(
			Config {
				max_age_seconds: 30,
				..Config::default()
			},
			100,
			RecentIds::default(),
		);
		let ready = StreamMessage::Ready {
			schema_version: STREAM_SCHEMA_VERSION,
			live_only: true,
			latest_sequence: 6,
		};
		let event = |sequence: u64, address: &str, at: &str, payload: serde_json::Value| {
			StreamMessage::Event {
				event: JournalEvent {
					id: sequence.to_string(),
					sequence,
					kind: payload["event"].as_str().unwrap().into(),
					observed_at: Some(at.into()),
					received_at_unix: 100,
					system_address: Some(address.into()),
					replay: false,
					payload,
				},
			}
		};
		let at = "1970-01-01T00:01:40Z";
		let stale = event(
			7,
			"42",
			"1970-01-01T00:00:01Z",
			serde_json::json!({
				"event":"Docked","StationName":"Old station"
			}),
		);
		let scan = event(
			8,
			"42",
			at,
			serde_json::json!({
				"event":"Scan","StarSystem":"Example","BodyName":"Example A 5 a",
				"PlanetClass":"Rocky body","Landable":true
			}),
		);
		let signals = event(
			9,
			"42",
			at,
			serde_json::json!({
				"event":"FSSBodySignals","BodyName":"Example A 5 a",
				"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":6}]
			}),
		);
		let mut opportunity = opportunity();
		opportunity.body_name = "Example A 5 a".into();
		let snapshot = StreamMessage::Snapshot {
			snapshot: edd_events::StateSnapshot {
				topic: "exploration".into(),
				sequence: 11,
				system_address: Some("42".into()),
				payload: serde_json::json!({"opportunities":[opportunity]}),
			},
		};
		let departure = event(
			12,
			"43",
			at,
			serde_json::json!({
				"event":"FSDJump","StarSystem":"Next"
			}),
		);
		let speak = |id: &str, text: &str, priority, expires_at| Command::Speak {
			id: id.into(),
			text: text.into(),
			priority,
			expires_at,
		};

		let actual: Vec<_> = [
			&ready, &stale, &scan, &signals, &snapshot, &snapshot, &departure,
		]
		.into_iter()
		.map(|frame| policy.commands(frame, 101).unwrap())
		.collect();
		assert_eq!(
			actual,
			vec![
				vec![],
				vec![],
				vec![speak(
					"8",
					"Scanned Body \"A\" five \"a\". Rocky. Landable.",
					0,
					130
				)],
				vec![speak("9", "Biological signals: 6.", 0, 130)],
				vec![speak(
					"bio:1:facts",
					"Alert: Exploration opportunity. 2 biological signals. Suggest DSS scan. Landable. A prior scan reported no footfall.",
					1,
					128
				)],
				vec![],
				vec![
					Command::Retract {
						id: "bio:1:facts".into()
					},
					speak("12", "Arrival confirmed in Next.", 0, 130)
				],
			]
		);
	}
}
