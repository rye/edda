//! The only place that asks the route plotter, and what a tour makes of its answers.
//!
//! No route within the range is something else than a search that stopped early. The first
//! one rules a way out. After the second one the way may well be there, so the tour goes on
//! with an estimate and says so.
use crate::{Place, Route, RouteRules, RouteStatus, RouteStop, count_jumps, plot_legs};
use anyhow::Result;
use sqlx::PgConnection;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Way {
	/// There is a route with so many jumps.
	Jumps(f64),
	/// Not through reported systems with this range.
	None,
	/// The search stopped before it knew.
	Unknown,
}

impl Way {
	fn new(status: RouteStatus, jumps: Option<f64>) -> Self {
		match (jumps, status) {
			(Some(jumps), _) => Self::Jumps(jumps),
			(None, RouteStatus::OutOfTime | RouteStatus::ReadLimit) => Self::Unknown,
			(None, RouteStatus::Found | RouteStatus::NotFoundInCorridor) => Self::None,
		}
	}
}

/// A plotted leg of a tour.
#[derive(Clone)]
pub(super) struct Leg {
	pub way: Way,
	/// The stops after the first one. Empty without a route.
	pub stops: Vec<RouteStop>,
}

/// Counts the jumps between each two places.
pub(super) async fn count(
	db: &mut PgConnection,
	places: &[Place],
	rules: &RouteRules,
	time: Duration,
) -> Result<Vec<Vec<Way>>> {
	let table = count_jumps(db, places, rules, time).await?;
	let way = |jumps: Option<u16>| Way::new(table.status, jumps.map(f64::from));
	let rows = table.jumps.into_iter();
	Ok(rows.map(|row| row.into_iter().map(way).collect()).collect())
}

/// Plots the legs from place to place, up to the first one without a route.
pub(super) async fn plot(
	db: &mut PgConnection,
	places: &[Place],
	rules: &RouteRules,
	time: Duration,
) -> Result<Vec<Leg>> {
	let plotted = plot_legs(db, places, rules, time).await?;
	let legs = plotted.legs.into_iter().map(|route| match route {
		Route::Found(found) => {
			#[expect(clippy::cast_precision_loss, reason = "a few hundred jumps")]
			let jumps = found.itinerary.jumps() as f64;
			Leg {
				way: Way::Jumps(jumps),
				stops: found.itinerary.into_stops().into_iter().skip(1).collect(),
			}
		}
		Route::NotFoundInCorridor(_) => Leg {
			way: Way::None,
			stops: vec![],
		},
		Route::OutOfTime(_) | Route::ReadLimit(_) => Leg {
			way: Way::Unknown,
			stops: vec![],
		},
	});
	Ok(legs.collect())
}
