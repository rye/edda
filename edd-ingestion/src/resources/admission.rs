//! The receipt that every resource SQL function returns.
use super::Measured;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

/// A refusal can hold only `allowed` and `reason`, so the other fields are optional.
/// `details` keeps every key that Rust does not read, so a printed receipt is complete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceAdmission {
	pub allowed: bool,
	pub reason: String,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub policy_revision: Option<i64>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub database_growth_factor: Option<u64>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub database_bytes: Option<u64>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub high_database_bytes: Option<u64>,
	/// Bytes to remove before the database is back at its low mark.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub target_to_low_bytes: Option<u64>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub observation_max_age_seconds: Option<u32>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub measurement_scope: Option<String>,
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub pressure_latched: Measured<bool>,
	/// A [`Number`] keeps all the decimals that PostgreSQL reports.
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub observation_age_seconds: Measured<Number>,
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub filesystem_available_bytes: Measured<u64>,
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub source_used_bytes: Measured<u64>,
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub staging_used_bytes: Measured<u64>,
	/// Only after a reservation.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub reservation_id: Option<String>,
	/// Only for a renewable reservation.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub renewal_fence: Option<i64>,
	/// Only after a renewal.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub extended: Option<bool>,
	#[serde(flatten)]
	pub details: Map<String, Value>,
}
impl ResourceAdmission {
	/// Database bytes to expect for each source byte. Without a policy there is no
	/// factor to apply, and the refusal itself stops the work.
	///
	/// # Errors
	/// Returns an error if a configured policy reports no factor or one outside 1..128.
	pub fn growth_factor(&self) -> Result<u64> {
		let factor = match self.database_growth_factor {
			Some(factor) => factor,
			None if self.reason == "resource_policy_unconfigured" => 1,
			None => bail!("resource admission receipt has no database growth factor"),
		};
		ensure!(
			(1..=128).contains(&factor),
			"invalid resource database growth factor"
		);
		Ok(factor)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	/// `edda_ingestion.resource_admission` with a policy and an observation.
	const ADMITTED: &str = r#"{"allowed":true,"reason":"resource_available","policy_revision":3,"pressure_latched":false,"database_bytes":8000000,"max_database_bytes":1099511627776,"high_database_bytes":989560464998,"low_database_bytes":659706976665,"target_to_low_bytes":0,"observation_age_seconds":0.12345678901234567890,"observation_max_age_seconds":300,"filesystem_available_bytes":500000000000,"source_used_bytes":1234,"staging_used_bytes":4321,"conservative_reserved_work_bytes":0,"acquisition_reserved_bytes":0,"database_growth_factor":4,"max_source_bytes":1099511627776,"max_staging_bytes":68719476736,"min_free_bytes":1,"wal_temp_backup_reserve_bytes":0,"measurement_scope":"same_host_attested_single_volume","automatic_eviction":false,"filesystem_reclamation_estimate":null,"aggregate_rss_cpu_measured":false}"#;

	fn with(base: &Value, fields: Value) -> Value {
		let mut value = base.clone();
		value
			.as_object_mut()
			.unwrap()
			.append(&mut serde_json::from_value(fields).unwrap());
		value
	}

	#[test]
	fn every_sql_shape_prints_unchanged() {
		let admitted: Value = serde_json::from_str(ADMITTED).unwrap();
		let unmeasured = with(
			&admitted,
			json!({
				"allowed": false,
				"reason": "resource_observation_unknown",
				"pressure_latched": null,
				"observation_age_seconds": null,
				"filesystem_available_bytes": null,
				"source_used_bytes": null,
				"staging_used_bytes": null,
				"measurement_scope": "unknown_or_stale",
			}),
		);
		let reserved = with(
			&admitted,
			json!({
				"reservation_id": "6d3bbf0c-4c1e-4b0a-9a56-3f1f4a2c7e10",
				"reserved_source_bytes": 1024,
				"reservation_seconds": 30,
			}),
		);
		let renewable = with(
			&reserved,
			json!({"renewable": true, "renewal_fence": 0, "overall_seconds": 600}),
		);
		let renewed = with(
			&admitted,
			json!({"renewable": true, "renewal_fence": 1, "extended": true}),
		);
		let cache = with(
			&unmeasured,
			json!({
				"cache_reserved_intent_bytes": 4096,
				"cache_intent_reservation_accounting": "conservative_in_addition_to_pending_work",
			}),
		);
		for shape in [
			json!({"allowed": false, "reason": "resource_policy_unconfigured"}),
			json!({"allowed": false, "reason": "resource_reservation_cap"}),
			admitted,
			unmeasured,
			reserved,
			renewable,
			renewed,
			cache,
		] {
			let text = shape.to_string();
			let receipt: ResourceAdmission = serde_json::from_str(&text).unwrap();
			assert_eq!(serde_json::to_value(&receipt).unwrap().to_string(), text);
			assert_eq!(
				serde_json::from_value::<ResourceAdmission>(shape).unwrap(),
				receipt
			);
		}
	}

	#[test]
	fn growth_factor_defaults_only_without_a_policy() {
		let factor = |value| {
			serde_json::from_value::<ResourceAdmission>(value)
				.unwrap()
				.growth_factor()
		};
		let admitted: Value = serde_json::from_str(ADMITTED).unwrap();
		assert_eq!(factor(admitted.clone()).unwrap(), 4);
		assert_eq!(
			factor(json!({"allowed": false, "reason": "resource_policy_unconfigured"})).unwrap(),
			1
		);
		let mut misspelled = admitted.clone();
		let value = misspelled
			.as_object_mut()
			.unwrap()
			.remove("database_growth_factor")
			.unwrap();
		misspelled["database_growth_facter"] = value;
		assert!(factor(misspelled).is_err());
		assert!(factor(with(&admitted, json!({"database_growth_factor": 129}))).is_err());
	}
}
