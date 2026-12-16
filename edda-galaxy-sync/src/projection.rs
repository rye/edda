//! Where the messages of the spool go: the tables that the root's
//! [`Store`] names.
use crate::{
	Projected, eddn_status, keep_rejected, ledger_entry, patience::Patience, project,
	projection_db, scope::Scope, store::Store,
};
use anyhow::{Context, Result, ensure};
use edda_eddn::{Quarantine, outcomes::Classification, retry::Step, spool::Message};
use edda_galaxy::{
	ensure_retained,
	write_timing::{Phase, record},
};
use edda_galaxy_model::eddn;
use edda_galaxy_store::{Outcome, Writer, is_ready};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::time::Instant;

/// Messages in one merge into the typed tables. Dumps wait for it, and so does
/// the published status.
const PAGE: usize = 1_000;
/// The typed tables' position of the spool.
const EDDN: &str = "eddn";

pub(crate) enum Projection {
	Retained { db: PgConnection, scope: Scope },
	Typed(Box<Writer>),
}

impl Projection {
	pub(crate) async fn open(store: Store, url: Option<&str>, scope: Scope) -> Result<Self> {
		let mut db = projection_db(url).await?;
		Ok(match store {
			Store::Retained => {
				ensure_retained(&mut db).await?;
				Self::Retained { db, scope }
			}
			Store::Typed => Self::Typed(Box::new(writer(db).await?)),
		})
	}

	pub(crate) fn connection(&mut self) -> &mut PgConnection {
		match self {
			Self::Retained { db, .. } => db,
			Self::Typed(writer) => writer.connection(),
		}
	}

	/// Messages to project at once.
	pub(crate) fn page(&self) -> usize {
		match self {
			Self::Retained { .. } => 1,
			Self::Typed(_) => PAGE,
		}
	}

	/// The last message that the tables have, if they remember it. The ACK can be
	/// ahead of it after a change of tables, or with a restored database.
	pub(crate) async fn position(&mut self) -> Result<Option<u64>> {
		Ok(match self {
			Self::Retained { .. } => None,
			Self::Typed(writer) => Some(writer.position(EDDN).await?.map_or(Ok(0), u64::try_from)?),
		})
	}

	pub(crate) async fn set_position(&mut self, sequence: u64) -> Result<()> {
		if let Self::Typed(writer) = self {
			writer.set_position(EDDN, i64::try_from(sequence)?).await?;
		}
		Ok(())
	}

	/// Project messages, with one result for each, in order. Only a database or
	/// lasting storage failure is an error. The messages can then be given again.
	pub(crate) async fn project(
		&mut self,
		quarantine: &mut Quarantine,
		messages: &[&Message],
		patience: &mut Patience,
	) -> Result<Vec<Projected>> {
		match self {
			Self::Retained { db, scope } => {
				let mut projected = Vec::with_capacity(messages.len());
				for message in messages {
					projected.push(project(db, scope, quarantine, message, patience).await?);
				}
				Ok(projected)
			}
			Self::Typed(writer) => merge(writer, quarantine, messages, patience).await,
		}
	}
}

/// A writer to the typed tables, which must exist.
pub(crate) async fn writer(mut db: PgConnection) -> Result<Writer> {
	ensure!(
		is_ready(&mut db).await?,
		"the galaxy schema is not ready; run edda-galaxy-store install"
	);
	Writer::new(db).await
}

/// What an outcome counts as, and why.
pub(crate) fn classify(outcome: &Outcome) -> (Classification, Option<&str>) {
	match outcome {
		Outcome::Merged => (Classification::Applied, None),
		Outcome::Nothing(reason) => match *reason {
			eddn::TEST => (Classification::TestMessage, None),
			eddn::UNKNOWN_SCHEMA => (Classification::UnsupportedSchema, None),
			eddn::UNKNOWN_EVENT => (Classification::UnsupportedEvent, None),
			reason => (Classification::Ignored, Some(reason)),
		},
		// The typed tables keep the message, so the spool need not.
		Outcome::Held => (
			Classification::Applied,
			Some("held until its place is stored"),
		),
		Outcome::Unplaced => (Classification::Deferred, None),
		Outcome::Misplaced => (Classification::IdentityConflict, None),
		Outcome::Unreadable(error) | Outcome::Refused { error, .. } => {
			(Classification::Rejected, Some(error))
		}
	}
}

/// The report of a message, in the form that those of the retained tables have.
fn report(sequence: u64, schema: Option<&Value>, outcome: &Outcome) -> Value {
	let (classification, reason) = classify(outcome);
	if classification == Classification::Rejected {
		let mut report = json!({"sequence":sequence,"classification":classification.as_str(),
			"error":reason,"schema":schema});
		if let Outcome::Refused { sqlstate, .. } = outcome {
			report["sqlstate"] = json!(sqlstate);
		}
		return report;
	}
	json!({"sequence":sequence,"schema":schema,"report":{"store":Store::Typed,"report":{
		"classification":classification.as_str(),"reason":reason,"duplicate":false,
		"ignored":!matches!(outcome, Outcome::Merged | Outcome::Held)}}})
}

async fn merge(
	writer: &mut Writer,
	quarantine: &mut Quarantine,
	messages: &[&Message],
	patience: &mut Patience,
) -> Result<Vec<Projected>> {
	let payloads: Vec<_> = messages.iter().map(|message| &message.payload).collect();
	let start = Instant::now();
	let merged = writer.each(&payloads, eddn::read).await;
	record(Phase::Apply, start, &merged, |(written, _)| written.reports);
	let mut projected = Vec::with_capacity(messages.len());
	for (message, outcome) in messages.iter().zip(merged?.1) {
		let start = Instant::now();
		let parsed = serde_json::from_slice::<Value>(&message.payload);
		record(Phase::Decode, start, &parsed, |_| 0);
		let parsed = parsed.ok();
		let schema = parsed
			.as_ref()
			.map(|envelope| Value::from(envelope["$schemaRef"].as_str()));
		let event = parsed
			.as_ref()
			.and_then(|envelope| envelope["message"]["event"].as_str());
		let report = report(message.sequence, schema.as_ref(), &outcome);
		if classify(&outcome).0 == Classification::Rejected {
			let gate = patience.gate.clone();
			patience
				.run("storing a rejected message", async || {
					gate.pass(Step::Rejected)?;
					keep_rejected(quarantine, message, &report)
				})
				.await
				.context("a message was rejected")?;
		}
		projected.push(Projected {
			entry: ledger_entry(
				message,
				schema.as_ref().and_then(Value::as_str),
				event,
				&report,
			),
			observed: eddn_status::observe_envelope(parsed.as_ref()),
			report,
		});
	}
	Ok(projected)
}
