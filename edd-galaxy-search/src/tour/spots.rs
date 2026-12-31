//! What there is to do near a tour, from the public reports, without what the commander
//! has already done.
use super::pace::{Pace, Seconds};
use super::plan::Step;
use super::sights::{self, Section, Sight};
use super::{Done, Find, firsts};
use crate::{
	BodyOrder, BodySearch, CatalogState, Found, Near, Place, SystemSearch, find_bodies,
	find_systems,
};
use anyhow::Result;
use serde::{Serialize, Serializer};
use serde_json::Value;
use sqlx::PgConnection;
use std::{
	collections::BTreeMap,
	mem::{Discriminant, discriminant},
	time::Duration,
};

/// Bodies of one system in a plan. More would hide what matters.
const MOST_TASKS: usize = 6;
/// Different sights of one system.
const MOST_SIGHTS: usize = 3;
/// What a system without a reported number of bodies probably has, for the time.
const USUAL_BODIES: u32 = 8;
/// What a chance to be the first is worth. A star without any scan is the best one. If
/// only a number or a few bodies are missing, somebody was there and reported the rest.
const UNSCANNED: f64 = 10.0;
/// More, because no report from there has a date. It is known from routes only, or so.
const UNDATED: f64 = 12.0;
const NO_TOTAL: f64 = 3.0;
const MISSING_BODY: f64 = 1.0 / 3.0;
/// One gap counts for so many bodies at most. More are often a mistake in the reports.
const MOST_BODIES: f64 = 12.0;
const FOOTFALL: f64 = 8.0;

/// Something to do in a system, and why.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum Task {
	/// Scan and map a planet.
	Map {
		/// The planet. In JSON its fields are beside the others.
		#[serde(flatten)]
		body: TaskBody,
		/// The estimate for a scan and a map if others already did both.
		credits: i64,
		/// A report said that nobody had mapped it.
		maybe_first: bool,
	},
	/// Land and walk on a planet of which a report said that nobody had.
	Land {
		/// The planet. In JSON its fields are beside the others.
		#[serde(flatten)]
		body: TaskBody,
	},
	/// Look for all bodies of a system that lacks some in the public reports.
	Find {
		/// What the public reports lack.
		state: Gap,
		/// How many bodies somebody counted there. Null if nobody reported it.
		reported_total: Option<u32>,
		/// Bodies of that total that nobody has reported.
		missing: Option<u32>,
		/// Known only because somebody's route went through.
		route_only: bool,
		/// When somebody last reported anything from there. Null without such a report.
		reported_at: Option<String>,
		/// The time for a discovery scan and to find every body.
		seconds: Seconds,
	},
	/// Fly there and look.
	See {
		/// What there is to see.
		sight: Sight,
		/// The body. Without a `body_id` it is the arrival star.
		#[serde(flatten)]
		body: TaskBody,
		/// Whether ships can land there. Null if nobody knows.
		landable: Option<bool>,
		/// How far the rings reach, in radii of the planet.
		ring_radii: Option<f64>,
		/// The name of the other planet of a close pair.
		companion: Option<String>,
		/// Kilometers between the centers of the two.
		companion_km: Option<f64>,
		/// The estimate for a scan and a map. It doesn't decide anything.
		credits: Option<i64>,
	},
}

/// What a system lacks in the public reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gap {
	/// No body is known, and nobody reported how many there are.
	Unscanned,
	/// Some bodies are known, but nobody reported how many there are. In
	/// [`CatalogState::NoTotal`] there can also be none.
	NoTotal,
	/// Fewer bodies are known than somebody counted.
	MissingBodies,
}

/// The body that a task is about. What nobody reported is null.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TaskBody {
	/// The number that the game gives the body within its system. Null for the arrival star.
	/// In JSON it is a decimal string here, and not a number as in other answers.
	#[serde(serialize_with = "text")]
	pub body_id: Option<i64>,
	/// The name of the body.
	pub body: Option<String>,
	/// The class of the body, for example `water_world`.
	pub class: Option<String>,
	/// Light-seconds from the arrival star.
	pub arrival_ls: Option<f64>,
	/// The surface gravity in g, where Earth has 1.
	pub gravity_g: Option<f64>,
	/// Biological signals, if somebody counted them.
	pub biological: Option<u32>,
	/// When somebody last reported what the task is about.
	pub reported_at: Option<String>,
	/// The time for the task, with the flight there from the task before it. The first
	/// task also has the time for the discovery scan.
	pub seconds: Seconds,
}

#[expect(
	clippy::ref_option,
	reason = "serde passes a reference to the whole field"
)]
fn text<S: Serializer>(id: &Option<i64>, to: S) -> Result<S::Ok, S::Error> {
	match id {
		Some(id) => to.collect_str(id),
		None => to.serialize_none(),
	}
}

impl Task {
	fn worth(&self, find: Find) -> f64 {
		match self {
			#[expect(clippy::cast_precision_loss, reason = "credits of one planet")]
			Self::Map { credits, .. } => *credits as f64,
			Self::Land { .. } if find == Find::Footfalls => 1.0,
			Self::Land { .. } => FOOTFALL,
			Self::Find {
				state,
				missing,
				reported_at,
				..
			} => match state {
				Gap::Unscanned if reported_at.is_none() => UNDATED,
				Gap::Unscanned => UNSCANNED,
				Gap::NoTotal => NO_TOTAL,
				Gap::MissingBodies => {
					f64::from(missing.unwrap_or(0)).min(MOST_BODIES) * MISSING_BODY
				}
			},
			Self::See { sight, body, .. } => sights::worth(*sight, body.biological),
		}
	}

	const fn body(&self) -> Option<&TaskBody> {
		match self {
			Self::Map { body, .. } | Self::Land { body } | Self::See { body, .. } => Some(body),
			Self::Find { .. } => None,
		}
	}

	/// The same for the same thing to do in a system.
	fn key(&self) -> (Discriminant<Self>, Option<i64>) {
		let body = self.body().and_then(|body| body.body_id);
		(discriminant(self), body)
	}

	pub(super) const fn seconds_mut(&mut self) -> &mut Seconds {
		match self {
			Self::Map { body, .. } | Self::Land { body } | Self::See { body, .. } => {
				&mut body.seconds
			}
			Self::Find { seconds, .. } => seconds,
		}
	}
}

/// A system with something to do.
#[derive(Clone, Debug)]
pub(super) struct Spot {
	pub place: Place,
	pub name: Option<String>,
	/// The best first.
	pub tasks: Vec<Task>,
	/// What the first so many of them take and bring.
	pub times: Vec<Seconds>,
	pub worth: Vec<f64>,
}

impl Spot {
	pub(super) fn bare(place: Place, name: Option<String>) -> Self {
		Self {
			place,
			name,
			tasks: Vec::new(),
			times: vec![Seconds::default()],
			worth: vec![0.0],
		}
	}

	pub(super) fn steps(&self) -> Vec<Step> {
		let steps = self.times.iter().zip(&self.worth);
		steps
			.map(|(time, worth)| Step {
				seconds: time.likely,
				worth: *worth,
			})
			.collect()
	}

	/// The most worthwhile kind of sight here.
	pub(super) fn sight(&self) -> Option<Sight> {
		self.tasks.iter().find_map(|task| match task {
			Task::See { sight, .. } => Some(*sight),
			_ => None,
		})
	}

	/// Adds a sight. One of each kind is enough, the best one.
	fn see(&mut self, task: Task) {
		let kind = |task: &Task| match task {
			Task::See { sight, .. } => Some(*sight),
			_ => None,
		};
		let worth = |task: &Task| task.worth(Find::Sights);
		let same = self.tasks.iter().position(|own| kind(own) == kind(&task));
		match same {
			Some(own) if worth(&self.tasks[own]) >= worth(&task) => {}
			Some(own) => self.tasks[own] = task,
			None => self.tasks.push(task),
		}
	}

	/// Puts the tasks in order and says what they take.
	fn weigh(&mut self, find: Find, pace: &Pace) {
		let rate = |task: &Task| {
			let time = visit(std::slice::from_ref(task), pace);
			task.worth(find) / time.1.likely.max(1.0)
		};
		if find == Find::Sights {
			// The best one says what kind of a stop it is.
			self.tasks
				.sort_by(|a, b| b.worth(find).total_cmp(&a.worth(find)));
			self.tasks.truncate(MOST_SIGHTS);
		} else {
			self.tasks.sort_by(|a, b| rate(b).total_cmp(&rate(a)));
			self.tasks.truncate(MOST_TASKS);
		}
		self.times.truncate(1);
		self.worth.truncate(1);
		let mut worth = 0.0;
		for count in 1..=self.tasks.len() {
			worth += self.tasks[count - 1].worth(find);
			self.worth.push(worth);
			self.times.push(visit(&self.tasks[..count], pace).1);
		}
	}

	/// The tasks of a stop in the order in which to do them, each with its time.
	pub(super) fn tasks(&self, count: usize, pace: &Pace) -> Vec<Task> {
		visit(&self.tasks[..count], pace).0
	}
}

/// The tasks from the nearest to the farthest, with the time that each adds.
fn visit(tasks: &[Task], pace: &Pace) -> (Vec<Task>, Seconds) {
	let mut tasks = tasks.to_vec();
	let distance = |task: &Task| {
		let body = task.body();
		// Nothing is known of the way, so it is as for a planet in the middle.
		body.map_or(-1.0, |body| body.arrival_ls.unwrap_or(1000.0))
	};
	tasks.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
	let mut total = Seconds::default();
	let mut at = 0.0;
	for (place, task) in tasks.iter_mut().enumerate() {
		let there = distance(task);
		let mut time = match task {
			Task::Find { reported_total, .. } => {
				pace.find_all(reported_total.unwrap_or(USUAL_BODIES))
			}
			Task::Map { .. } => pace.cruise(there - at) + pace.probe(),
			Task::Land { .. } => pace.cruise(there - at) + pace.land.value,
			// The arrival star is there already.
			Task::See { .. } if there <= 0.0 => Pace::look(),
			Task::See { .. } => pace.cruise(there - at) + Pace::look(),
		};
		if place == 0 && there > 0.0 {
			time += Pace::find_one();
		}
		at = there.max(at);
		*task.seconds_mut() = time;
		total += time;
	}
	(tasks, total)
}

/// What to look for near a point.
pub(super) struct Look<'a> {
	pub find: Find,
	pub max_arrival_ls: f32,
	pub done: &'a Done,
	pub pace: &'a Pace,
}

/// The systems with something to do, by address, and whether nothing was left out
/// because of the time.
#[derive(Default)]
pub(super) struct Spots {
	pub found: BTreeMap<i64, Spot>,
	pub is_cut_short: bool,
}

impl Spots {
	/// Adds bodies near a point. What was found before stays as it was.
	pub(super) async fn look_for_bodies(
		&mut self,
		db: &mut PgConnection,
		look: &Look<'_>,
		near: &Near,
		time: Duration,
	) -> Result<()> {
		let mut found = BTreeMap::new();
		let rows = find_bodies(
			db,
			&crate::ResolvedBodySearch::include_all(&look.bodies())?,
			near,
			time,
		)
		.await?;
		for row in self.rows(rows) {
			look.body(&mut found, &row)?;
		}
		self.add(found, look);
		Ok(())
	}

	/// Adds systems near a point that nobody has scanned, and returns how many there are.
	pub(super) async fn look_for_unscanned(
		&mut self,
		db: &mut PgConnection,
		look: &Look<'_>,
		near: &Near,
		time: Duration,
	) -> Result<usize> {
		let mut found = BTreeMap::new();
		let rows = firsts::find(db, near, time).await?;
		self.is_cut_short |= rows.is_none();
		for row in rows.unwrap_or_default() {
			look.system(&mut found, &row)?;
		}
		let count = found.values().filter(|spot| !spot.tasks.is_empty()).count();
		self.add(found, look);
		Ok(count)
	}

	/// Adds systems near a point that somebody scanned, but not all of them. Not those
	/// without any scan: near inhabited space these are locked or made up.
	pub(super) async fn look_for_missing(
		&mut self,
		db: &mut PgConnection,
		look: &Look<'_>,
		near: &Near,
		time: Duration,
	) -> Result<()> {
		let mut found = BTreeMap::new();
		let search = SystemSearch {
			catalog: vec![CatalogState::NoTotal, CatalogState::MissingBodies],
			..SystemSearch::default()
		};
		let rows = find_systems(db, &search, near, time).await?;
		for row in self.rows(rows) {
			if row["catalog"]["cataloged"] != 0 {
				look.system(&mut found, &row)?;
			}
		}
		self.add(found, look);
		Ok(())
	}

	/// Adds sights of one kind along a part of the way.
	pub(super) async fn look_for_sights(
		&mut self,
		db: &mut PgConnection,
		look: &Look<'_>,
		(kind, section, widest): (sights::Kind, &Section, f64),
		time: Duration,
	) -> Result<()> {
		let rows = sights::find(db, kind, section, widest, look.max_arrival_ls, time).await?;
		self.is_cut_short |= rows.is_none();
		for row in rows.unwrap_or_default() {
			let Some(task) = sights::task(&row) else {
				continue;
			};
			let Some(spot) = spot(&mut self.found, &row["system"])? else {
				continue;
			};
			let address = spot.place.address.to_i64();
			let is_done = match task.body().and_then(|body| body.body_id) {
				Some(id) => look.done.bodies.contains(&(address, id)),
				None => look.done.systems.contains(&address),
			};
			if !is_done {
				spot.see(task);
			}
			spot.weigh(look.find, look.pace);
		}
		Ok(())
	}

	fn add(&mut self, found: BTreeMap<i64, Spot>, look: &Look<'_>) {
		for (address, mut spot) in found {
			if let Some(known) = self.found.remove(&address) {
				let tasks = known.tasks.into_iter();
				let is_new = |task: &Task| spot.tasks.iter().all(|own| own.key() != task.key());
				let more: Vec<_> = tasks.filter(is_new).collect();
				spot.tasks.extend(more);
			}
			spot.weigh(look.find, look.pace);
			self.found.insert(address, spot);
		}
	}

	fn rows(&mut self, found: Found) -> Vec<Value> {
		self.is_cut_short |= !found.search_complete;
		found.rows
	}
}

impl Look<'_> {
	fn bodies(&self) -> BodySearch {
		let search = BodySearch {
			max_arrival_ls: Some(self.max_arrival_ls),
			..BodySearch::default()
		};
		if self.find == Find::Credits {
			BodySearch {
				min_value_cr: Some(0),
				order: BodyOrder::Value,
				..search
			}
		} else {
			BodySearch {
				no_footfall: true,
				..search
			}
		}
	}

	fn body(&self, found: &mut BTreeMap<i64, Spot>, row: &Value) -> Result<()> {
		let Some((spot, body_id)) = spot(found, &row["system"])?.zip(row["body_id"].as_i64())
		else {
			return Ok(());
		};
		let key = (spot.place.address.to_i64(), body_id);
		let claims = &row["claims"];
		let mut body = TaskBody {
			body_id: Some(body_id),
			body: string(&row["name"]),
			class: string(&row["class"]),
			arrival_ls: row["arrival_ls"].as_f64(),
			gravity_g: row["gravity_g"].as_f64(),
			biological: biological(row),
			reported_at: string(&claims["observed_at"]),
			seconds: Seconds::default(),
		};
		if self.find == Find::Credits {
			let credits = row["value_cr"].as_i64();
			if let Some(credits) = credits.filter(|_| !self.done.bodies.contains(&key)) {
				let maybe_first = claims["mapped"] == false;
				if !maybe_first {
					body.reported_at = string(&row["scanned_at"]);
				}
				spot.tasks.push(Task::Map {
					body,
					credits,
					maybe_first,
				});
			}
		} else if !self.done.walked.contains(&key) {
			spot.tasks.push(Task::Land { body });
		}
		Ok(())
	}

	fn system(&self, found: &mut BTreeMap<i64, Spot>, row: &Value) -> Result<()> {
		// The inhabited ones are known well enough, whatever their reports lack.
		if row["population"].as_i64().is_some_and(|people| people > 0) {
			return Ok(());
		}
		let Some(spot) = spot(found, row)? else {
			return Ok(());
		};
		if self.done.systems.contains(&spot.place.address.to_i64()) {
			return Ok(());
		}
		let catalog = &row["catalog"];
		let missing = number(&catalog["gap"]);
		let state = match number(&catalog["cataloged"]) {
			_ if missing.is_some() => Gap::MissingBodies,
			Some(0) | None => Gap::Unscanned,
			Some(_) => Gap::NoTotal,
		};
		spot.tasks.push(Task::Find {
			state,
			reported_total: number(&catalog["reported_total"]),
			missing,
			route_only: catalog["route_only"] == true,
			reported_at: string(&row["updated_at"]),
			seconds: Seconds::default(),
		});
		Ok(())
	}
}

pub(super) fn string(value: &Value) -> Option<String> {
	value.as_str().map(str::to_owned)
}

pub(super) fn number(value: &Value) -> Option<u32> {
	value.as_u64().and_then(|number| number.try_into().ok())
}

fn biological(row: &Value) -> Option<u32> {
	let signals = row["signals"].as_array()?;
	let own = signals.iter().find(|one| one["name"] == "biological")?;
	number(&own["count"])
}

fn spot<'a>(found: &'a mut BTreeMap<i64, Spot>, system: &Value) -> Result<Option<&'a mut Spot>> {
	if system.is_null() {
		return Ok(None);
	}
	let place = Place::of_row(system)?;
	let spot = found.entry(place.address.to_i64());
	Ok(Some(spot.or_insert_with(|| {
		Spot::bare(place, string(&system["name"]))
	})))
}
