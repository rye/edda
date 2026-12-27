//! What there is to do near a tour, from the public reports, without what the commander
//! has already done.
use super::pace::{Pace, Seconds};
use super::plan::Step;
use super::{Done, Find};
use crate::{
	BodyOrder, BodySearch, CatalogState, Found, Near, Place, SystemSearch, find_bodies,
	find_systems,
};
use anyhow::Result;
use serde::{Serialize, Serializer};
use serde_json::Value;
use sqlx::PgConnection;
use std::{collections::BTreeMap, time::Duration};

/// Bodies of one system in a plan. More would hide what matters.
const MOST_TASKS: usize = 6;
/// What a system without a reported number of bodies probably has, for the time.
const USUAL_BODIES: u32 = 8;
/// What such a system counts for, in bodies that nobody has reported.
const UNKNOWN_BODIES: f64 = 3.0;
/// One gap counts for so many bodies at most. More are often a mistake in the reports.
const MOST_BODIES: f64 = 12.0;
/// A first footfall counts for so many bodies, because it takes about as long.
const FOOTFALL: f64 = 8.0;

/// Something to do in a system, and why.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum Task {
	/// Scan and map a planet.
	Map {
		#[serde(flatten)]
		body: TaskBody,
		/// The estimate for a scan and a map if others already did both.
		credits: i64,
		/// A report said that nobody had mapped it.
		maybe_first: bool,
	},
	/// Land and walk on a planet of which a report said that nobody had.
	Land {
		#[serde(flatten)]
		body: TaskBody,
	},
	/// Look for all bodies of a system that lacks some in the public reports.
	Find {
		state: String,
		reported_total: Option<u32>,
		/// Bodies of that total that nobody has reported.
		missing: Option<u32>,
		/// Known only because somebody's route went through.
		route_only: bool,
		reported_at: Option<String>,
		seconds: Seconds,
	},
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TaskBody {
	#[serde(serialize_with = "text")]
	pub body_id: i64,
	pub body: Option<String>,
	pub class: Option<String>,
	pub arrival_ls: Option<f64>,
	pub gravity_g: Option<f64>,
	/// Biological signals, if somebody counted them.
	pub biological: Option<u32>,
	/// When somebody last reported what the task is about.
	pub reported_at: Option<String>,
	pub seconds: Seconds,
}

#[expect(
	clippy::trivially_copy_pass_by_ref,
	reason = "serde passes a reference"
)]
fn text<S: Serializer>(id: &i64, to: S) -> Result<S::Ok, S::Error> {
	to.collect_str(id)
}

impl Task {
	fn worth(&self, find: Find) -> f64 {
		match self {
			#[expect(clippy::cast_precision_loss, reason = "credits of one planet")]
			Self::Map { credits, .. } => *credits as f64,
			Self::Land { .. } if find == Find::Footfalls => 1.0,
			Self::Land { .. } => FOOTFALL,
			Self::Find { missing, .. } => missing.map_or(UNKNOWN_BODIES, |missing| {
				f64::from(missing).min(MOST_BODIES)
			}),
		}
	}

	const fn body(&self) -> Option<&TaskBody> {
		match self {
			Self::Map { body, .. } | Self::Land { body } => Some(body),
			Self::Find { .. } => None,
		}
	}

	pub(super) const fn seconds_mut(&mut self) -> &mut Seconds {
		match self {
			Self::Map { body, .. } | Self::Land { body } => &mut body.seconds,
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

	/// Puts the tasks in order and says what they take.
	fn weigh(&mut self, find: Find, pace: &Pace) {
		let rate = |task: &Task| {
			let time = visit(std::slice::from_ref(task), pace);
			task.worth(find) / time.1.likely.max(1.0)
		};
		self.tasks.sort_by(|a, b| rate(b).total_cmp(&rate(a)));
		self.tasks.truncate(MOST_TASKS);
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
		};
		if place == 0 && there >= 0.0 {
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
	/// Adds what is near a point. What was found before stays as it was.
	pub(super) async fn look(
		&mut self,
		db: &mut PgConnection,
		look: &Look<'_>,
		near: &Near,
		time: Duration,
	) -> Result<()> {
		let mut found: BTreeMap<i64, Spot> = BTreeMap::new();
		let searches = u32::from(look.find.has_systems()) + u32::from(look.find.has_bodies());
		let time = time / searches.max(1);
		if look.find.has_bodies() {
			let rows = find_bodies(db, &look.bodies(), near, time).await?;
			for row in self.rows(rows) {
				look.body(&mut found, &row);
			}
		}
		if look.find.has_systems() {
			let search = SystemSearch {
				catalog: vec![
					CatalogState::Undated,
					CatalogState::NoTotal,
					CatalogState::MissingBodies,
				],
				..SystemSearch::default()
			};
			let rows = find_systems(db, &search, near, time).await?;
			for row in self.rows(rows) {
				look.system(&mut found, &row);
			}
		}
		for (address, mut spot) in found {
			spot.weigh(look.find, look.pace);
			self.found.entry(address).or_insert(spot);
		}
		Ok(())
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

	fn body(&self, found: &mut BTreeMap<i64, Spot>, row: &Value) {
		let Some((spot, body_id)) = spot(found, &row["system"]).zip(row["body_id"].as_i64()) else {
			return;
		};
		let key = (spot.place.address, body_id);
		let claims = &row["claims"];
		let mut body = TaskBody {
			body_id,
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
	}

	fn system(&self, found: &mut BTreeMap<i64, Spot>, row: &Value) {
		// The inhabited ones are known well enough, whatever their reports lack.
		if row["population"].as_i64().is_some_and(|people| people > 0) {
			return;
		}
		let Some(spot) = spot(found, row) else {
			return;
		};
		if self.done.systems.contains(&spot.place.address) {
			return;
		}
		let catalog = &row["catalog"];
		spot.tasks.push(Task::Find {
			state: string(&catalog["state"]).unwrap_or_default(),
			reported_total: number(&catalog["reported_total"]),
			missing: number(&catalog["gap"]),
			route_only: catalog["route_only"] == true,
			reported_at: string(&row["updated_at"]),
			seconds: Seconds::default(),
		});
	}
}

pub(super) fn string(value: &Value) -> Option<String> {
	value.as_str().map(str::to_owned)
}

fn number(value: &Value) -> Option<u32> {
	value.as_u64().and_then(|number| number.try_into().ok())
}

fn biological(row: &Value) -> Option<u32> {
	let signals = row["signals"].as_array()?;
	let own = signals.iter().find(|one| one["name"] == "biological")?;
	number(&own["count"])
}

pub(super) fn place(system: &Value) -> Option<Place> {
	let at = |axis: usize| system["position_ly"][axis].as_f64();
	Some(Place {
		address: system["address"].as_str()?.parse().ok()?,
		position_ly: [at(0)?, at(1)?, at(2)?],
	})
}

fn spot<'a>(found: &'a mut BTreeMap<i64, Spot>, system: &Value) -> Option<&'a mut Spot> {
	let place = place(system)?;
	let spot = found.entry(place.address);
	Some(spot.or_insert_with(|| Spot::bare(place, string(&system["name"]))))
}
