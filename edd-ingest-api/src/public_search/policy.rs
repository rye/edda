//! What the operator has approved, and whether the evidence for it still holds.
use super::{Config, Refusal};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use edd_galaxy_search::qualify::{
	Book, Candidate, Criteria, Decision, Environment, Present, Reason, Region, Verdict, decide,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{fs::File, io::Read, path::Path};

const MOST_APPROVALS: usize = 100;
const MOST_APPROVAL_BYTES: u64 = 1 << 20;
/// Every sample of every run is in it.
const MOST_EVIDENCE_BYTES: u64 = 64 << 20;

/// One request that people without an account may send, written as in a plan of
/// measurements.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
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
		let candidate = Candidate::read(&written.kind, written.request.to_string().as_bytes());
		Ok(Self { written, candidate })
	}

	fn covers(&self, asked: &Candidate) -> bool {
		self.candidate.as_ref().is_ok_and(|approved| {
			let region = Region {
				center: approved.center,
				within_ly: self.written.within_ly,
			};
			approved.question == asked.question && region.contains(asked.center)
		})
	}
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

	/// The search that a request may run: approved, and proven to be quick. This reads
	/// no database.
	pub(super) fn admit(
		&self,
		candidate: Candidate,
		environment: Option<&Environment>,
		at: DateTime<Utc>,
	) -> Result<Candidate, Refusal> {
		if !self.approved.iter().any(|one| one.covers(&candidate)) {
			return Err(Refusal::NotApproved);
		}
		match self.decide(&candidate, environment, at).verdict {
			Verdict::ProvenWithinBounds => Ok(candidate),
			Verdict::Expensive | Verdict::InsufficientEvidence => Err(Refusal::NotProven),
		}
	}

	/// The approved requests that would run now, for everyone to see.
	pub(super) fn offers(
		&self,
		environment: Option<&Environment>,
		at: DateTime<Utc>,
	) -> Vec<Value> {
		let candidates = self.approved.iter().filter_map(|one| {
			let candidate = one.candidate.as_ref().ok()?;
			let decision = self.decide(candidate, environment, at);
			(decision.verdict == Verdict::ProvenWithinBounds).then(|| {
				json!({
					"kind": candidate.question.kind,
					"request": candidate.request(),
					"within_ly": one.written.within_ly,
				})
			})
		});
		candidates.collect()
	}

	/// Every approval with what is known about it, for the operator.
	pub(super) fn review(
		&self,
		environment: Option<&Environment>,
		at: DateTime<Utc>,
	) -> Vec<Value> {
		let reviewed = self.approved.iter().map(|one| {
			let (request, decision) = match &one.candidate {
				Ok(candidate) => (candidate.request(), self.decide(candidate, environment, at)),
				Err(reason) => (one.written.request.clone(), (*reason).into()),
			};
			json!({
				"kind": one.written.kind,
				"request": request,
				"within_ly": one.written.within_ly,
				"decision": decision,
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
