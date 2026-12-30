use crate::{ArchiveIdentity, ReceiptIntent};
use anyhow::Result;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

/// The answer of `edda_commander.receipt_status()`.
///
/// A null value is `None`, but an absent key is an error. Otherwise a renamed
/// key would read as "nothing pending" or "not bound yet".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptStatus {
	#[serde(deserialize_with = "nullable")]
	pub authority_id: Option<Uuid>,
	pub profile_id: Uuid,
	#[serde(deserialize_with = "nullable")]
	pub generation_id: Option<Uuid>,
	#[serde(deserialize_with = "nullable")]
	pub filesystem: Option<ArchiveIdentity>,
	/// End of the received range that starts at sequence 1.
	#[serde(with = "decimal")]
	pub receipt_through: u64,
	/// End of the range covered by the chained prefix hash.
	#[serde(with = "decimal")]
	pub hashed_through: u64,
	/// Highest received sequence, including those after a gap.
	#[serde(with = "decimal")]
	pub highest_sequence: u64,
	/// End of the range applied to the active checkpoint.
	#[serde(with = "decimal")]
	pub processed_through: u64,
	#[serde(deserialize_with = "nullable")]
	pub pending: Option<ReceiptIntent>,
	/// Absent until the parser upgrade migration is installed.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub authority_upgrade_pending: Option<bool>,
}

/// Reads how far the records are received and applied, and what is pending.
///
/// # Errors
///
/// Returns an error if the status cannot be read or does not have the expected keys and types.
pub async fn receipt_status(db: &mut PgConnection) -> Result<ReceiptStatus> {
	let value: Value = sqlx::query_scalar("SELECT edda_commander.receipt_status()")
		.fetch_one(db)
		.await?;
	Ok(serde_json::from_value(value)?)
}

/// Naming a deserializer stops serde from reading an absent key as `None`.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
	deserializer: D,
) -> Result<Option<T>, D::Error> {
	Option::deserialize(deserializer)
}

/// Sequences are decimal strings, because they can exceed what a JSON number
/// holds exactly.
mod decimal {
	use serde::{Deserialize, Deserializer, Serializer, de::Error};

	#[expect(
		clippy::trivially_copy_pass_by_ref,
		reason = "serde passes fields by reference"
	)]
	pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.collect_str(value)
	}
	pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
		String::deserialize(deserializer)?
			.parse()
			.map_err(D::Error::custom)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn unbound() -> Value {
		json!({
			"authority_id": null,
			"profile_id": Uuid::from_u128(1),
			"generation_id": null,
			"filesystem": null,
			"receipt_through": "0",
			"hashed_through": "0",
			"highest_sequence": u64::MAX.to_string(),
			"processed_through": "0",
			"pending": null,
		})
	}

	fn pending() -> Value {
		let mut value = unbound();
		value["authority_id"] = json!(Uuid::from_u128(2));
		value["generation_id"] = json!(Uuid::from_u128(3));
		value["filesystem"] =
			json!({"root_device":1,"root_inode":u64::MAX,"lock_device":1,"lock_inode":3});
		value["authority_upgrade_pending"] = json!(false);
		value["pending"] = json!({
			"token": Uuid::from_u128(4),
			"artifact": {"kind":"batch","key":"a.json","sha256":"b","bytes":10,"records":1},
			"records": [{"sequence":"1","event_id":"c","file_id_hex":"64","byte_offset":"0",
				"received_at_unix":"100","raw_bytes":5,"record_sha256":"e","record_index":0}],
		});
		value
	}

	#[test]
	fn a_status_is_written_as_it_was_read() {
		for value in [unbound(), pending()] {
			let status: ReceiptStatus = serde_json::from_value(value.clone()).unwrap();
			assert_eq!(serde_json::to_value(&status).unwrap(), value);
		}
	}

	#[test]
	fn an_absent_key_is_an_error_and_not_an_empty_answer() {
		for key in unbound().as_object().unwrap().keys() {
			let mut value = unbound();
			value.as_object_mut().unwrap().remove(key);
			let error = serde_json::from_value::<ReceiptStatus>(value).unwrap_err();
			assert!(error.to_string().contains(key), "{key}: {error}");
		}
	}
}
