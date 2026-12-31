use anyhow::Result;
use edd_ingestion::ResourceAdmission;
use serde::Serialize;
use serde_json::{Number, Value, json};
use sqlx::{Connection, PgConnection};

// The ingestion SQL port accepts byte growth in [0, 1 TiB] for each resource.
const MAX_GROWTH_BYTES: u64 = 1 << 40;

/// How much an import is expected to add, for the command `import-readiness`.
///
/// The options `--database-growth-bytes`, `--source-growth-bytes` and `--staging-growth-bytes` are
/// all required, each from 0 bytes to 1 TiB. They are estimates of the operator.
#[derive(Debug, clap::Args, Serialize)]
pub struct ImportGrowth {
	/// The bytes that the import will add to the database, including its indexes.
	#[arg(long, value_parser = clap::value_parser!(u64).range(..=MAX_GROWTH_BYTES))]
	database_growth_bytes: u64,
	/// The bytes that it will add in the folder for finished source files.
	#[arg(long, value_parser = clap::value_parser!(u64).range(..=MAX_GROWTH_BYTES))]
	source_growth_bytes: u64,
	/// The bytes that it will add in the folder for unfinished files.
	#[arg(long, value_parser = clap::value_parser!(u64).range(..=MAX_GROWTH_BYTES))]
	staging_growth_bytes: u64,
}

pub(super) async fn report(db: &mut PgConnection, growth: ImportGrowth) -> Result<Value> {
	edd_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin_with("BEGIN READ ONLY").await?;
	let admission = edd_ingestion::resource_admission(
		&mut tx,
		edd_ingestion::ResourceGrowth {
			database_bytes: growth.database_growth_bytes,
			source_bytes: growth.source_growth_bytes,
			staging_bytes: growth.staging_growth_bytes,
		},
	)
	.await?;
	tx.commit().await?;
	Ok(from_admission(&admission, &growth))
}

fn from_admission(admission: &ResourceAdmission, growth: &ImportGrowth) -> Value {
	let revision = admission.policy_revision.filter(|&n| n > 0);
	let age = admission
		.observation_age_seconds
		.known()
		.and_then(Number::as_f64);
	let max_age = admission
		.observation_max_age_seconds
		.filter(|n| (1..=300).contains(n));
	// Admission exposes a fractional age in seconds. The bounded integer limit
	// converts exactly to f64, and the SQL comparison also accepts equality.
	// An attested scope additionally requires the exact SQL age check to pass.
	let fresh = admission.measurement_scope.as_deref() == Some("same_host_attested_single_volume")
		&& revision.is_some()
		&& age
			.zip(max_age)
			.is_some_and(|(age, max)| (0.0..=f64::from(max)).contains(&age))
		&& admission.database_bytes.is_some()
		&& [
			&admission.filesystem_available_bytes,
			&admission.source_used_bytes,
			&admission.staging_used_bytes,
		]
		.iter()
		.all(|bytes| bytes.known().is_some());
	let (status, reason) = match (admission.allowed, admission.reason.as_str()) {
		(true, "resource_available") if fresh => ("ready", "resource_available"),
		(
			false,
			reason @ ("resource_database_high"
			| "resource_pressure_latched"
			| "resource_source_cap"
			| "resource_staging_cap"
			| "resource_disk_headroom"),
		) if fresh => ("over_budget", reason),
		(
			false,
			reason @ ("resource_policy_unconfigured"
			| "resource_observation_unknown"
			| "resource_database_host_unverified"
			| "resource_observation_stale"
			| "resource_reservation_expired"),
		) => ("insufficient_evidence", reason),
		_ => ("insufficient_evidence", "resource_evidence_unverified"),
	};
	json!({
		"version": "import-readiness-v1",
		"status": status,
		"reason": reason,
		"advisory": true,
		"runtime_budget_checks_required": true,
		"requested_growth": growth,
		"policy_revision": revision,
		"observation_age_seconds": age,
		"observation_max_age_seconds": max_age,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::operator::Command;
	use clap::Parser;

	const GROWTH: ImportGrowth = ImportGrowth {
		database_growth_bytes: 10,
		source_growth_bytes: 20,
		staging_growth_bytes: 30,
	};

	fn report(admission: &Value) -> Value {
		from_admission(&serde_json::from_value(admission.clone()).unwrap(), &GROWTH)
	}

	fn fresh_admission() -> Value {
		json!({
			"allowed": true,
			"reason": "resource_available",
			"policy_revision": 1,
			"observation_age_seconds": 1.25,
			"observation_max_age_seconds": 60,
			"measurement_scope": "same_host_attested_single_volume",
			"database_bytes": 100,
			"filesystem_available_bytes": 2000,
			"source_used_bytes": 300,
			"staging_used_bytes": 0,
		})
	}

	#[test]
	fn fresh_evidence_reports_ready_and_pressure_reports_over_budget() {
		let mut admission = fresh_admission();
		let output = report(&admission);
		assert_eq!(
			output,
			json!({
				"version": "import-readiness-v1",
				"status": "ready",
				"reason": "resource_available",
				"advisory": true,
				"runtime_budget_checks_required": true,
				"requested_growth": {
					"database_growth_bytes": 10,
					"source_growth_bytes": 20,
					"staging_growth_bytes": 30,
				},
				"policy_revision": 1,
				"observation_age_seconds": 1.25,
				"observation_max_age_seconds": 60,
			})
		);
		admission["allowed"] = json!(false);
		for reason in [
			"resource_database_high",
			"resource_pressure_latched",
			"resource_source_cap",
			"resource_staging_cap",
			"resource_disk_headroom",
		] {
			admission["reason"] = json!(reason);
			let output = report(&admission);
			assert_eq!(output["status"], "over_budget");
			assert_eq!(output["reason"], reason);
		}
	}

	#[test]
	fn missing_or_stale_measurements_never_report_ready() {
		for reason in [
			"resource_policy_unconfigured",
			"resource_observation_unknown",
			"resource_database_host_unverified",
			"resource_observation_stale",
			"resource_reservation_expired",
		] {
			let output = report(&json!({"allowed": false, "reason": reason}));
			assert_eq!(output["status"], "insufficient_evidence");
			assert_eq!(output["reason"], reason);
		}
		for field in [
			"database_bytes",
			"filesystem_available_bytes",
			"source_used_bytes",
			"staging_used_bytes",
			"policy_revision",
			"observation_age_seconds",
			"observation_max_age_seconds",
			"measurement_scope",
		] {
			let mut admission = fresh_admission();
			admission.as_object_mut().unwrap().remove(field);
			assert_eq!(
				report(&admission)["status"],
				"insufficient_evidence",
				"{field}"
			);
			admission[field] = Value::Null;
			assert_eq!(
				report(&admission)["status"],
				"insufficient_evidence",
				"{field}"
			);
		}
		for (field, value) in [
			("policy_revision", json!(0)),
			("observation_age_seconds", json!(-0.01)),
			("observation_max_age_seconds", json!(0)),
			("observation_max_age_seconds", json!(301)),
			("measurement_scope", json!("unknown_or_stale")),
		] {
			let mut admission = fresh_admission();
			admission[field] = value;
			assert_eq!(
				report(&admission)["status"],
				"insufficient_evidence",
				"{field}"
			);
		}
		for (field, value) in [
			("database_bytes", json!(-1)),
			("source_used_bytes", json!(0.0)),
		] {
			let mut admission = fresh_admission();
			admission[field] = value;
			assert!(
				serde_json::from_value::<ResourceAdmission>(admission).is_err(),
				"{field}"
			);
		}
	}

	#[test]
	fn observation_age_limit_is_inclusive() {
		let mut admission = fresh_admission();
		admission["observation_age_seconds"] = json!(60.0);
		assert_eq!(report(&admission)["status"], "ready");
		admission["observation_age_seconds"] = json!(60.000_001);
		assert_eq!(report(&admission)["status"], "insufficient_evidence");
	}

	#[test]
	fn report_uses_allowlisted_reasons_and_omits_private_fields() {
		let mut admission = fresh_admission();
		admission["reservation_id"] = json!("private-reservation");
		admission["source_root"] = json!("/private/source");
		for (allowed, reason) in [
			(true, "unexpected message with a private path"),
			(false, "resource_reservation_cap"),
			(false, "resource_available"),
			(true, "resource_database_high"),
		] {
			admission["allowed"] = json!(allowed);
			admission["reason"] = json!(reason);
			let output = report(&admission);
			assert_eq!(output["status"], "insufficient_evidence");
			assert_eq!(output["reason"], "resource_evidence_unverified");
			assert!(!output.to_string().contains("private"));
		}
	}

	#[test]
	fn import_readiness_requires_three_explicit_bounded_estimates() -> Result<()> {
		#[derive(Parser)]
		struct Runtime {
			#[command(subcommand)]
			command: Command,
		}
		let args = [
			"runtime",
			"import-readiness",
			"--database-growth-bytes",
			"1099511627776",
			"--source-growth-bytes",
			"0",
			"--staging-growth-bytes",
			"30",
		];
		let Command::ImportReadiness { growth } = Runtime::try_parse_from(args)?.command else {
			panic!("expected import-readiness subcommand");
		};
		assert_eq!(growth.database_growth_bytes, MAX_GROWTH_BYTES);
		assert_eq!(growth.source_growth_bytes, 0);
		assert_eq!(growth.staging_growth_bytes, 30);
		assert!(Runtime::try_parse_from(&args[..6]).is_err());
		let mut too_large = args;
		too_large[3] = "1099511627777";
		assert!(Runtime::try_parse_from(too_large).is_err());
		Ok(())
	}
}
