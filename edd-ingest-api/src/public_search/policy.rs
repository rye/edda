//! What the operator has approved, and whether the evidence for it still holds.
use super::{Config, Refusal, budgets::Limits};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use edd_galaxy_search::{
	SearchKind,
	qualify::{
		Book, Candidate, Criteria, Decision, Environment, Phase, Present, Reason, Region, Verdict,
		decide,
	},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{fs::File, io::Read, path::Path, time::Duration};

const MOST_APPROVALS: usize = 100;
/// What any search costs at least, for the work around it.
const LEAST_COST: Duration = Duration::from_millis(10);
const MOST_APPROVAL_BYTES: u64 = 1 << 20;
/// Every sample of every run is in it.
const MOST_EVIDENCE_BYTES: u64 = 64 << 20;

/// One request that people without an account may send, written as in a plan of
/// measurements.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
	/// A [`SearchKind`]. Another name only makes this approval useless, not all of them.
	kind: String,
	/// As clients send it, with the middle of the region as its center.
	request: Value,
	/// How far from there a request may start.
	within_ly: f64,
}

/// An approval, read as a request is.
struct Approved {
	written: Approval,
	/// Why it can never admit anything, if so.
	candidate: Result<Candidate, Reason>,
}

impl Approved {
	fn new(written: Approval) -> Result<Self> {
		ensure!(
			written.within_ly.is_finite() && written.within_ly >= 0.0,
			"within_ly must be 0 or more"
		);
		let kind = written.kind.parse::<SearchKind>().map_err(Reason::from);
		let candidate =
			kind.and_then(|kind| Candidate::read(kind, written.request.to_string().as_bytes()));
		Ok(Self { written, candidate })
	}

	fn covers(&self, asked: &Candidate) -> bool {
		self.candidate.as_ref().is_ok_and(|approved| {
			let region = region(approved, self.written.within_ly);
			approved.question == asked.question && region.contains(asked.center)
		})
	}
}

/// Where requests of an approval may start.
fn region(approved: &Candidate, within_ly: f64) -> Region {
	Region {
		center: approved.center,
		within_ly,
	}
}

/// A search that may run, and what to take from the budgets for it.
pub(super) struct Admitted {
	pub(super) candidate: Candidate,
	pub(super) cost: Duration,
}

/// An approved request that would run, for everyone to see.
pub(super) struct Offer {
	candidate: Candidate,
	within_ly: f64,
	/// Not for everyone, because it says how fast the installation is.
	pub(super) cost: Duration,
}

impl Offer {
	pub(super) fn kind(&self) -> SearchKind {
		self.candidate.question.kind
	}

	pub(super) fn describe(&self) -> Value {
		json!({
			"kind": self.kind(),
			"request": self.candidate.request(),
			"within_ly": self.within_ly,
		})
	}

	/// The names of the fields that this answers another question with. They are ours,
	/// so nothing from the request is repeated.
	pub(super) fn differences(&self, asked: &Candidate) -> Vec<String> {
		let (offer, asked_question) = (&self.candidate.question, &asked.question);
		if offer.kind != asked_question.kind {
			return vec!["kind".into()];
		}
		let mut fields = Vec::new();
		if !region(&self.candidate, self.within_ly).contains(asked.center) {
			fields.push("center".into());
		}
		if offer.radius_ly.total_cmp(&asked_question.radius_ly).is_ne() {
			fields.push("radius_ly".into());
		}
		if offer.limit != asked_question.limit {
			fields.push("limit".into());
		}
		differences("filter", &offer.filter, &asked_question.filter, &mut fields);
		fields
	}
}

/// Both have every field of their type, so a missing one can't hide.
fn differences(path: &str, offer: &Value, asked: &Value, fields: &mut Vec<String>) {
	match (offer, asked) {
		(Value::Object(offer), Value::Object(asked)) => {
			for (name, value) in offer {
				let asked = asked.get(name).unwrap_or(&Value::Null);
				differences(&format!("{path}.{name}"), value, asked, fields);
			}
		}
		_ if offer == asked => {}
		_ => fields.push(path.into()),
	}
}

/// What a proven search costs: nearly the most that its measurements took alone. That
/// includes every search that it runs around its rows. With other clients beside it the
/// time would be mostly waiting. A search that needs longer pays the rest afterwards.
fn cost(decision: &Decision) -> Duration {
	let alone = decision
		.measured
		.iter()
		.filter(|summary| summary.phase != Phase::Concurrent);
	let slowest = alone.map(|summary| summary.p99_ms).fold(0.0, f64::max);
	Duration::try_from_secs_f64(slowest / 1000.0)
		.unwrap_or(Duration::MAX)
		.max(LEAST_COST)
}

/// The operator's three files.
pub(super) struct Policy {
	approved: Vec<Approved>,
	criteria: Criteria,
	book: Book,
}

impl Policy {
	pub(super) fn read(config: &Config) -> Result<Self> {
		Self::new(
			read(&config.approvals, MOST_APPROVAL_BYTES).context("the approvals")?,
			read(&config.criteria, MOST_APPROVAL_BYTES).context("the criteria")?,
			read(&config.evidence, MOST_EVIDENCE_BYTES).context("the evidence")?,
		)
	}

	fn new(approvals: Vec<Approval>, criteria: Criteria, book: Book) -> Result<Self> {
		ensure!(
			approvals.len() <= MOST_APPROVALS,
			"at most {MOST_APPROVALS} approvals are supported"
		);
		let approved = approvals.into_iter().map(Approved::new);
		Ok(Self {
			approved: approved.collect::<Result<_>>().context("the approvals")?,
			criteria,
			book,
		})
	}

	fn decide(
		&self,
		candidate: &Candidate,
		environment: Option<&Environment>,
		at: DateTime<Utc>,
	) -> Decision {
		decide(
			candidate,
			&self.book,
			&self.criteria,
			Present { at, environment },
		)
	}

	/// What a request costs, if it may run: it is approved, proven to be quick, and
	/// within what one caller can use. This reads no database.
	pub(super) fn admit(
		&self,
		candidate: &Candidate,
		environment: Option<&Environment>,
		at: DateTime<Utc>,
		limits: Limits,
	) -> Result<Duration, Refusal> {
		if !self.approved.iter().any(|one| one.covers(candidate)) {
			return Err(Refusal::NotApproved);
		}
		let decision = self.decide(candidate, environment, at);
		match decision.verdict {
			Verdict::ProvenWithinBounds => {}
			Verdict::Expensive | Verdict::InsufficientEvidence => return Err(Refusal::NotProven),
		}
		let cost = cost(&decision);
		if limits.allow(cost) {
			Ok(cost)
		} else {
			Err(Refusal::ExceedsLimits)
		}
	}

	/// The approved requests that would run now.
	pub(super) fn offers(
		&self,
		environment: Option<&Environment>,
		at: DateTime<Utc>,
		limits: Limits,
	) -> Vec<Offer> {
		let offers = self.approved.iter().filter_map(|one| {
			let candidate = one.candidate.as_ref().ok()?;
			let cost = self.admit(candidate, environment, at, limits).ok()?;
			Some(Offer {
				candidate: candidate.clone(),
				within_ly: one.written.within_ly,
				cost,
			})
		});
		offers.collect()
	}

	/// Every approval with what is known about it, for the operator.
	pub(super) fn review(
		&self,
		environment: Option<&Environment>,
		at: DateTime<Utc>,
		limits: Limits,
	) -> Vec<Value> {
		let reviewed = self.approved.iter().map(|one| {
			let (request, decision) = match &one.candidate {
				Ok(candidate) => (candidate.request(), self.decide(candidate, environment, at)),
				Err(reason) => (one.written.request.clone(), (*reason).into()),
			};
			let cost = (decision.verdict == Verdict::ProvenWithinBounds).then(|| cost(&decision));
			json!({
				"kind": one.written.kind,
				"request": request,
				"within_ly": one.written.within_ly,
				"decision": decision,
				"cost_ms": cost.map(|cost| cost.as_millis()),
				"within_limits": cost.map(|cost| limits.allow(cost)),
			})
		});
		reviewed.collect()
	}
}

fn read<T: DeserializeOwned>(path: &Path, most_bytes: u64) -> Result<T> {
	let mut bytes = Vec::new();
	File::open(path)?
		.take(most_bytes + 1)
		.read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() as u64 <= most_bytes,
		"the file has more than {most_bytes} bytes"
	);
	Ok(serde_json::from_slice(&bytes)?)
}
