//! Merges the messages of the spool.
use crate::{
	database::{self, Connection},
	eddn_status,
	patience::Patience,
};
use anyhow::{Context, Result, ensure};
use edd_eddn::{
	Quarantine,
	outcomes::{Classification, Entry},
	retry::Step,
	spool::Message,
};
use edd_galaxy::write_timing::{Phase, record};
use edd_galaxy_model::eddn;
use edd_galaxy_store::{Outcome, Writer, is_ready};
use serde_json::{Value, json};
use std::time::Instant;

/// Messages in one merge into the typed tables. Dumps wait for it, and so does
/// the published status.
pub(crate) const PAGE: usize = 1_000;
/// The typed tables' position of the spool.
const EDDN: &str = "eddn";

/// Merges messages into the typed tables.
pub(crate) struct Projection(Box<Writer>);

impl Projection {
	pub(crate) async fn open(url: Option<&str>) -> Result<Self> {
		Ok(Self(Box::new(
			writer(database::connect_asynchronous(url).await?).await?,
		)))
	}

	pub(crate) fn connection(&mut self) -> &mut Connection {
		self.0.connection()
	}

	/// The last message that the tables have. The ACK can be ahead of it with a
	/// new or restored database.
	pub(crate) async fn position(&mut self) -> Result<u64> {
		let position = self.0.position(EDDN).await?;
		Ok(position.map_or(Ok(0), u64::try_from)?)
	}

	pub(crate) async fn set_position(&mut self, sequence: u64) -> Result<()> {
		self.0.set_position(EDDN, i64::try_from(sequence)?).await
	}

	/// Project messages, with one result for each, in order. Only a database or
	/// lasting storage failure is an error. The messages can then be given again.
	pub(crate) async fn project(
		&mut self,
		quarantine: &mut Quarantine,
		messages: &[&Message],
		patience: &mut Patience,
	) -> Result<Vec<Projected>> {
		merge(&mut self.0, quarantine, messages, patience).await
	}
}

/// A writer to the typed tables, which must exist.
pub(crate) async fn writer(mut db: Connection) -> Result<Writer> {
	ensure!(
		is_ready(&mut db).await?,
		"the galaxy tables are missing or out of date; run `eddington galaxy migrate`"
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

/// The report of a message.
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
	json!({"sequence":sequence,"schema":schema,"report":{"report":{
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

#[test]
fn a_misplaced_report_replaces_its_old_rejection_once() -> Result<()> {
	let mut ledger = edd_eddn::outcomes::Ledger::empty()?;
	let message = Message {
		sequence: 1,
		payload: Vec::new(),
		captured_at: 1,
		checksum: [0; 32],
	};
	let entry = |outcome: &Outcome| {
		ledger_entry(
			&message,
			Some("fsssignaldiscovered/1"),
			Some("FSSSignalDiscovered"),
			&report(1, None, outcome),
		)
	};
	ledger.commit(&[entry(&Outcome::Unreadable("wrong position".into()))])?;
	assert_eq!(ledger.totals()?.held, 1);
	for _ in 0..2 {
		ledger.commit(&[entry(&Outcome::Misplaced)])?;
		let totals = ledger.totals()?;
		assert_eq!(totals.held, 0);
		assert_eq!(totals.counts["identity_conflict"], 1);
		assert_eq!(totals.counts.values().sum::<u64>(), 1);
	}
	Ok(())
}

/// The ledger entry for one processed message. An outcome this version does not
/// know is held, never assumed handled.
fn ledger_entry(
	message: &Message,
	schema: Option<&str>,
	event: Option<&str>,
	report: &Value,
) -> Entry {
	let text = eddn_status::classification(report);
	let known = Classification::parse(&text);
	let reason = match known {
		Some(Classification::Rejected) => report["error"].as_str().map(str::to_owned),
		Some(Classification::Ignored) => report["report"]["report"]["reason"]
			.as_str()
			.map(str::to_owned),
		Some(_) => None,
		None => Some(format!("unknown outcome {text}")),
	};
	Entry {
		sequence: message.sequence,
		schema: schema.map(|schema| edd_galaxy::eddn_short_schema(schema).to_owned()),
		event: event.map(str::to_owned),
		classification: known.unwrap_or(Classification::Rejected),
		reason,
		bytes: message.payload.len() as u64,
		captured_at: message.captured_at,
		checksum: message.checksum,
	}
}

fn keep_rejected(quarantine: &mut Quarantine, message: &Message, report: &Value) -> Result<()> {
	if !quarantine.store(message.sequence, &message.payload, report)? {
		eprintln!(
			"warning: message {} was rejected and not copied to the quarantine, so that capture does not have to wait; it stays in the queue",
			message.sequence
		);
	}
	Ok(())
}

/// One message that went through [`Projection::project`].
pub(crate) struct Projected {
	pub(crate) report: Value,
	pub(crate) observed: eddn_status::Observed,
	pub(crate) entry: Entry,
}
