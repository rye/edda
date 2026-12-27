//! Expeditions that a commander follows: when they started, what the public catalog
//! had then, and what became of each stop.
//!
//! What the commander did is read from the journal each time and never stored. The
//! file beside the captured routes keeps only the plan and the checks of the
//! catalog, which nothing can repeat later. All of it is private: it is never
//! written to the catalog, and a log line names no system.
mod attribution;
mod evidence;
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
use edd_commander::{Commander, body_scans::MARGIN_SECONDS};
use edd_journal_protocol::expeditions::{
	EXPEDITIONS_FILE, Expedition, ExpeditionEnd, ExpeditionPart, ExpeditionStop, Expeditions,
	MAX_EXPEDITION_PARTS, MAX_EXPEDITION_STOPS, MAX_EXPEDITIONS, MAX_EXPEDITIONS_BYTES, StopKind,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
};
use worker::Worker;

/// The largest plan: 64 stops with their names and notes.
const BODY_BYTES: usize = 128 * 1024;

/// The expeditions of one commander.
#[derive(Clone)]
pub(crate) struct Own {
	files: Files,
	app: App,
	/// None without a galaxy database. Then nothing can be compared.
	worker: Option<Worker>,
}

/// Where they are kept, under the lock of all writers of the companion files.
#[derive(Clone)]
pub(crate) struct Files {
	pub(crate) root: Arc<PathBuf>,
	pub(crate) collector: Arc<String>,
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

	fn view(
		&self,
		mut kept: Expeditions,
		plots: &[reconnaissance::Plot],
		chosen: Option<&str>,
		commander: &Commander,
		position: Position,
	) -> Result<Value, Failure> {
		let index = match chosen {
			Some(id) => Some(
				kept.expeditions
					.iter()
					.position(|own| own.id == id)
					.ok_or_else(|| fail(FailureKind::NotFound, "expedition_not_found"))?,
			),
			None => kept.expeditions.iter().position(Expedition::is_active),
		};
		if let Some(index) = index {
			// What was captured since it was last saved.
			evidence::plotted(&mut kept.expeditions[index], plots);
		}
		Ok(view::view(
			&kept,
			index,
			commander.body_scans(),
			position,
			self.worker.is_some(),
		))
	}
}

type Shared = (Own, Credential);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
	/// Without one it is the trip that goes on, if there is one.
	expedition: Option<String>,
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

async fn show(
	State((own, reader)): State<Shared>,
	headers: HeaderMap,
	query: Result<Query<Choice>, QueryRejection>,
) -> Result<Json<Value>, HttpError> {
	authorize(&reader, &headers)?;
	let choice = query
		.ok()
		.map(|Query(choice)| choice)
		.filter(|choice| choice.expedition.as_ref().is_none_or(|id| id.len() <= 64))
		.ok_or_else(|| fail(FailureKind::Invalid, "invalid_expedition_query"))?;
	let (answer, is_old) = own
		.read(move |own, commander, position| {
			let (kept, plots) = own.stored(|files| Ok((files.load()?, files.plots()?)))?;
			let is_old = worker::is_old(&kept, now());
			let chosen = choice.expedition.as_deref();
			let answer = own.view(kept, &plots, chosen, commander, position)?;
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
}

/// What a client sends. An enum with the action as its tag could not read numbers,
/// because the build keeps them exact.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
	action: Kind,
	/// To start with.
	stops: Option<Vec<NewStop>>,
	/// The trip that any other action is about.
	expedition: Option<String>,
	/// The place in the order of a stop to skip, or not to skip.
	stop: Option<usize>,
	skipped: Option<bool>,
}

impl Change {
	/// None if a part is missing, invalid or not of this action.
	fn read(self) -> Option<Step> {
		let action = match (self.action, self.stop, self.skipped) {
			(Kind::Start, None, None) if self.expedition.is_none() => {
				let stops = self.stops?;
				if !(1..=MAX_EXPEDITION_STOPS).contains(&stops.len()) {
					return None;
				}
				let stops: Option<_> = stops.into_iter().map(NewStop::read).collect();
				return stops.map(Step::Start);
			}
			(Kind::Finish, None, None) => Action::Finish,
			(Kind::Resume, None, None) => Action::Resume,
			(Kind::Delete, None, None) => Action::Delete,
			(Kind::Skip, Some(stop), Some(skipped)) => Action::Skip { stop, skipped },
			_ => return None,
		};
		if self.stops.is_some() {
			return None;
		}
		self.expedition.map(|id| Step::Alter(id, action))
	}
}

/// A change whose parts are checked.
enum Step {
	Start(Vec<ExpeditionStop>),
	/// Of the trip with this ID.
	Alter(String, Action),
}

#[derive(Clone, Copy)]
enum Action {
	Finish,
	Resume,
	Delete,
	Skip { stop: usize, skipped: bool },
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
	let step = serde_json::from_slice(&body)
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
				let chosen = match step {
					Step::Start(stops) => start(&mut kept, stops, &plots, now, position),
					Step::Alter(id, action) => alter(&mut kept, id, action, now, position),
				};
				if chosen.is_ok() {
					files.save(&mut kept)?;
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
	stops: Vec<ExpeditionStop>,
	plots: &[reconnaissance::Plot],
	now: i64,
	position: Position,
) -> Result<Option<String>, Failure> {
	if kept.expeditions.iter().any(Expedition::is_active) {
		return Err(fail(FailureKind::Conflict, "expedition_active"));
	}
	let id = uuid::Uuid::new_v4().to_string();
	let mut own = Expedition {
		id: id.clone(),
		parts: vec![ExpeditionPart {
			started_at: now,
			after_sequence: position.received_through,
			ended: None,
		}],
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
		Action::Skip { stop, skipped } => {
			let stop = own
				.stops
				.get_mut(stop)
				.ok_or_else(|| fail(FailureKind::Invalid, "invalid_expedition_change"))?;
			stop.skipped = skipped;
		}
	}
	Ok(Some(id))
}

fn now() -> i64 {
	i64::try_from(crate::now()).unwrap_or(i64::MAX)
}

/// Whether something at this time belongs to a part of the trip.
fn during(own: &Expedition, at: i64) -> bool {
	own.parts.iter().any(|part| {
		at >= part.started_at - MARGIN_SECONDS && part.ended.is_none_or(|end| at <= end.at)
	})
}

#[cfg(test)]
mod tests;
