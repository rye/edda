//! Which systems of a plotted route were missing from the public catalog before it
//! was plotted. It reads only what [`super::baselines`] kept, and never the catalog
//! of today, which can have the systems from the route itself.
use super::{FileRoute, Route, baselines, coverage, current, timeline};
use crate::read_models::Position;
use chrono::{DateTime, SecondsFormat, Utc};
use edd_commander::route_journal::RouteJournal;
use edd_journal_protocol::expeditions::BeforePlot;
use edd_journal_protocol::route_history::{
	CheckedSystem, KnownSystem, RouteBaseline, RouteBaselines, RouteCheck, RouteSnapshotHistory,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

const CAVEAT: &str = "Plotting proves that a system exists, with its address, position and star class. It takes a visit to learn its bodies. This compares with the public catalog only: people explore without sending reports, so a system that was missing can have been visited, and none of this promises credit for a first discovery.";

/// What the client asks for. Without `route_id` it is the current route.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Query {
	route_id: Option<String>,
	/// Another route to compare with.
	compare_to: Option<String>,
	offset: Option<usize>,
	limit: Option<usize>,
}

impl Query {
	pub(crate) fn valid(&self) -> bool {
		let page = super::Page {
			offset: self.offset,
			limit: self.limit,
		};
		page.valid()
			&& [&self.route_id, &self.compare_to]
				.into_iter()
				.flatten()
				.all(|id| (1..=160).contains(&id.len()))
			&& (self.compare_to.is_none() || self.compare_to != self.route_id)
	}
}

/// What there is to classify the systems with.
pub(crate) enum Evidence {
	/// The API has no galaxy database, so nothing is ever looked up.
	NotConfigured,
	Unreadable,
	Stored(RouteBaselines),
}

impl From<Option<RouteBaselines>> for Evidence {
	fn from(stored: Option<RouteBaselines>) -> Self {
		stored.map_or(Self::Unreadable, Self::Stored)
	}
}

/// What the catalog had about a system before the route was plotted.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Class {
	NotInCatalog,
	/// Nothing but plotted routes named it.
	RouteOnly,
	/// Somebody reported from there, and bodies or their number were missing.
	SurveyIncomplete,
	/// As many stars, planets and moons were cataloged as somebody had counted.
	CountMatches,
	/// None of the others is proved. [`Doubt`] says why.
	Uncertain,
}

impl Class {
	const ALL: [Self; 5] = [
		Self::NotInCatalog,
		Self::RouteOnly,
		Self::SurveyIncomplete,
		Self::CountMatches,
		Self::Uncertain,
	];
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Doubt {
	/// The catalog was not read for this system.
	NotChecked,
	/// It was missing from a catalog that was not known to be complete.
	CatalogIncomplete,
	/// The catalog had it, and nothing proves that it did before the plot. The
	/// public report of this very route can have added it.
	MayHaveComeFromPlot,
	/// The catalog had it before, and got a report between the plot and the check.
	ReportedSincePlot,
	/// It has facts without a time, such as a carrier that may have moved on.
	UndatedFacts,
}

type Verdict = (Class, Option<Doubt>);

fn classify(plotted_at: i64, check: &RouteCheck, system: &CheckedSystem) -> Verdict {
	let doubt = |doubt| (Class::Uncertain, Some(doubt));
	let by_plot = |at: Option<i64>| at.is_some_and(|at| at <= plotted_at);
	let Some(known) = &system.known else {
		// The catalog drops no system. So what a check after the plot does not find
		// was not there before either.
		return if check.at >= plotted_at && by_plot(check.dump_loaded_at) {
			(Class::NotInCatalog, None)
		} else {
			doubt(Doubt::CatalogIncomplete)
		};
	};
	// A report can be imported long after its observation time. Only a mark or
	// an earlier check establishes that the catalog had the system by the plot.
	if !known.stored_before_plot {
		if by_plot(known.oldest_report_at) && known.updated_at.is_some_and(|at| at > plotted_at) {
			return doubt(Doubt::ReportedSincePlot);
		}
		return doubt(Doubt::MayHaveComeFromPlot);
	}
	if known.updated_at.is_none() {
		return if known.route_only {
			(Class::RouteOnly, None)
		} else {
			doubt(Doubt::UndatedFacts)
		};
	}
	if !by_plot(known.updated_at) {
		return doubt(Doubt::ReportedSincePlot);
	}
	if known.state == "count_matches" {
		(Class::CountMatches, None)
	} else {
		(Class::SurveyIncomplete, None)
	}
}

fn time(at: i64) -> Option<String> {
	Some(DateTime::<Utc>::from_timestamp(at, 0)?.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// A captured route, with what the catalog had about its systems before it.
pub(crate) struct Plot {
	pub(crate) plotted_at: i64,
	/// In the order of the route, which starts where the commander was. None if the
	/// catalog was not read for the system.
	pub(crate) systems: Vec<(u64, Option<BeforePlot>)>,
}

/// Every retained route, the oldest first.
pub(crate) fn plots(history: &RouteSnapshotHistory, stored: &RouteBaselines) -> Vec<Plot> {
	let text = |value: Value| value.as_str().unwrap_or_default().to_owned();
	let plot = |route: &FileRoute<'_>| {
		let baseline = baselines::find(stored, &route.id());
		let before = |address: u64| {
			let baseline = baseline?;
			let system = baseline.systems.get(&address)?;
			let check = baseline.checks.get(system.check)?;
			let (class, doubt) = classify(baseline.plotted_at, check, system);
			Some(BeforePlot {
				plotted_at: baseline.plotted_at,
				class: text(json!(class)),
				uncertain_because: doubt.map(|doubt| text(json!(doubt))),
			})
		};
		let addresses = route
			.waypoints
			.iter()
			.filter_map(|waypoint| waypoint.system_address.parse().ok());
		Plot {
			plotted_at: baselines::plotted_at(route),
			systems: addresses
				.map(|address| (address, before(address)))
				.collect(),
		}
	};
	let mut plots: Vec<_> = history
		.observations
		.iter()
		.filter_map(FileRoute::parse)
		.filter(|route| !route.waypoints.is_empty())
		.map(|route| plot(&route))
		.collect();
	plots.sort_by_key(|plot| plot.plotted_at);
	plots
}

/// A route with what is known about its systems.
struct Seen<'a> {
	route: &'a Route<'a>,
	file: &'a FileRoute<'a>,
	baseline: Option<&'a RouteBaseline>,
	verdicts: Vec<Verdict>,
}

impl<'a> Seen<'a> {
	fn new(route: &'a Route<'a>, evidence: &'a Evidence) -> Option<Self> {
		let file = route.file.as_ref()?;
		let baseline = match evidence {
			Evidence::Stored(stored) => baselines::find(stored, &file.id()),
			Evidence::NotConfigured | Evidence::Unreadable => None,
		};
		let mut seen = Self {
			route,
			file,
			baseline,
			verdicts: Vec::new(),
		};
		seen.verdicts = file
			.waypoints
			.iter()
			.map(|waypoint| {
				seen.lookup(&waypoint.system_address).map_or(
					(Class::Uncertain, Some(Doubt::NotChecked)),
					|(plotted_at, check, system)| classify(plotted_at, check, system),
				)
			})
			.collect();
		Some(seen)
	}

	fn lookup(&self, address: &str) -> Option<(i64, &'a RouteCheck, &'a CheckedSystem)> {
		let baseline = self.baseline?;
		let system = baseline.systems.get(&address.parse().ok()?)?;
		Some((
			baseline.plotted_at,
			baseline.checks.get(system.check)?,
			system,
		))
	}

	fn addresses(&self) -> HashSet<&'a str> {
		let waypoints = self.file.waypoints.iter();
		waypoints
			.map(|waypoint| waypoint.system_address.as_str())
			.collect()
	}

	/// How the systems were compared, and with what.
	fn comparison(&self, evidence: &Evidence) -> Value {
		let addresses = self.addresses();
		let storable = addresses
			.iter()
			.filter(|address| baselines::storable(address).is_some())
			.count();
		let checked = self.baseline.map_or(0, |baseline| baseline.systems.len());
		let status = match evidence {
			Evidence::NotConfigured => "not_configured",
			Evidence::Unreadable => "unreadable",
			Evidence::Stored(_) if checked >= storable && self.baseline.is_some() => "complete",
			Evidence::Stored(_) if checked > 0 => "partial",
			Evidence::Stored(stored)
				if stored
					.evicted_through
					.is_some_and(|until| baselines::plotted_at(self.file) <= until) =>
			{
				"not_retained"
			}
			Evidence::Stored(_) => "pending",
		};
		let checks = self
			.baseline
			.map_or(&[][..], |baseline| baseline.checks.as_slice());
		let first = checks.iter().min_by_key(|check| check.at);
		json!({
			"status": status,
			"checked_systems": checked,
			"first_checked_at": first.and_then(|check| time(check.at)),
			"last_checked_at": checks.iter().map(|check| check.at).max().and_then(time),
			"catalog": first.map(|check| json!({
				"dump_loaded_at": check.dump_loaded_at.and_then(time),
				"last_merged_at": check.merged_at.and_then(time),
			})),
		})
	}

	/// Jumps and unique systems. The first waypoint is where the commander is when
	/// plotting, so it is a system of the route and no jump.
	fn summary(&self) -> Value {
		let mut classes: BTreeMap<_, _> = Class::ALL.map(|class| (class, Count::default())).into();
		let mut doubts: BTreeMap<Doubt, Count> = BTreeMap::new();
		let mut absent_earlier = Count::default();
		let mut systems = HashSet::new();
		for (index, waypoint) in self.file.waypoints.iter().enumerate() {
			let (class, doubt) = self.verdicts[index];
			let is_new = systems.insert(waypoint.system_address.as_str());
			let count = |count: &mut Count| {
				count.jumps += usize::from(index > 0);
				count.systems += usize::from(is_new);
			};
			count(classes.entry(class).or_default());
			if let Some(doubt) = doubt {
				count(doubts.entry(doubt).or_default());
			}
			let was_absent = self
				.lookup(&waypoint.system_address)
				.is_some_and(|(_, _, system)| system.absent_at.is_some());
			if was_absent && class != Class::NotInCatalog {
				count(&mut absent_earlier);
			}
		}
		json!({
			"jumps": self.file.waypoints.len().saturating_sub(1),
			"systems": systems.len(),
			"classes": keyed(&classes),
			"uncertain_because": keyed(&doubts),
			"absent_at_earlier_check": absent_earlier,
		})
	}

	fn waypoint(&self, index: usize, other: Option<&HashSet<&str>>) -> Value {
		let waypoint = &self.file.waypoints[index];
		let (class, doubt) = self.verdicts[index];
		let mut value = json!(waypoint);
		value["index"] = json!(index);
		value["is_start"] = json!(index == 0);
		value["class"] = json!(class);
		value["uncertain_because"] = json!(doubt);
		let looked_up = self.lookup(&waypoint.system_address);
		value["checked_at"] = json!(looked_up.and_then(|(_, check, _)| time(check.at)));
		value["absent_at_earlier_check"] =
			json!(looked_up.and_then(|(_, _, system)| time(system.absent_at?)));
		value["catalog"] =
			json!(looked_up.and_then(|(_, _, system)| system.known.as_ref().map(catalog)));
		if let Some(other) = other {
			value["on_other_route"] = json!(other.contains(waypoint.system_address.as_str()));
		}
		value
	}

	fn view(&self, evidence: &Evidence) -> Value {
		json!({
			"route": self.route.view(None),
			"baseline": self.comparison(evidence),
			"summary": self.summary(),
		})
	}
}

/// What the catalog had when it was read. The verdict says what of it is from
/// before the plot.
fn catalog(known: &KnownSystem) -> Value {
	json!({
		"state": known.state,
		"route_only": known.route_only,
		"last_reported_at": known.updated_at.and_then(time),
		"reported_total": known.reported_total,
		"cataloged": known.cataloged,
		"lacking_detail": known.lacking_detail,
	})
}

#[derive(Default, Serialize)]
struct Count {
	jumps: usize,
	systems: usize,
}

fn keyed<K: Serialize>(counts: &BTreeMap<K, Count>) -> Value {
	counts
		.iter()
		.filter_map(|(key, count)| Some((json!(key).as_str()?.to_owned(), json!(count))))
		.collect::<serde_json::Map<_, _>>()
		.into()
}

/// None if a route that the query names is not retained.
pub(crate) fn view(
	journal: &RouteJournal,
	history: &RouteSnapshotHistory,
	evidence: &Evidence,
	query: &Query,
	position: Position,
) -> Option<Value> {
	let (routes, cleared) = timeline(journal, history);
	let named = |id: &str| {
		routes
			.iter()
			.find(|route| route.file.as_ref().is_some_and(|file| file.id() == id))
	};
	let (now, status) = current(&routes, cleared.as_ref());
	let route = match &query.route_id {
		Some(id) => Some(named(id)?),
		None => now,
	};
	let other = match &query.compare_to {
		Some(id) => Seen::new(named(id)?, evidence),
		None => None,
	};
	let mut answer = json!({
		"schema_version": 1,
		"current_status": status,
		"route": route.map(|route| route.view(None)),
		"baseline": null,
		"summary": null,
		"page": null,
		"compared_with": null,
		"coverage": coverage(journal, history, routes.len(), position),
		"caveat": CAVEAT,
	});
	let Some(seen) = route.and_then(|route| Seen::new(route, evidence)) else {
		return Some(answer);
	};
	let others = other.as_ref().map(Seen::addresses);
	let offset = query.offset.unwrap_or_default();
	let total = seen.file.waypoints.len();
	let start = offset.min(total);
	let end = start
		.saturating_add(query.limit.unwrap_or(super::PAGE_LIMIT))
		.min(total);
	answer["baseline"] = seen.comparison(evidence);
	answer["summary"] = seen.summary();
	let rows: Vec<_> = (start..end)
		.map(|index| seen.waypoint(index, others.as_ref()))
		.collect();
	answer["page"] = json!({
		"view": "waypoints",
		"offset": offset,
		"total": total,
		"next_offset": (end < total).then_some(end),
		"rows": rows,
	});
	if let Some((other, others)) = other.zip(others) {
		let mut compared = other.view(evidence);
		compared["shared_systems"] = json!(seen.addresses().intersection(&others).count());
		answer["compared_with"] = compared;
	}
	Some(answer)
}

#[cfg(test)]
mod tests;
