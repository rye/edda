//! The answer of the database to the question whether there is room.
use super::Measured;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

/// Whether the database allows new work now, and the numbers behind the answer.
///
/// Look at [`allowed`](Self::allowed) first: a function that returns this type gives a
/// refusal as `Ok`, and not as an error. A field is missing if it doesn't apply. For example,
/// without a policy there are only `allowed` and `reason`.
///
/// The size of the database is that of the moment of the question. The free space and the
/// size of the directories are from the last [`observe_resources`](super::observe_resources).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceAdmission {
	/// Whether the work may go on.
	pub allowed: bool,
	/// A code for the answer.
	///
	/// Work is allowed with `resource_available`. The refusals are, for example:
	///
	/// | Code | Meaning |
	/// | --- | --- |
	/// | `resource_policy_unconfigured` | There is no policy |
	/// | `resource_observation_unknown` | Nothing was measured since the policy was set, a reservation was released, or a measurement failed |
	/// | `resource_observation_stale` | The last measurement is older than the policy allows |
	/// | `resource_database_host_unverified` | PostgreSQL has restarted since the last measurement |
	/// | `resource_reservation_expired` | A reservation has run out, and nobody has released it |
	/// | `resource_reservation_cap` | There are already as many reservations as the policy allows |
	/// | `resource_database_high` | The database would reach its high mark |
	/// | `resource_pressure_latched` | A limit was reached earlier, and the database is not yet below its low mark |
	/// | `resource_source_cap`, `resource_staging_cap` | The source or the staging directory would become too large |
	/// | `resource_disk_headroom` | Too little space would stay free on the volume |
	pub reason: String,
	/// The revision of the policy that was applied.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub policy_revision: Option<i64>,
	/// [`ResourcePolicy::database_growth_factor`](super::ResourcePolicy::database_growth_factor).
	#[serde(skip_serializing_if = "Option::is_none")]
	pub database_growth_factor: Option<u64>,
	/// The size of the database in bytes, at the time of the question.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub database_bytes: Option<u64>,
	/// The high mark of the database in bytes:
	/// [`high_percent`](super::ResourcePolicy::high_percent) of the largest allowed size.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub high_database_bytes: Option<u64>,
	/// How many bytes the database is over its low mark, or 0.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub target_to_low_bytes: Option<u64>,
	/// [`ResourcePolicy::observation_max_age_seconds`](super::ResourcePolicy::observation_max_age_seconds).
	#[serde(skip_serializing_if = "Option::is_none")]
	pub observation_max_age_seconds: Option<u32>,
	/// `same_host_attested_single_volume` if the last measurement is valid and recent enough,
	/// and otherwise `unknown_or_stale`.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub measurement_scope: Option<String>,
	/// Whether a limit was reached at the last measurement, or at an earlier one and the
	/// database has not come down to its low mark since. See
	/// [`ResourcePolicy::low_percent`](super::ResourcePolicy::low_percent).
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub pressure_latched: Measured<bool>,
	/// How old the last measurement is, in seconds.
	///
	/// A [`Number`] keeps all the decimals that PostgreSQL reports.
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub observation_age_seconds: Measured<Number>,
	/// The free space on the volume, in bytes.
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub filesystem_available_bytes: Measured<u64>,
	/// The size of all files under the source root, in bytes.
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub source_used_bytes: Measured<u64>,
	/// The size of all files under the staging root, in bytes.
	#[serde(default, skip_serializing_if = "Measured::is_absent")]
	pub staging_used_bytes: Measured<u64>,
	/// The ID of the reservation that was made. `None` in an answer that made none.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub reservation_id: Option<String>,
	/// How often the reservation was extended. Only in answers about a renewable reservation.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub renewal_fence: Option<i64>,
	/// Whether the renewal extended the reservation. Only in the answer to a renewal.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub extended: Option<bool>,
	/// All other keys of the answer, for example `low_database_bytes` and `max_source_bytes`.
	///
	/// So JSON written from this value has all that the database said.
	#[serde(flatten)]
	pub details: Map<String, Value>,
}
impl ResourceAdmission {
	/// How many bytes the database is expected to grow for each byte of a source.
	///
	/// Without a policy it is 1, and then `allowed` is false anyway.
	///
	/// # Errors
	///
	/// Returns an error if the answer has no factor although there is a policy, or the factor
	/// is not in 1 to 128.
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
		factor(misspelled).unwrap_err();
		factor(with(&admitted, json!({"database_growth_factor": 129}))).unwrap_err();
	}
}
