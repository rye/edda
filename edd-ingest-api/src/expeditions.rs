//! Expeditions that a commander follows: when they started, what the public catalog
//! had then, and what became of each stop.
//!
//! What the commander did is read from the journal each time and never stored. The
//! file beside the captured routes keeps only the plan, its aims and the checks of the
//! catalog, which nothing can repeat later. All of it is private: it is never
//! written to the catalog, and a log line names no system.
mod attribution;
mod evidence;
mod trail;
mod view;
mod worker;

use crate::{
	App, Credential,
	database::GalaxyReader,
	failure::{Failure, FailureKind, fail, unavailable},
	http_boundary,
	plotted_routes::{self, baselines, reconnaissance},
	read_models::Position,
	routes::HttpError,
};
use axum::{
	Json, Router,
	body::Bytes,
	extract::{Query, State, rejection::QueryRejection},
	http::{HeaderMap, StatusCode, header},
	routing::{get, post},
};
use edd_commander_state::{
	Commander,
	body_scans::{BodyScans, MARGIN_SECONDS, Span, SpanEnd},
};
use edd_journal_protocol::expeditions::{
	Aim, EXPEDITIONS_FILE, Expedition, ExpeditionEnd, ExpeditionLeg, ExpeditionPart,
	ExpeditionStop, Expeditions, MAX_EXPEDITION_KEPT_STOPS, MAX_EXPEDITION_LEGS,
	MAX_EXPEDITION_PARTS, MAX_EXPEDITION_STOPS, MAX_EXPEDITION_SYSTEMS, MAX_EXPEDITIONS,
	MAX_EXPEDITIONS_BYTES, StopAdded, StopKind, is_playtime,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	collections::VecDeque,
	path::Path,
	sync::{Arc, Mutex},
};
use worker::Worker;

/// The largest plan: 64 stops with their names and notes.
const BODY_BYTES: usize = 128 * 1024;
/// Changes that are remembered, so that a repeated one is not made again.
const MOST_CHANGES: usize = 64;

/// The expeditions of one commander.
#[derive(Clone)]
pub(crate) struct Own {
	files: Files,
	app: App,
	/// None without a galaxy database. Then nothing can be compared.
	worker: Option<Worker>,
	made: Arc<Mutex<Made>>,
}

/// The newest changes. A client that got no answer can send the same change again. They are
/// lost with a restart.
type Made = VecDeque<MadeChange>;

#[derive(Clone)]
struct MadeChange {
	request_id: String,
	/// The trip that the answer showed.
	trip: Option<String>,
}

/// Where they are kept, under the lock of all writers of the companion files.
#[derive(Clone)]
pub(crate) struct Files {
	pub(crate) root: Arc<Path>,
	pub(crate) collector: Arc<str>,
	pub(crate) lock: Arc<Mutex<()>>,
}

impl Files {
	/// Works on the files while nobody else does.
	fn locked<T>(&self, work: impl FnOnce(&Self) -> anyhow::Result<T>) -> anyhow::Result<T> {
		let _lock = self
			.lock
			.lock()
			.map_err(|_poisoned| anyhow::anyhow!("the companion files are unavailable"))?;
		work(self)
	}

	fn load(&self) -> anyhow::Result<Expeditions> {
		load(&self.root)
	}

	fn save(&self, kept: &mut Expeditions) -> anyhow::Result<()> {
		save(&self.root, kept)
	}

	/// The captured routes, the oldest first, with what they showed about the time
	/// before each plot.
	fn plots(&self) -> anyhow::Result<Vec<reconnaissance::Plot>> {
		plots(&self.root, &self.collector)
	}
}

fn load(root: &Path) -> anyhow::Result<Expeditions> {
	let path = root.join(EXPEDITIONS_FILE);
	if edd_files::entry_absent(&path)? {
		return Ok(Expeditions::default());
	}
	let kept: Expeditions = serde_json::from_value(crate::companion::load_bounded(
		&path,
		MAX_EXPEDITIONS_BYTES,
	)?)?;
	anyhow::ensure!(kept.valid(), "invalid expeditions");
	Ok(kept)
}

/// The oldest finished ones make room if they have to.
fn save(root: &Path, kept: &mut Expeditions) -> anyhow::Result<()> {
	loop {
		let bytes = serde_json::to_vec(kept)?;
		if bytes.len() <= MAX_EXPEDITIONS_BYTES && kept.expeditions.len() <= MAX_EXPEDITIONS {
			anyhow::ensure!(kept.valid(), "invalid expeditions");
			crate::companion::publish(root, &root.join(EXPEDITIONS_FILE), &bytes)?;
			return Ok(());
		}
		let oldest = kept.expeditions.iter().position(|own| !own.is_active());
		let oldest = oldest.ok_or_else(|| anyhow::anyhow!("an expedition is too large"))?;
		kept.expeditions.remove(oldest);
	}
}

fn plots(root: &Path, collector: &str) -> anyhow::Result<Vec<reconnaissance::Plot>> {
	let history = plotted_routes::load(root, collector)?;
	// Without them the routes are still known.
	let baselines = baselines::load(root)
		.inspect_err(|error| {
			eprintln!(
				"route_baselines_unreadable: {}",
				edd_pg_session::safe_cause(error)
			);
		})
		.unwrap_or_default();
	Ok(reconnaissance::plots(&history, &baselines))
}

/// Notes which stops a route that was just captured leads to, because only the
/// newest routes are kept. The caller has the lock of the files.
pub(crate) fn note_plot(root: &Path, collector: &str) -> anyhow::Result<()> {
	let mut kept = load(root)?;
	let Some(own) = kept.expeditions.iter_mut().find(|own| own.is_active()) else {
		return Ok(());
	};
	if evidence::plotted(own, &plots(root, collector)?) {
		save(root, &mut kept)?;
	}
	Ok(())
}

impl Own {
	pub(crate) fn new(files: Files, app: &App, galaxy: Option<GalaxyReader>) -> Self {
		let worker = galaxy.map(|galaxy| Worker::new(files.clone(), galaxy, app.shutdown.clone()));
		let own = Self {
			files,
			app: app.clone(),
			worker,
			made: Arc::default(),
		};
		// A trip that was under way when the server stopped.
		own.check();
		own
	}

	/// Compares with the catalog soon, in the background.
	pub(crate) fn check(&self) {
		if let Some(worker) = &self.worker {
			worker.check();
		}
	}

	/// The read alone, for a prefix that can change nothing.
	pub(crate) fn reads(&self, prefix: &str, reader: Credential) -> Router {
		Router::new()
			.route(&format!("{prefix}/expeditions"), get(show))
			.route(&format!("{prefix}/expeditions/trail"), get(show_trail))
			.layer(axum::middleware::map_response(crate::companion::no_store))
			.with_state((self.clone(), reader))
	}

	/// The dashboard's routes. Its permissions decide who may send a change.
	pub(crate) fn dashboard(&self, reader: Credential) -> Router {
		let changes = http_boundary::protect_with_body_limit(
			Router::new().route("/v1/dashboard/commander/expeditions", post(change)),
			reader,
			BODY_BYTES,
		)
		.with_state((self.clone(), reader));
		self.reads("/v1/dashboard/commander", reader).merge(changes)
	}

	/// Reads the journal and the files at one moment.
	async fn read<T: Send + 'static>(
		&self,
		read: impl FnOnce(&Self, &Commander, Position) -> Result<T, Failure> + Send + 'static,
	) -> Result<T, Failure> {
		let own = self.clone();
		self.app
			.read_journal(move |commander, position| read(&own, commander, position))
			.await
	}

	fn stored<T>(&self, work: impl FnOnce(&Files) -> anyhow::Result<T>) -> Result<T, Failure> {
		self.files
			.locked(work)
			.map_err(|error| unavailable("expeditions_unavailable", error))
	}

	fn changes(&self) -> anyhow::Result<std::sync::MutexGuard<'_, Made>> {
		self.made
			.lock()
			.map_err(|_poisoned| anyhow::anyhow!("the changes are unavailable"))
	}

	fn made(&self, request_id: Option<&str>) -> anyhow::Result<Option<MadeChange>> {
		let made = self.changes()?;
		let same = |made: &&MadeChange| Some(&*made.request_id) == request_id;
		Ok(made.iter().find(same).cloned())
	}

	fn keep_made(&self, request_id: Option<String>, trip: Option<String>) -> anyhow::Result<()> {
		let mut made = self.changes()?;
		if let Some(request_id) = request_id {
			made.truncate(MOST_CHANGES - 1);
			made.push_front(MadeChange { request_id, trip });
		}
		Ok(())
	}

	fn view(
		&self,
		mut kept: Expeditions,
		plots: &[reconnaissance::Plot],
		chosen: Option<&str>,
		commander: &Commander,
		position: Position,
	) -> Result<Value, Failure> {
		let index = choose(&kept, chosen)?;
		if let Some(index) = index {
			// What was captured since it was last saved.
			evidence::plotted(&mut kept.expeditions[index], plots);
		}
		Ok(view::view(
			&kept,
			index,
			view::Journal {
				scans: commander.body_scans(),
				unsold: commander.unsold_data(),
				position,
			},
			self.worker.is_some(),
		))
	}
}

/// The place of the trip with this ID, or else of the one that goes on.
fn choose(kept: &Expeditions, id: Option<&str>) -> Result<Option<usize>, Failure> {
	let mut trips = kept.expeditions.iter();
	match id {
		Some(id) => trips
			.position(|own| own.id == id)
			.map(Some)
			.ok_or_else(|| fail(FailureKind::NotFound, "expedition_not_found")),
		None => Ok(trips.position(Expedition::is_active)),
	}
}

type Shared = (Own, Credential);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
	/// Without one it is the trip that goes on, if there is one.
	expedition: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrailChoice {
	expedition: Option<String>,
	/// The `through` of an earlier answer. Then only what is new since comes.
	after: Option<u64>,
}

fn authorize(reader: &Credential, headers: &HeaderMap) -> Result<(), HttpError> {
	if reader.authorizes(headers) {
		return Ok(());
	}
	Err((
		StatusCode::UNAUTHORIZED,
		Json(json!({"error":"unauthorized"})),
	))
}

fn invalid_query() -> Failure {
	fail(FailureKind::Invalid, "invalid_expedition_query")
}

fn is_id(id: &str) -> bool {
	(1..=64).contains(&id.len())
}

/// Where the commander went. It is long, so it is not a part of the other answer, which
/// says with `trail_through` whether there is more of it.
async fn show_trail(
	State((own, reader)): State<Shared>,
	headers: HeaderMap,
	query: Result<Query<TrailChoice>, QueryRejection>,
) -> Result<Json<Value>, HttpError> {
	authorize(&reader, &headers)?;
	let Query(TrailChoice {
		expedition: id,
		after,
	}) = query.map_err(|_invalid| invalid_query())?;
	let answer = own
		.read(move |own, commander, position| {
			let kept = own.stored(Files::load)?;
			let index = choose(&kept, id.as_deref())?
				.ok_or_else(|| fail(FailureKind::NotFound, "expedition_not_found"))?;
			let own = &kept.expeditions[index];
			let view::Context { trail, trip, .. } =
				view::Context::new(own, commander.body_scans(), position);
			// The first ones may be gone since, and the places of the others changed.
			let after = after.filter(|_| !trip.truncated);
			Ok(trail::steps(own, &trail, commander.unsold_data(), after))
		})
		.await?;
	Ok(Json(answer))
}

async fn show(
	State((own, reader)): State<Shared>,
	headers: HeaderMap,
	query: Result<Query<Choice>, QueryRejection>,
) -> Result<Json<Value>, HttpError> {
	authorize(&reader, &headers)?;
	let Query(Choice { expedition: id }) = query.map_err(|_invalid| invalid_query())?;
	let (answer, is_old) = own
		.read(move |own, commander, position| {
			let (kept, plots) = own.stored(|files| Ok((files.load()?, files.plots()?)))?;
			let is_old = worker::is_old(&kept, now());
			let answer = own.view(kept, &plots, id.as_deref(), commander, position)?;
			Ok((answer, is_old))
		})
		.await?;
	if is_old {
		// Someone is looking, so the next answer should be newer.
		own.check();
	}
	Ok(Json(answer))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
	Start,
	Finish,
	Resume,
	Delete,
	Skip,
	ChangeAim,
	AddStops,
}

/// What a client sends. An enum with the action as its tag could not read numbers,
/// because the build keeps them exact.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
	action: Kind,
	/// An ID that the client makes up. A change that was made already is not made again.
	request_id: Option<String>,
	/// To start with, for a new aim, or to add.
	stops: Option<Vec<NewStop>>,
	/// To start with, or the new one.
	aim: Option<Aim>,
	/// The time to play that a new leg is planned for.
	minutes: Option<u16>,
	/// The stops that are left stay with a new aim.
	keep: Option<bool>,
	/// The new stops come before those that are left.
	next: Option<bool>,
	/// The trip that any other action is about.
	expedition: Option<String>,
	/// The place in the order of a stop to skip, or not to skip.
	stop: Option<usize>,
	/// Its name, so that another stop is never skipped in its place.
	name: Option<String>,
	skipped: Option<bool>,
}

impl Change {
	/// The ID and what to do. None if a part is missing, invalid or not of this action.
	fn read(self) -> Option<(Option<String>, Step)> {
		let request_id = self.request_id.clone();
		if request_id.as_deref().is_some_and(|id| !is_id(id)) {
			return None;
		}
		Some((request_id, self.step()?))
	}

	fn step(self) -> Option<Step> {
		let Self {
			action,
			stops,
			aim,
			minutes,
			keep,
			next,
			expedition,
			stop,
			name,
			skipped,
			..
		} = self;
		let has_stops = stops.is_some();
		if minutes.is_some_and(|minutes| aim.is_none() || !is_playtime(minutes)) {
			return None;
		}
		let stops = NewStop::read_all(stops.unwrap_or_default())?;
		let alter = |action| expedition.clone().map(|id| Step::Alter(id, action));
		match (action, stop, name, skipped, keep, next) {
			// Without an aim, it is a survey of its stops.
			(Kind::Start, None, None, None, None, None)
				if expedition.is_none() && (aim.is_some() || !stops.is_empty()) =>
			{
				let aim = aim.unwrap_or_default();
				Some(Step::Start(Goal { aim, minutes }, stops))
			}
			(Kind::ChangeAim, None, None, None, keep, None) => alter(Action::ChangeAim {
				goal: Goal { aim: aim?, minutes },
				stops,
				keep: keep.unwrap_or_default(),
			}),
			(Kind::AddStops, None, None, None, None, next)
				if aim.is_none() && !stops.is_empty() =>
			{
				alter(Action::AddStops {
					stops,
					next: next.unwrap_or_default(),
				})
			}
			_ if has_stops || aim.is_some() => None,
			(Kind::Finish, None, None, None, None, None) => alter(Action::Finish),
			(Kind::Resume, None, None, None, None, None) => alter(Action::Resume),
			(Kind::Delete, None, None, None, None, None) => alter(Action::Delete),
			(Kind::Skip, Some(stop), name, Some(skipped), None, None) => alter(Action::Skip {
				stop,
				name,
				skipped,
			}),
			_ => None,
		}
	}
}

/// What a leg is for, and the time to play that it is planned for.
#[derive(Clone, Copy)]
struct Goal {
	aim: Aim,
	minutes: Option<u16>,
}

impl Goal {
	/// A leg that begins now.
	const fn leg(self, now: i64, position: Position) -> ExpeditionLeg {
		let mut leg = ExpeditionLeg::new(self.aim, now, position.received_through);
		leg.minutes = self.minutes;
		leg
	}
}

/// A change whose parts are checked.
enum Step {
	Start(Goal, Vec<ExpeditionStop>),
	/// Of the trip with this ID.
	Alter(String, Action),
}

enum Action {
	Finish,
	Resume,
	Delete,
	Skip {
		stop: usize,
		name: Option<String>,
		skipped: bool,
	},
	ChangeAim {
		goal: Goal,
		stops: Vec<ExpeditionStop>,
		keep: bool,
	},
	AddStops {
		stops: Vec<ExpeditionStop>,
		next: bool,
	},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewStop {
	kind: StopKind,
	/// A decimal string, because addresses exceed the numbers of JavaScript.
	address: Option<String>,
	name: String,
	position_ly: [f64; 3],
	note: Option<String>,
}

impl NewStop {
	fn read_all(stops: Vec<Self>) -> Option<Vec<ExpeditionStop>> {
		if stops.len() > MAX_EXPEDITION_STOPS {
			return None;
		}
		stops.into_iter().map(Self::read).collect()
	}

	fn read(self) -> Option<ExpeditionStop> {
		let address = match self.address {
			Some(text) => Some(text.parse().ok()?),
			None => None,
		};
		let stop = ExpeditionStop {
			kind: self.kind,
			address,
			name: self.name,
			position_ly: self.position_ly,
			note: self.note,
			skipped: false,
			leg: 0,
			added: None,
		};
		stop.valid().then_some(stop)
	}
}

/// `POST`, with JSON alone: no form of another site can send it.
async fn change(
	State((own, reader)): State<Shared>,
	headers: HeaderMap,
	body: Bytes,
) -> Result<Json<Value>, HttpError> {
	authorize(&reader, &headers)?;
	let is_json = headers.get(header::CONTENT_TYPE).is_some_and(|kind| {
		kind.to_str()
			.is_ok_and(|kind| kind.split(';').next() == Some("application/json"))
	});
	if !is_json {
		return Err((
			StatusCode::UNSUPPORTED_MEDIA_TYPE,
			Json(json!({"error":"json_required"})),
		));
	}
	let (request_id, step) = serde_json::from_slice(&body)
		.ok()
		.and_then(Change::read)
		.ok_or_else(|| fail(FailureKind::Invalid, "invalid_expedition_change"))?;
	let answer = own
		.read(move |own, commander, position| {
			let now = now();
			// The whole change happens under one lock, so two of them can't both start.
			let changed = own.stored(|files| {
				let mut kept = files.load()?;
				let plots = files.plots()?;
				if let Some(MadeChange { trip, .. }) = own.made(request_id.as_deref())? {
					// It may have been deleted since.
					let chosen = trip.filter(|id| kept.expeditions.iter().any(|own| own.id == *id));
					return Ok(Ok((kept, plots, chosen)));
				}
				let chosen = match step {
					Step::Start(goal, stops) => {
						start(&mut kept, goal, stops, &plots, now, position)
					}
					Step::Alter(id, action) => {
						alter(&mut kept, id, action, now, commander.body_scans(), position)
					}
				};
				if let Ok(chosen) = &chosen {
					files.save(&mut kept)?;
					own.keep_made(request_id, chosen.clone())?;
				}
				Ok(chosen.map(|chosen| (kept, plots, chosen)))
			})?;
			let (kept, plots, chosen) = changed?;
			own.view(kept, &plots, chosen.as_deref(), commander, position)
		})
		.await?;
	own.check();
	Ok(Json(answer))
}

fn start(
	kept: &mut Expeditions,
	goal: Goal,
	stops: Vec<ExpeditionStop>,
	plots: &[reconnaissance::Plot],
	now: i64,
	position: Position,
) -> Result<Option<String>, Failure> {
	if kept.expeditions.iter().any(Expedition::is_active) {
		return Err(fail(FailureKind::Conflict, "expedition_active"));
	}
	let id = uuid::Uuid::new_v4().to_string();
	// An older program can read a survey of its stops, and nothing else.
	let is_plain = goal.aim == Aim::Survey && goal.minutes.is_none() && !stops.is_empty();
	let leg = (!is_plain).then(|| goal.leg(now, position));
	let mut own = Expedition {
		id: id.clone(),
		parts: vec![ExpeditionPart {
			started_at: now,
			after_sequence: position.received_through,
			ended: None,
		}],
		legs: leg.into_iter().collect(),
		stops,
		systems: std::collections::BTreeMap::new(),
	};
	evidence::plotted(&mut own, plots);
	kept.expeditions.push(own);
	Ok(Some(id))
}

/// The ID of the trip to show then. None after one was deleted.
fn alter(
	kept: &mut Expeditions,
	id: String,
	action: Action,
	now: i64,
	scans: &BodyScans,
	position: Position,
) -> Result<Option<String>, Failure> {
	let conflict = |code| Err(fail(FailureKind::Conflict, code));
	let any_active = kept.expeditions.iter().any(Expedition::is_active);
	let index = kept
		.expeditions
		.iter()
		.position(|own| own.id == id)
		.ok_or_else(|| fail(FailureKind::NotFound, "expedition_not_found"))?;
	let own = &mut kept.expeditions[index];
	match action {
		Action::Finish => match own.parts.last_mut() {
			Some(part) if part.ended.is_none() => {
				part.ended = Some(ExpeditionEnd {
					at: now.max(part.started_at),
					sequence: position.received_through,
				});
			}
			_ => return conflict("expedition_finished"),
		},
		Action::Resume => {
			if any_active {
				return conflict("expedition_active");
			}
			if own.parts.len() >= MAX_EXPEDITION_PARTS {
				return conflict("expedition_resumed_too_often");
			}
			own.parts.push(ExpeditionPart {
				started_at: now,
				after_sequence: position.received_through,
				ended: None,
			});
			// The newest is the last to make room for another.
			let own = kept.expeditions.remove(index);
			kept.expeditions.push(own);
		}
		Action::Delete => {
			kept.expeditions.remove(index);
			return Ok(None);
		}
		Action::Skip {
			stop,
			name,
			skipped,
		} => {
			let stop = own
				.stops
				.get_mut(stop)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_expedition_change"))?;
			if name.is_some_and(|name| name != stop.name) {
				return conflict("expedition_changed");
			}
			stop.skipped = skipped;
		}
		Action::ChangeAim { .. } | Action::AddStops { .. } if !own.is_active() => {
			return conflict("expedition_finished");
		}
		Action::ChangeAim { goal, stops, keep } => {
			if own.legs().len() >= MAX_EXPEDITION_LEGS {
				return conflict("expedition_aim_changed_too_often");
			}
			let left = view::Context::new(own, scans, position).stops();
			let before = own.leg();
			own.legs = own.legs();
			own.legs.push(goal.leg(now, position));
			let kept = own
				.stops
				.iter_mut()
				.zip(left)
				.filter(|(_, state)| keep && state.is_left);
			for (stop, _) in kept {
				stop.leg = before + 1;
			}
			let end = own.stops.len();
			add(own, stops, end, scans, now, position)?;
		}
		Action::AddStops { stops, next } => {
			let left = view::Context::new(own, scans, position).stops();
			let first = left.iter().position(|state| state.is_left);
			let at = first.filter(|_| next).unwrap_or(own.stops.len());
			add(own, stops, at, scans, now, position)?;
		}
	}
	Ok(Some(id))
}

/// Puts more stops into the leg that goes on. What is over makes room, so that a long trip
/// can always go on: only the stops that are still to be made have a limit of their own.
fn add(
	own: &mut Expedition,
	stops: Vec<ExpeditionStop>,
	at: usize,
	scans: &BodyScans,
	now: i64,
	position: Position,
) -> Result<(), Failure> {
	// A plain survey has none, and what is forgotten is counted there.
	own.legs = own.legs();
	let leg = own.leg();
	let added = Some(StopAdded {
		at: now,
		after_sequence: position.received_through,
	});
	let new = stops
		.into_iter()
		.map(|stop| ExpeditionStop { leg, added, ..stop });
	own.stops.splice(at..at, new);
	let context = view::Context::new(own, scans, position);
	let mut states = context.stops();
	if states.iter().filter(|state| state.is_left).count() > MAX_EXPEDITION_STOPS {
		return Err(fail(FailureKind::Conflict, "expedition_full"));
	}
	let seen = own.stops.iter().filter_map(|stop| stop.address);
	let seen: Vec<_> = seen.filter(|address| context.visited(*address)).collect();
	while own.stops.len() > MAX_EXPEDITION_KEPT_STOPS {
		// First what was left out, then what is over, the oldest first.
		let left_out = states
			.iter()
			.zip(&own.stops)
			.position(|(state, stop)| stop.leg < leg && !state.there && !state.is_done);
		let oldest = left_out.or_else(|| states.iter().position(|state| !state.is_left));
		let oldest = oldest.ok_or_else(|| fail(FailureKind::Conflict, "expedition_full"))?;
		let state = states.remove(oldest);
		let stop = own.stops.remove(oldest);
		let counts = &mut own.legs[stop.leg];
		counts.forgotten_stops += 1;
		if state.is_done {
			counts.forgotten_done += 1;
		} else if !state.there {
			counts.forgotten_left_out += 1;
		}
		forget(own, &stop, &seen);
	}
	Ok(())
}

/// Keeps what is known of the system of a former stop only if the commander was there and
/// there is room for it.
fn forget(own: &mut Expedition, stop: &ExpeditionStop, seen: &[u64]) {
	let Some(address) = stop.address else { return };
	if own.stops.iter().any(|stop| stop.address == Some(address)) {
		return;
	}
	if !seen.contains(&address) || own.others().len() > MAX_EXPEDITION_SYSTEMS {
		own.systems.remove(&address);
	}
}

fn now() -> i64 {
	i64::try_from(crate::now()).unwrap_or(i64::MAX)
}

fn span(part: &ExpeditionPart) -> Span {
	Span {
		started_at: part.started_at,
		after_sequence: part.after_sequence,
		ended: part.ended.map(|end| SpanEnd {
			at: end.at,
			sequence: end.sequence,
		}),
	}
}

/// Whether something at this time belongs to a part of the trip.
fn during(own: &Expedition, at: i64) -> bool {
	own.parts.iter().any(|part| {
		at >= part.started_at - MARGIN_SECONDS && part.ended.is_none_or(|end| at <= end.at)
	})
}

#[cfg(test)]
mod tests;
