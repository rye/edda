//! Rules about sessions: open transactions, locks and storage waits.
use super::{
	super::{SAMPLE, activity::Activity, storage::Storage},
	Finding, LISTED, Severity, capped, duration, float, is_eddington, rounded,
};
use serde_json::{Value, json};

/// An idle open transaction holds back vacuum and can hold locks.
const IDLE_TRANSACTION_MS: f64 = 60_000.;
const LONG_TRANSACTION_MS: f64 = 15. * 60_000.;
const CRITICAL_TRANSACTION_MS: f64 = 60. * 60_000.;
/// Shorter waits are ordinary contention.
const LOCK_WAIT_MS: f64 = 5_000.;
const CRITICAL_LOCK_WAIT_MS: f64 = 60_000.;
/// One stalled sample can be a coincidence.
const STALLED_SAMPLES: i32 = 2;
/// Half a minute in which unrelated work made little progress.
const CRITICAL_STALL: i32 = 6;

pub(super) fn long_transactions(activity: &Activity) -> impl Iterator<Item = Finding> {
	activity.transactions.iter().filter_map(|(component, open)| {
		let idle = open.longest_idle_ms >= IDLE_TRANSACTION_MS;
		if !idle && open.longest_ms < LONG_TRANSACTION_MS {
			return None;
		}
		let severity = if open.longest_ms >= CRITICAL_TRANSACTION_MS && idle {
			Severity::Critical
		} else {
			Severity::Warning
		};
		let idling = if idle {
			format!(", and sat idle inside it for {}", duration(open.longest_idle_ms))
		} else {
			String::new()
		};
		Some(Finding {
			rule: "long_transaction",
			subject: component.clone(),
			severity: capped(severity, is_eddington(component)),
			impact: open.longest_ms,
			evidence: json!({
				"component": component, "ad_hoc": !is_eddington(component),
				"longest_ms": rounded(open.longest_ms), "longest_idle_ms": rounded(open.longest_idle_ms),
				"samples": open.samples, "query_id": open.query_id.map(|id| id.to_string()),
			}),
			explanation: format!(
				"{component} kept a transaction open for {}{idling}. Vacuum cannot remove rows deleted since it began.",
				duration(open.longest_ms)
			),
			suggestion: if idle {
				"Commit before waiting on anything other than the database.".into()
			} else {
				"Split the work into smaller transactions if it does not need one snapshot.".into()
			},
		})
	})
}

pub(super) fn lock_waits(activity: &Activity) -> impl Iterator<Item = Finding> {
	activity
		.lock_waits
		.iter()
		.filter_map(|((waiting, blocking), wait)| {
			if wait.longest_ms < LOCK_WAIT_MS {
				return None;
			}
			let severity = if wait.longest_ms >= CRITICAL_LOCK_WAIT_MS {
				Severity::Critical
			} else {
				Severity::Warning
			};
			Some(Finding {
				rule: "lock_wait",
				subject: format!("{waiting} <- {blocking}"),
				severity: capped(severity, is_eddington(waiting)),
				impact: wait.longest_ms,
				evidence: json!({
					"waiting": waiting, "blocking": blocking, "ad_hoc": !is_eddington(waiting),
					"longest_ms": rounded(wait.longest_ms), "samples": wait.samples,
					"query_id": wait.query_id.map(|id| id.to_string()),
					"blocking_query_id": wait.blocking_query_id.map(|id| id.to_string()),
				}),
				explanation: format!(
					"A statement of {waiting} that waited for a lock had been running for {}. It was blocked by {blocking}.",
					duration(wait.longest_ms)
				),
				suggestion: format!(
					"Shorten the transaction of {blocking} that holds the lock, or set a lock_timeout in {waiting} so it can retry."
				),
			})
		})
}

/// Reports that unrelated sessions waited together. The measurements cannot
/// show why, so the finding names no cause.
pub(super) fn io_stall(activity: &Activity, storage: &Storage) -> Option<Finding> {
	let stalls = &activity.stalls;
	if stalls.stalled < STALLED_SAMPLES {
		return None;
	}
	let sample_ms = SAMPLE.as_secs_f64() * 1_000.;
	let eddington = stalls
		.components
		.iter()
		.any(|component| is_eddington(component));
	let severity = if stalls.longest >= CRITICAL_STALL {
		Severity::Critical
	} else {
		Severity::Warning
	};
	let checkpoint = match (
		storage.count("checkpoints"),
		storage.time("checkpoint_write_ms"),
		storage.time("checkpoint_sync_ms"),
	) {
		(Some(0), ..) => "The server recorded no checkpoint in the window.".to_owned(),
		(Some(count), Some(write), Some(sync)) => format!(
			"The server recorded {count} checkpoints in the window; checkpoints spent {} writing and {} syncing.",
			duration(write),
			duration(sync)
		),
		_ => "Checkpoint activity is unknown.".to_owned(),
	};
	let wal_write = storage
		.time("wal_write_ms")
		.zip(storage.count("wal_writes").filter(|&writes| writes > 0))
		.map(|(ms, writes)| ms / float(writes));
	let wal = wal_write.map_or_else(
		|| "The time of WAL writes was not measured.".to_owned(),
		|ms| format!("A WAL write took {} on average.", duration(ms)),
	);
	let mut evidence = storage.columns();
	evidence.extend([
		("samples".into(), json!(stalls.samples)),
		("stalled_samples".into(), json!(stalls.stalled)),
		("longest_stall_samples".into(), json!(stalls.longest)),
		(
			"components".into(),
			json!(stalls.components.iter().take(LISTED).collect::<Vec<_>>()),
		),
		("ad_hoc".into(), json!(!eddington)),
		(
			"wal_write_mean_ms".into(),
			wal_write.map_or(Value::Null, rounded),
		),
	]);
	Some(Finding {
		rule: "io_stall",
		subject: "storage".into(),
		severity: capped(severity, eddington),
		impact: f64::from(stalls.stalled) * sample_ms,
		evidence: Value::Object(evidence),
		explanation: format!(
			"In {} of {} session samples, at least three sessions running different statements were waiting on storage at the same time, for up to {} samples in a row (about {}). {checkpoint} {wal}",
			stalls.stalled,
			stalls.samples,
			stalls.longest,
			duration(f64::from(stalls.longest) * sample_ms),
		),
		suggestion:
			"Check what else used the database volume at that time, such as backups, copies or other services."
				.into(),
	})
}
