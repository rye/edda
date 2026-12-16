//! Projects selected acknowledged messages again, beside a running worker.
//!
//! Held messages leave the spool this way once their schema, event or system is
//! supported. `--include-projected` also repeats messages that were projected
//! already: canonical evidence deduplicates the observation itself, while the
//! side projections that run after it see the message again. Signals that the
//! stored list of the same time lacks are added as well.
//!
//! The ACK never moves. A batch is durable in PostgreSQL before its outcomes
//! reach the ledger, so an interruption only repeats work.
//!
//! A message the database refuses stays held with the new error. A faulty
//! database refuses good messages too, so refusals are recorded only once it
//! accepted a message in the same run.
use crate::{
	Patience, Projected, ResourceGuard, budget, checkpoint,
	patience::Queue,
	projection::Projection,
	refusal,
	scope::Scope,
	spool::{Message, Reader},
	storage,
	store::Store,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use edda_eddn::{
	outcomes::{self, Classification, Entry, Held, Ledger, Standing},
	reservation::Reservation,
	retention,
};
use edda_galaxy::{eddn_short_schema, organic, stock, storage_limit::StorageLimit};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	borrow::Cow,
	collections::{BTreeMap, HashMap},
	path::Path,
	time::{Duration, Instant},
};

const PAGE_MESSAGES: usize = 1_024;
const PAGE_BYTES: usize = 8 * 1024 * 1024;
/// Outcomes are recorded at least this often, and after every page.
const RECORD_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, clap::Args)]
pub(crate) struct Options {
	/// Only messages of this schema, such as `navroute/1`; repeatable.
	#[arg(long)]
	schema: Vec<String>,
	/// Only messages with this event, such as `Scan`; repeatable.
	#[arg(long)]
	event: Vec<String>,
	/// Only messages held with this outcome, such as `unsupported_schema`; repeatable.
	#[arg(long, value_parser = held_classification, conflicts_with = "include_projected")]
	classification: Vec<Classification>,
	/// First sequence to select (default: the oldest retained message).
	#[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
	from: Option<u64>,
	/// Last sequence to select (default, and at most: the ACK).
	#[arg(long)]
	through: Option<u64>,
	/// Most messages selected in one run.
	#[arg(
		long,
		default_value_t = 10_000,
		value_parser = clap::value_parser!(u64).range(1..=10_000_000)
	)]
	limit: u64,
	/// Select every matching message still in the spool, also those already
	/// projected or without a recorded outcome, to repeat side projections.
	#[arg(long)]
	include_projected: bool,
	/// Project the selected messages; without it they are only counted.
	#[arg(long)]
	apply: bool,
	/// List the stored error of each rejected message instead of counting
	/// kinds. Needs no database.
	#[arg(long, conflicts_with_all = ["apply", "include_projected", "classification"])]
	errors: bool,
	/// Pause after each projected message, or after each merge into the typed
	/// tables, in milliseconds.
	#[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u64).range(0..=10_000))]
	delay_ms: u64,
}

fn held_classification(text: &str) -> Result<Classification, String> {
	Classification::parse(text)
		.filter(|value| value.held())
		.ok_or_else(|| {
			let names: Vec<_> = Classification::ALL
				.into_iter()
				.filter(|value| value.held())
				.map(Classification::as_str)
				.collect();
			format!("expected one of {}", names.join(", "))
		})
}

/// The two fields a filter needs, without building the whole envelope.
#[derive(Deserialize)]
struct Header<'a> {
	#[serde(rename = "$schemaRef", borrow, default)]
	schema: Option<Cow<'a, str>>,
	#[serde(borrow, default)]
	message: Option<Event<'a>>,
}
#[derive(Deserialize)]
struct Event<'a> {
	#[serde(borrow, default)]
	event: Option<Cow<'a, str>>,
}

/// Names in the form the ledger stores them. An empty list accepts anything.
struct Filter {
	schemas: Vec<String>,
	events: Vec<String>,
	classifications: Vec<Classification>,
}

impl Filter {
	fn new(options: &Options) -> Self {
		let names = |list: &[String], short: fn(&str) -> &str| {
			list.iter()
				.filter_map(|name| outcomes::stored_name(short(name)))
				.collect()
		};
		Self {
			schemas: names(&options.schema, eddn_short_schema),
			events: names(&options.event, |event| event),
			classifications: if options.errors {
				vec![Classification::Rejected]
			} else {
				options.classification.clone()
			},
		}
	}
	fn accepts(&self, schema: Option<&str>, event: Option<&str>) -> bool {
		let matches = |list: &[String], name: Option<&str>| {
			list.is_empty() || name.is_some_and(|name| list.iter().any(|entry| entry == name))
		};
		matches(&self.schemas, schema) && matches(&self.events, event)
	}
	fn accepts_held(&self, held: &Held) -> bool {
		self.accepts(held.schema.as_deref(), held.event.as_deref())
			&& (self.classifications.is_empty()
				|| self
					.classifications
					.iter()
					.any(|value| value.as_str() == held.classification))
	}
}

/// What the ledger says about a message before its replay.
enum Recorded {
	Held(Held),
	Projected,
	Untracked,
}

struct Selected {
	message: Message,
	schema: Option<String>,
	event: Option<String>,
	recorded: Recorded,
}

/// Matching messages in sequence order, read in pages that end a read
/// transaction each, so that capture's WAL can always shrink.
struct Selection<'a> {
	queue: &'a Queue,
	filter: Filter,
	include_projected: bool,
	/// Every earlier sequence was examined.
	next: u64,
	through: u64,
	/// Messages that may still be selected.
	left: usize,
	/// Held rows whose message is gone.
	missing: Vec<u64>,
}

impl Selection<'_> {
	fn done(&self) -> bool {
		self.left == 0 || self.next > self.through
	}

	fn page(&mut self, ledger: &mut Ledger) -> Result<Vec<Selected>> {
		let page = if self.include_projected {
			self.retained(ledger)?
		} else {
			self.held(ledger)?
		};
		self.left -= page.len();
		Ok(page)
	}

	fn describe(&self, report: &mut Value, oldest: Option<(u64, i64)>) {
		let oldest_at = oldest.and_then(|(_, at)| DateTime::<Utc>::from_timestamp(at, 0));
		report["oldest_sequence"] = json!(oldest.map(|(sequence, _)| sequence));
		report["oldest_at"] = json!(oldest_at);
		report["through"] = json!(self.through);
		report["next_sequence"] = json!((self.next <= self.through).then_some(self.next));
		report["missing"] = json!(self.missing.len());
	}

	fn held(&mut self, ledger: &Ledger) -> Result<Vec<Selected>> {
		let rows = ledger.held(self.next, self.through, PAGE_MESSAGES)?;
		let end = rows
			.last()
			.filter(|_| rows.len() == PAGE_MESSAGES)
			.map_or(self.through + 1, |row| row.sequence + 1);
		let mut page = Vec::new();
		let mut bytes = 0;
		for held in rows {
			if !self.filter.accepts_held(&held) {
				continue;
			}
			if page.len() == self.left || bytes >= PAGE_BYTES {
				self.next = held.sequence;
				return Ok(page);
			}
			let Some(message) = self.queue.read(|queue| queue.message(held.sequence))? else {
				self.missing.push(held.sequence);
				continue;
			};
			bytes += message.payload.len();
			page.push(Selected {
				message,
				schema: held.schema.clone(),
				event: held.event.clone(),
				recorded: Recorded::Held(held),
			});
		}
		self.next = end;
		Ok(page)
	}

	fn retained(&mut self, ledger: &mut Ledger) -> Result<Vec<Selected>> {
		let messages = self
			.queue
			.read(|queue| queue.page(self.next, self.through, PAGE_MESSAGES, PAGE_BYTES))?;
		let Some(end) = messages.last().map(|message| message.sequence) else {
			self.next = self.through + 1;
			return Ok(Vec::new());
		};
		let window = ledger.window(self.next, end)?;
		let mut held: HashMap<_, _> = ledger
			.held(self.next, end, messages.len())?
			.into_iter()
			.map(|held| (held.sequence, held))
			.collect();
		let mut page = Vec::new();
		for message in messages {
			let header = serde_json::from_slice::<Header>(&message.payload).ok();
			let schema = header
				.as_ref()
				.and_then(|header| header.schema.as_deref())
				.and_then(|schema| outcomes::stored_name(eddn_short_schema(schema)));
			let event = header
				.as_ref()
				.and_then(|header| header.message.as_ref()?.event.as_deref())
				.and_then(outcomes::stored_name);
			if !self.filter.accepts(schema.as_deref(), event.as_deref()) {
				continue;
			}
			if page.len() == self.left {
				self.next = message.sequence;
				return Ok(page);
			}
			message.verify()?;
			let recorded = match held.remove(&message.sequence) {
				Some(held) => Recorded::Held(held),
				None if window.standing(message.sequence) == Standing::Untracked => {
					Recorded::Untracked
				}
				None => Recorded::Projected,
			};
			page.push(Selected {
				message,
				schema,
				event,
				recorded,
			});
		}
		self.next = end + 1;
		Ok(page)
	}
}

/// A rejected message and its error. The text can quote a public message, so
/// nothing in it may control a terminal or reorder what it prints.
fn rejection(selected: &Selected) -> Value {
	let reason = match &selected.recorded {
		Recorded::Held(held) => held.reason.as_deref(),
		Recorded::Projected | Recorded::Untracked => None,
	};
	json!({
		"sequence":selected.message.sequence,
		"schema":selected.schema.as_deref().map(printable),
		"event":selected.event.as_deref().map(printable),
		"captured_at":DateTime::<Utc>::from_timestamp(selected.message.captured_at, 0),
		"error":reason.map(printable),
	})
}

fn printable(text: &str) -> String {
	let mut printable = String::with_capacity(text.len());
	for c in text.chars() {
		let hidden = matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
		if c.is_control() || hidden {
			printable.extend(c.escape_unicode());
		} else {
			printable.push(c);
		}
	}
	printable
}

type Kind = (Option<String>, Option<String>, String, Option<String>);

#[derive(Default)]
struct Totals {
	/// Selected messages and bytes by schema, event and earlier outcome.
	kinds: BTreeMap<Kind, (u64, u64)>,
	results: BTreeMap<(&'static str, Option<String>), u64>,
	selected: u64,
	bytes: u64,
	projected: u64,
	held: u64,
}

impl Totals {
	fn select(&mut self, selected: &Selected) {
		let (recorded, reason) = match &selected.recorded {
			Recorded::Held(held) => (
				held.classification.clone(),
				// An error text would make every rejected message its own kind.
				held.reason
					.clone()
					.filter(|_| held.classification != Classification::Rejected.as_str()),
			),
			Recorded::Projected => ("projected".into(), None),
			Recorded::Untracked => ("untracked".into(), None),
		};
		let bytes = selected.message.payload.len() as u64;
		let kind = self
			.kinds
			.entry((
				selected.schema.clone(),
				selected.event.clone(),
				recorded,
				reason,
			))
			.or_default();
		kind.0 += 1;
		kind.1 += bytes;
		self.selected += 1;
		self.bytes += bytes;
	}

	fn complete(&mut self, entry: &Entry) {
		self.projected += 1;
		self.held += u64::from(entry.classification.held());
		let reason = entry
			.reason
			.clone()
			.filter(|_| entry.classification != Classification::Rejected);
		*self
			.results
			.entry((entry.classification.as_str(), reason))
			.or_default() += 1;
	}

	fn report(&self) -> Value {
		let kinds: Vec<_> = self
			.kinds
			.iter()
			.map(|((schema, event, recorded, reason), (messages, bytes))| {
				json!({"schema":schema,"event":event,"recorded_as":recorded,"reason":reason,"messages":messages,"bytes":bytes})
			})
			.collect();
		let results: Vec<_> = self
			.results
			.iter()
			.map(|((classification, reason), messages)| {
				json!({"classification":classification,"reason":reason,"messages":messages})
			})
			.collect();
		json!({"selected":self.selected,"selected_bytes":self.bytes,"kinds":kinds,"projected":self.projected,"results":results,"still_held":self.held})
	}
}

/// The connections and pending outcomes of an applied replay.
struct Projector<'a> {
	root: &'a Path,
	queue: &'a Queue,
	guard: &'a ResourceGuard,
	limit: StorageLimit,
	budget: budget::Monitor,
	projection: Projection,
	quarantine: edda_eddn::Quarantine,
	/// Repeats nothing: a failed run is continued by hand.
	patience: Patience,
	entries: Vec<Entry>,
	refusals: Refusals,
	/// The first message whose new outcome the ledger lacks.
	unrecorded_from: Option<u64>,
	/// Something was committed since the last WAL flush.
	dirty: bool,
	recorded_at: Instant,
}

/// Refusals since the database last accepted a message.
#[derive(Default)]
struct Refusals {
	count: u32,
	first: Option<u64>,
	/// Their outcomes, not yet recorded.
	entries: Vec<Entry>,
	/// The database accepted a message in this run.
	accepted: bool,
}

impl<'a> Projector<'a> {
	async fn open(
		root: &'a Path,
		url: Option<&str>,
		queue: &'a Queue,
		connections: &edda_eddn::Connections,
		scope: Scope,
		guard: &'a ResourceGuard,
		filter: &Filter,
	) -> Result<Self> {
		let mut projection = Projection::open(Store::load(root)?, url, scope).await?;
		if let Projection::Retained { db, .. } = &mut projection {
			let organic = |schema: &String| schema == organic::SCHEMA;
			ensure!(
				!filter.schemas.iter().any(organic) || organic::installed(db).await?,
				"replay refused: {}",
				organic::MISSING
			);
			let stock = |schema: &String| stock::stores_schema(schema);
			ensure!(
				!filter.schemas.iter().any(stock) || stock::installed(db).await?,
				"replay refused: {}",
				stock::MISSING
			);
		}
		Ok(Self {
			root,
			queue,
			guard,
			limit: StorageLimit::load(root)?,
			budget: budget::Monitor::load(root)?,
			projection,
			quarantine: edda_eddn::Quarantine::sharing(connections),
			patience: Patience::new(Duration::ZERO, std::future::pending()),
			entries: Vec::new(),
			refusals: Refusals::default(),
			unrecorded_from: None,
			dirty: false,
			recorded_at: Instant::now(),
		})
	}

	/// Project up to [`Projection::page`] messages.
	async fn project(&mut self, selected: &[Selected], totals: &mut Totals) -> Result<()> {
		let Some(first) = selected.first() else {
			return Ok(());
		};
		self.unrecorded_from.get_or_insert(first.message.sequence);
		self.guard.check(&self.limit)?;
		self.budget.check(self.projection.connection()).await?;
		let messages: Vec<_> = selected.iter().map(|selected| &selected.message).collect();
		let projected = self
			.projection
			.project(&mut self.quarantine, &messages, &mut self.patience)
			.await?;
		self.dirty = true;
		for (selected, projected) in selected.iter().zip(projected) {
			self.complete(selected, projected, totals)?;
		}
		Ok(())
	}

	fn complete(
		&mut self,
		selected: &Selected,
		Projected { entry, report, .. }: Projected,
		totals: &mut Totals,
	) -> Result<()> {
		let sequence = selected.message.sequence;
		totals.complete(&entry);
		let known = match &selected.recorded {
			Recorded::Held(held) => {
				held.classification == entry.classification.as_str() && held.reason == entry.reason
			}
			Recorded::Projected => !entry.classification.held(),
			Recorded::Untracked => false,
		};
		if refusal::is_accepted(&report) {
			self.refusals.accepted = true;
			self.settle_refusals();
		}
		let refused = refusal::is_refused(&report);
		if !known {
			if refused {
				self.refusals.entries.push(entry);
			} else {
				self.entries.push(entry);
			}
		}
		// A refusal that the ledger already records decides nothing new.
		if refused && !known {
			self.refusals.first.get_or_insert(sequence);
			self.refusals.count += 1;
			ensure!(
				self.refusals.count < refusal::MAX_RUN,
				"the database refused {} messages without accepting one, so the fault is probably not in the messages; their recorded outcomes are unchanged. Last refusal: {}",
				self.refusals.count,
				report["error"].as_str().unwrap_or_default()
			);
		}
		Ok(())
	}

	/// Count the refusals so far as faults of their messages.
	fn settle_refusals(&mut self) {
		self.entries.append(&mut self.refusals.entries);
		self.refusals.count = 0;
		self.refusals.first = None;
	}

	/// Say where to continue after `error`.
	async fn stop(&mut self, ledger: &mut Ledger, error: anyhow::Error) -> anyhow::Error {
		// The database still works, so keep what was decided before the run.
		if self.refusals.count >= refusal::MAX_RUN
			&& let Err(error) = self.record(ledger).await
		{
			return error;
		}
		let from = self.unrecorded_from.unwrap_or(1);
		error.context(format!("replay stopped; continue with --from {from}"))
	}

	/// Record what is left. Returns the refusals that stay undecided, because
	/// the database accepted nothing in this run.
	async fn finish(&mut self, ledger: &mut Ledger) -> Result<u32> {
		if self.refusals.accepted {
			self.settle_refusals();
		}
		self.record(ledger).await?;
		Ok(self.refusals.count)
	}

	/// Make the projections durable, then record their outcomes.
	async fn record(&mut self, ledger: &mut Ledger) -> Result<()> {
		if std::mem::take(&mut self.dirty) {
			let _flushed = checkpoint::flush_wal(self.projection.connection()).await?;
		}
		self.recorded_at = Instant::now();
		if self.entries.is_empty() {
			self.unrecorded_from = self.refusals.first;
			return Ok(());
		}
		// Near the quota, retention may have deleted a message that was handled
		// before and is held now. A held row must not outlive its message.
		let _exclusive = self
			.entries
			.iter()
			.any(|entry| entry.classification.held())
			.then(|| retention::exclude(self.root))
			.transpose()?;
		let mut entries = Vec::with_capacity(self.entries.len());
		for entry in self.entries.drain(..) {
			if !entry.classification.held()
				|| self.queue.read(|queue| queue.contains(entry.sequence))?
			{
				entries.push(entry);
			}
		}
		ledger
			.commit(&entries)
			.context("record replayed outcomes")?;
		self.unrecorded_from = self.refusals.first;
		Ok(())
	}
}

/// Replay, or without `apply` only count, the selected messages. Returns the
/// summary and whether `shutdown` ended the run early.
pub(crate) async fn run(
	root: &Path,
	url: Option<&str>,
	options: &Options,
	guard: &ResourceGuard,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<(Value, bool)> {
	let connections = edda_eddn::Connections::new(root);
	// A lock this process cannot release would stop capture. Everything that is
	// not recorded yet can be projected again.
	tokio::select! {
		biased;
		result = run_on(&connections, url, options, guard, shutdown) => result,
		error = connections.watch() => Err(error),
	}
}

/// Projects messages again whose system or station was unknown when they arrived.
/// A docking message, for example, often comes before the one that stores its
/// station.
pub(crate) struct Retry {
	due: Instant,
	/// Where the next run starts, so that messages which stay held cannot keep
	/// later ones from their turn.
	from: u64,
}

impl Retry {
	const INTERVAL: Duration = Duration::from_mins(10);
	/// Projection waits for a run, so each one is short.
	const LIMIT: u64 = 1_000;

	pub(crate) fn new() -> Self {
		Self {
			due: Instant::now() + Self::INTERVAL,
			from: 1,
		}
	}

	pub(crate) fn due(&self) -> bool {
		Instant::now() >= self.due
	}

	/// Run once and return whether `shutdown` ended the run. A failure is only
	/// logged: the messages stay held, and the next run selects them again.
	pub(crate) async fn run(
		&mut self,
		connections: &edda_eddn::Connections,
		url: Option<&str>,
		guard: &ResourceGuard,
		shutdown: impl Future<Output = std::io::Result<()>>,
	) -> bool {
		let options = Options {
			schema: Vec::new(),
			event: Vec::new(),
			classification: vec![Classification::Deferred],
			from: Some(self.from),
			through: None,
			limit: Self::LIMIT,
			include_projected: false,
			apply: true,
			errors: false,
			delay_ms: 0,
		};
		let run = run_on(connections, url, &options, guard, shutdown);
		let interrupted = match Box::pin(run).await {
			Ok((report, interrupted)) => {
				self.from = report["next_sequence"].as_u64().unwrap_or(1);
				let count = |name: &str| report[name].as_u64().unwrap_or_default();
				let settled = count("projected").saturating_sub(count("still_held"));
				if settled > 0 {
					eprintln!(
						"deferred messages: settled {settled} of {}",
						count("selected")
					);
				}
				interrupted
			}
			Err(error) => {
				self.from = 1;
				eprintln!("warning: deferred messages were not retried: {error:#}");
				false
			}
		};
		self.due = Instant::now() + Self::INTERVAL;
		interrupted
	}
}

#[expect(
	clippy::too_many_lines,
	reason = "one loop keeps selection, projection and its record in their required order"
)]
async fn run_on(
	connections: &edda_eddn::Connections,
	url: Option<&str>,
	options: &Options,
	guard: &ResourceGuard,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<(Value, bool)> {
	let root = connections.root();
	let started = Instant::now();
	let scope = Scope::load(root).context("configure-scope required before replay")?;
	let queue = Queue::new(connections, edda_eddn::retry::Gate::default());
	ensure!(
		queue.read(|queue| Ok(matches!(queue, Reader::Sqlite(_))))?,
		"replay requires a SQLite queue; run scripts/galaxy-queue-migrate.py"
	);
	let ack = storage::ack(root)?;
	let mut ledger = if options.apply {
		Ledger::open(root)?
	} else {
		Ledger::open_existing(root)?.map_or_else(Ledger::empty, Ok)?
	};
	queue.read(|queue| ledger.check_queue(queue, ack))?;
	let reservation = options
		.apply
		.then(|| Reservation::acquire(root))
		.transpose()?;
	let from = options.from.unwrap_or(1);
	// Held messages are safe without it. The lock stays for the whole run.
	let keeping = reservation.as_ref().filter(|_| options.include_projected);
	if let Some(reservation) = keeping {
		reservation.keep_from(from)?;
	}
	let oldest = queue.read(Reader::oldest)?;
	let filter = Filter::new(options);
	let mut projector = if options.apply {
		Some(Projector::open(root, url, &queue, connections, scope, guard, &filter).await?)
	} else {
		None
	};
	let mut selection = Selection {
		queue: &queue,
		filter,
		include_projected: options.include_projected,
		next: from.max(oldest.map_or(1, |(sequence, _)| sequence)),
		through: options.through.unwrap_or(u64::MAX).min(ack),
		left: usize::try_from(options.limit)?,
		missing: Vec::new(),
	};
	let mut totals = Totals::default();
	let mut errors = Vec::new();
	let mut interrupted = false;
	tokio::pin!(shutdown);
	'pages: while !selection.done() {
		if let Some(reservation) = keeping {
			reservation.keep_from(selection.next)?;
		}
		// A worker that rewinds meanwhile projects what is now above its ACK.
		selection.through = selection.through.min(storage::ack(root)?);
		let page = selection.page(&mut ledger)?;
		let at_once = projector
			.as_ref()
			.map_or(1, |projector| projector.projection.page());
		for selected in page.chunks(at_once) {
			tokio::select! {
				biased;
				_ = &mut shutdown => {
					interrupted = true;
					selection.next = selected[0].message.sequence;
					break 'pages;
				},
				() = std::future::ready(()) => {}
			}
			for selected in selected {
				totals.select(selected);
				if options.errors {
					errors.push(rejection(selected));
				}
			}
			let Some(projector) = &mut projector else {
				continue;
			};
			if let Err(error) = projector.project(selected, &mut totals).await {
				return Err(projector.stop(&mut ledger, error).await);
			}
			if projector.recorded_at.elapsed() >= RECORD_INTERVAL {
				projector.record(&mut ledger).await?;
				let last = selected[selected.len() - 1].message.sequence;
				progress(&totals, started, last);
			}
			if options.delay_ms > 0 {
				tokio::time::sleep(Duration::from_millis(options.delay_ms)).await;
			}
		}
		if let Some(projector) = &mut projector {
			projector.record(&mut ledger).await?;
		}
	}
	let mut undecided = 0;
	if let Some(projector) = &mut projector {
		undecided = projector.finish(&mut ledger).await?;
		// Deleted messages never return, so these rows would be held forever.
		ledger.release(&selection.missing)?;
	}
	let mut report = totals.report();
	selection.describe(&mut report, oldest);
	if options.errors {
		report["errors"] = json!(errors);
	}
	report["undecided_refusals"] = json!(undecided);
	report["applied"] = json!(options.apply);
	report["held_in_spool"] = json!(ledger.totals()?.held);
	report["interrupted"] = json!(interrupted);
	report["seconds"] = json!(started.elapsed().as_secs_f64());
	Ok((report, interrupted))
}

fn progress(totals: &Totals, started: Instant, sequence: u64) {
	let seconds = started.elapsed().as_secs_f64();
	#[expect(clippy::cast_precision_loss, reason = "a displayed rate")]
	let rate = totals.projected as f64 / seconds;
	eprintln!(
		"replay: {} messages in {seconds:.0} s ({rate:.0}/s), {} still held, through sequence {sequence}",
		totals.projected, totals.held
	);
}

#[cfg(test)]
mod tests;
