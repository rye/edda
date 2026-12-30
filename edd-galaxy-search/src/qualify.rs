//! Whether a request is known to be quick, before it runs.
//!
//! [`classify`] compares a request with measurements of the very same question near
//! the same place. It reads no database and starts no search. Whatever was not
//! measured, or was measured under other conditions, stays without evidence: a
//! request never counts as quick because a similar one is.
//!
//! Counts of [`crate::measure::Shape`]s are no evidence here. A shape leaves out the
//! values of the filters and the place, and those decide what a search costs.
use crate::{
	Around, BodySearch, CarrierMaterialSearch, ChangeSearch, ColonySearch, DEFAULT_RADIUS,
	DEFAULT_TIME, HotspotSearch, MarketSearch, MaterialSearch, Near, OpportunitySearch,
	SearchError, StationSearch, SystemSearch, TradeSearch, WHOLE_GALAXY, find_bodies,
	find_carrier_materials, find_changes, find_colonies, find_markets, find_opportunities,
	find_stations, find_systems, find_trades, measure, search_hotspots, search_materials,
};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::time::Duration;

mod environment;
mod evidence;

pub use environment::Environment;
pub use evidence::{
	Book, Criteria, Data, End, FORMAT, Nearby, Phase, Record, Region, Run, Sample, Scope, Summary,
	Withdrawal,
};
use evidence::{Breach, Judged};

/// How each kind of search looks for its rows, as a number that evidence is tied to.
///
/// Raise the number of a kind when a change can alter what its requests cost: other
/// statements, steps, strategies, limits or a new index. All evidence for the kind is
/// void from then on, until somebody measures again.
const REVISIONS: [(&str, u32); 11] = [
	("systems", 2), // Distance ties now sort by system address before the limit.
	("bodies", 2),  // Wide value rankings can probe for and use body_value_best.
	("stations", 1),
	("markets", 1),
	("trades", 1),
	("hotspots", 1),
	("materials", 1),
	("carrier-materials", 1),
	("changes", 1),
	("colonies", 1),
	("opportunities", 1),
];

/// The current revision of a kind of search, or nothing if there is no such kind.
#[must_use]
pub fn strategy_revision(kind: &str) -> Option<u32> {
	REVISIONS
		.into_iter()
		.find_map(|(name, revision)| (name == kind).then_some(revision))
}

/// A request without its place, with every default filled in.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
	/// One of [`crate::measure::KINDS`].
	pub kind: String,
	/// All fields of the filter, the order of the rows and nested filters included.
	pub filter: Value,
	pub radius_ly: f64,
	pub limit: usize,
}

/// A request that evidence can be about.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
	pub question: Question,
	/// Light-years from Sol.
	pub center: [f64; 3],
}

impl Candidate {
	/// Reads a request as clients send it.
	///
	/// # Errors
	/// Returns why there can't be evidence about it.
	pub fn read(kind: &str, body: &[u8]) -> Result<Self, Reason> {
		let request = match kind {
			"systems" => normalize::<SystemSearch>(body),
			"bodies" => normalize::<BodySearch>(body),
			"stations" => normalize::<StationSearch>(body),
			"markets" => normalize::<MarketSearch>(body),
			"trades" => normalize::<TradeSearch>(body),
			"hotspots" => normalize::<HotspotSearch>(body),
			"materials" => normalize::<MaterialSearch>(body),
			"carrier-materials" => normalize::<CarrierMaterialSearch>(body),
			"changes" => normalize::<ChangeSearch>(body),
			"colonies" => normalize::<ColonySearch>(body),
			"opportunities" => normalize::<OpportunitySearch>(body),
			_ => return Err(Reason::UnknownSearch),
		}
		.ok_or(Reason::InvalidRequest)?;
		if asks_commander(&request.filter) {
			return Err(Reason::NeedsPrivateData);
		}
		let center = match request
			.origin()
			.map_err(|_invalid| Reason::InvalidRequest)?
		{
			crate::SearchOrigin::Coordinates(center) => center,
			crate::SearchOrigin::NamedSystem(_) => return Err(Reason::PlaceNotResolved),
			crate::SearchOrigin::Commander => return Err(Reason::NeedsPrivateData),
		};
		// As the API does, a search by name without a radius looks everywhere.
		let radius_ly = request
			.radius_ly
			.unwrap_or(if request.filter["name_prefix"].is_string() {
				WHOLE_GALAXY
			} else {
				DEFAULT_RADIUS
			});
		Near::new(center, radius_ly, request.limit).map_err(|_invalid| Reason::InvalidRequest)?;
		Ok(Self {
			question: Question {
				kind: kind.to_owned(),
				filter: request.filter,
				radius_ly,
				limit: request.limit,
			},
			center,
		})
	}

	/// The request that this was read from, with every default written out.
	#[must_use]
	pub fn request(&self) -> Value {
		json!({
			"center": self.center,
			"radius_ly": self.question.radius_ly,
			"limit": self.question.limit,
			"filter": self.question.filter,
		})
	}

	/// Searches with exactly what a decision was about. Nothing from a commander's
	/// journal is added, and the rows say nothing of the kind of technology brokers,
	/// which only such a journal knows.
	///
	/// # Errors
	/// Returns [`SearchError::Refused`] if the request makes no sense, for example
	/// because it names an unknown commodity, and [`SearchError::Execution`] if the
	/// database fails.
	pub async fn find(&self, db: &mut PgConnection, time: Duration) -> Result<Value, SearchError> {
		Ok(self.answer(db, time).await?)
	}

	async fn answer(&self, db: &mut PgConnection, time: Duration) -> anyhow::Result<Value> {
		let near = &Near::new(self.center, self.question.radius_ly, self.question.limit)?;
		macro_rules! find {
			($find:path) => {{
				let filter = serde_json::from_value(self.question.filter.clone())?;
				let found = $find(db, &filter, near, time).await?;
				measure::answered(&found, near.radius_ly);
				serde_json::to_value(found)?
			}};
		}
		Ok(match &*self.question.kind {
			"systems" => find!(find_systems),
			"bodies" => {
				let filter: BodySearch = serde_json::from_value(self.question.filter.clone())?;
				let public = crate::ResolvedBodySearch::include_all(&filter)?;
				let found = find_bodies(db, &public, near, time).await?;
				measure::answered(&found, near.radius_ly);
				serde_json::to_value(found)?
			}
			"stations" => {
				let mut found = find!(find_stations);
				let rows = found["rows"].as_array_mut().into_iter().flatten();
				for row in rows.filter_map(Value::as_object_mut) {
					row.remove("technology_broker");
				}
				found
			}
			"markets" => find!(find_markets),
			"trades" => find!(find_trades),
			"hotspots" => find!(search_hotspots),
			"materials" => find!(search_materials),
			"carrier-materials" => find!(find_carrier_materials),
			"changes" => {
				let filter = serde_json::from_value(self.question.filter.clone())?;
				let found = find_changes(db, &filter, near, time).await?;
				measure::answered(&found, near.radius_ly());
				serde_json::to_value(found)?
			}
			"colonies" => find!(find_colonies),
			"opportunities" => find!(find_opportunities),
			kind => anyhow::bail!("no search {kind}"),
		})
	}
}

/// Reads a filter as its own type and writes all of its fields.
fn normalize<T: DeserializeOwned + Serialize + Default>(body: &[u8]) -> Option<Around<Value>> {
	let request: Around<T> = serde_json::from_slice(body).ok()?;
	Some(Around {
		center: request.center,
		near_system: request.near_system,
		radius_ly: request.radius_ly,
		limit: request.limit,
		filter: serde_json::to_value(request.filter).ok()?,
	})
}

/// Whether a filter, or one inside it, reads a commander's journal.
fn asks_commander(filter: &Value) -> bool {
	match filter {
		Value::Object(fields) => fields.iter().any(|(field, value)| match &**field {
			"hide_completed" => *value == true,
			"technology_broker_type" | "max_broker_evidence_age_hours" => !value.is_null(),
			_ => asks_commander(value),
		}),
		Value::Array(values) => values.iter().any(asks_commander),
		_ => false,
	}
}

/// What is known about the cost of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
	/// Measurements that still apply show that such requests stay within the bounds.
	ProvenWithinBounds,
	/// Measurements that still apply show that they don't.
	Expensive,
	/// Nobody knows. Treat it like an expensive request.
	InsufficientEvidence,
}

/// Why a request got its verdict. It never repeats anything from the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
	/// Every phase has enough samples within the bounds.
	Measured,

	/// Too many samples took too long.
	TooSlow,
	/// Too many samples have a partial answer or none.
	Unfinished,
	/// Too many samples ran more statements than allowed.
	TooManyStatements,
	/// Too many samples read more blocks than allowed.
	TooManyBlocks,

	/// There is no such search near a point.
	UnknownSearch,
	/// The search would refuse it.
	InvalidRequest,
	/// It depends on a commander's journal or position.
	NeedsPrivateData,
	/// It names a system instead of a position, which only a database can look up.
	PlaceNotResolved,
	/// The criteria contradict themselves.
	InvalidCriteria,
	/// The evidence is in a format of another version.
	UnknownFormat,
	/// Nobody measured exactly this question.
	NotMeasured,
	/// Somebody measured it, but not near this place.
	NotMeasuredHere,
	/// The evidence is from made-up data.
	SyntheticData,
	/// An operator withdrew the evidence.
	Withdrawn,
	/// The evidence is too old, or from the future.
	EvidenceOutOfDate,
	/// The search looks for its rows in another way now.
	StrategyChanged,
	/// Searches have another time limit now.
	TimeLimitChanged,
	/// The present state of the database is not known, or was read too long ago.
	EnvironmentUnknown,
	/// It was measured for another deployment.
	DeploymentChanged,
	/// `PostgreSQL` has another version now.
	PostgresChanged,
	/// The migrations or the usable indexes are others now.
	SchemaChanged,
	/// Settings that decide plans or memory are others now.
	SettingsChanged,
	/// A table grew or shrank too much.
	SizeChanged,
	/// There are no samples with cold caches, with warm ones, or of concurrent requests.
	PhaseMissing,
	/// Fewer clients at once were measured than required.
	TooFewClients,
	TooFewSamples,
	/// Some samples don't say how many blocks they read.
	WorkNotMeasured,
	/// The samples fit both a request within the bounds and one outside them.
	Inconclusive,
}

impl Reason {
	#[must_use]
	pub fn verdict(self) -> Verdict {
		match self {
			Self::Measured => Verdict::ProvenWithinBounds,
			Self::TooSlow | Self::Unfinished | Self::TooManyStatements | Self::TooManyBlocks => {
				Verdict::Expensive
			}
			_ => Verdict::InsufficientEvidence,
		}
	}
}

/// The answer to whether a request is known to be quick.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Decision {
	pub verdict: Verdict,
	pub reason: Reason,
	/// When the evidence was measured that decided this.
	pub measured_at: Option<DateTime<Utc>>,
	/// That evidence, one summary for each phase.
	pub measured: Vec<Summary>,
}

impl From<Reason> for Decision {
	fn from(reason: Reason) -> Self {
		Self {
			verdict: reason.verdict(),
			reason,
			measured_at: None,
			measured: Vec::new(),
		}
	}
}

/// The world that a decision is made in.
#[derive(Clone, Copy, Debug)]
pub struct Present<'a> {
	pub at: DateTime<Utc>,
	/// What the database that would answer looks like. Without it nothing is proven.
	pub environment: Option<&'a Environment>,
}

/// Decides about a request as clients send it, without running it.
#[must_use]
pub fn classify(
	kind: &str,
	body: &[u8],
	book: &Book,
	criteria: &Criteria,
	present: Present<'_>,
) -> Decision {
	match Candidate::read(kind, body) {
		Ok(candidate) => decide(&candidate, book, criteria, present),
		Err(reason) => reason.into(),
	}
}

/// Decides about a request that was read already.
#[must_use]
pub fn decide(
	candidate: &Candidate,
	book: &Book,
	criteria: &Criteria,
	present: Present<'_>,
) -> Decision {
	if !criteria.is_valid() {
		return Reason::InvalidCriteria.into();
	}
	if book.format != FORMAT {
		return Reason::UnknownFormat.into();
	}
	let mut same_question = false;
	// The newest evidence for each region that the place is in.
	let mut nearby: Vec<(&Run, &Record)> = Vec::new();
	for run in &book.runs {
		for record in &run.records {
			if record.question != candidate.question {
				continue;
			}
			same_question = true;
			if !record.region.contains(candidate.center) {
				continue;
			}
			match nearby
				.iter_mut()
				.find(|(_, known)| known.region == record.region)
			{
				Some(known) if known.0.measured_at <= run.measured_at => *known = (run, record),
				Some(_) => {}
				None => nearby.push((run, record)),
			}
		}
	}
	nearby.sort_by_key(|(run, _)| std::cmp::Reverse(run.measured_at));
	let mut decisions = nearby.into_iter().map(|(run, record)| {
		let reason = judge(candidate, run, record, book, criteria, present);
		Decision {
			verdict: reason.verdict(),
			reason,
			measured_at: Some(run.measured_at),
			measured: record.summaries(criteria),
		}
	});
	let Some(newest) = decisions.next() else {
		return if same_question {
			Reason::NotMeasuredHere
		} else {
			Reason::NotMeasured
		}
		.into();
	};
	// Older evidence about another region around this place can only make it worse.
	if newest.verdict == Verdict::ProvenWithinBounds
		&& let Some(worse) = decisions.find(|other| other.verdict == Verdict::Expensive)
	{
		return worse;
	}
	newest
}

fn judge(
	candidate: &Candidate,
	run: &Run,
	record: &Record,
	book: &Book,
	criteria: &Criteria,
	present: Present<'_>,
) -> Reason {
	if run.data == Data::Synthetic {
		return Reason::SyntheticData;
	}
	if book
		.withdrawn
		.iter()
		.any(|withdrawal| withdrawal.covers(&candidate.question, run.measured_at))
	{
		return Reason::Withdrawn;
	}
	let is_recent = |at: DateTime<Utc>, most: TimeDelta| {
		let age = present.at.signed_duration_since(at);
		TimeDelta::zero() <= age && age <= most
	};
	if !is_recent(
		run.measured_at,
		TimeDelta::hours(criteria.max_evidence_age_hours.into()),
	) {
		return Reason::EvidenceOutOfDate;
	}
	if strategy_revision(&candidate.question.kind) != Some(record.strategy_revision) {
		return Reason::StrategyChanged;
	}
	if u128::from(run.search_time_ms) != DEFAULT_TIME.as_millis() {
		return Reason::TimeLimitChanged;
	}
	let most = TimeDelta::minutes(criteria.max_environment_age_minutes.into());
	let Some(environment) = present
		.environment
		.filter(|environment| is_recent(environment.read_at, most))
	else {
		return Reason::EnvironmentUnknown;
	};
	if let Some(changed) = run
		.environment
		.difference(environment, criteria.max_size_change)
	{
		return changed;
	}
	let mut unproven = None;
	for phase in Phase::ALL {
		match record.judge(phase, run.clients, criteria) {
			Judged::Within => {}
			Judged::Outside(breach) => {
				return match breach {
					Breach::Unfinished => Reason::Unfinished,
					Breach::TooSlow => Reason::TooSlow,
					Breach::TooManyStatements => Reason::TooManyStatements,
					Breach::TooManyBlocks => Reason::TooManyBlocks,
				};
			}
			Judged::Unproven(reason) => unproven = unproven.or(Some(reason)),
		}
	}
	unproven.unwrap_or(Reason::Measured)
}

#[cfg(test)]
mod tests;
