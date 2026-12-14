//! Messages whose own data the database refuses. Reading such a message again
//! gives the same answer, so the worker holds it and continues.
//!
//! One faulty constraint or index would refuse good messages in the same way.
//! [`crate::checkpoint::Worker`] therefore records nothing of a run of refusals
//! until the database accepts a message, and stops at [`MAX_RUN`].
use serde_json::{Value, json};

/// Refusals without an accepted message in between that stop the worker.
/// Nothing of the run is recorded by then, so a larger bound costs only reading
/// the run again, while a small one lets a burst from one faulty sender stop
/// projection. At a feed rate of 25 messages a second this is four seconds.
pub const MAX_RUN: u32 = 100;
/// Outcomes held back for an undecided run. A narrow scope can go without an
/// accepted message for hours, and the ACK must not wait that long.
pub const MAX_HELD_BACK: usize = 10_000;
const MESSAGE_CHARS: usize = 160;

/// Whether `SQLSTATE` reports a fault in the data of the statement: a value that
/// cannot be stored (class 22), a constraint (class 23), or an index row over
/// the size limit (54000). Other members of class 54 concern the statement.
fn is_data_error(sqlstate: &str) -> bool {
	sqlstate.starts_with("22") || sqlstate.starts_with("23") || sqlstate == "54000"
}

/// The report of a message that `error` refused, or `None` if the error says
/// nothing about the message. `sqlx::Error::Encode` is not a refusal: the
/// projection binds no value whose encoding depends on the message.
pub fn report(sequence: u64, schema: Option<&Value>, error: &anyhow::Error) -> Option<Value> {
	let (sqlstate, error) = describe(error)?;
	Some(json!({
		"sequence": sequence, "classification": "rejected", "error": error,
		"sqlstate": sqlstate, "schema": schema,
	}))
}

/// The SQLSTATE of a refusal and a bounded text. `PostgreSQL` may repeat the
/// whole value in its message.
pub fn describe(error: &anyhow::Error) -> Option<(String, String)> {
	let error = error.downcast_ref::<sqlx::Error>()?.as_database_error()?;
	let sqlstate = error.code().filter(|code| is_data_error(code))?;
	let message: String = error.message().chars().take(MESSAGE_CHARS).collect();
	Some((
		sqlstate.to_string(),
		format!("the database refused the message (SQLSTATE {sqlstate}): {message}"),
	))
}

/// Whether a worker report says that the database refused the message.
pub fn is_refused(report: &Value) -> bool {
	report["sqlstate"].is_string()
}

/// Whether a worker report says that the database accepted the data of the
/// message. Messages that are not projected say nothing about the database.
/// Neither does a duplicate: a message that changed nothing is one after a
/// restart, and would end the run that stopped the worker.
pub fn is_accepted(report: &Value) -> bool {
	let is_false = |field| report["report"]["report"][field] == Value::Bool(false);
	is_false("ignored") && is_false("duplicate")
}

#[cfg(test)]
mod tests;
