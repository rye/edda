use crate::{ArchiveIdentity, ReceiptIntent};
use anyhow::Result;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

/// How far a commander's journal has come, and what is going on with it.
///
/// The [crate documentation](crate#how-far-the-journal-has-come) explains the numbers. In
/// JSON they are decimal text. When this is read from JSON, a missing field is an error,
/// except for `authority_upgrade_pending`. A field without a value is `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptStatus {
	/// The ID of the [`ApiAuthority`](crate::ApiAuthority), or `None` before
	/// [`prepare_api`](crate::prepare_api).
	#[serde(deserialize_with = "nullable")]
	pub authority_id: Option<Uuid>,
	/// The commander:
	/// [`CommanderProfile::profile_id`](crate::CommanderProfile::profile_id).
	pub profile_id: Uuid,
	/// The active generation, or `None` if there is none.
	#[serde(deserialize_with = "nullable")]
	pub generation_id: Option<Uuid>,
	/// Which folder the archive is, or `None` before [`prepare_api`](crate::prepare_api).
	#[serde(deserialize_with = "nullable")]
	pub filesystem: Option<ArchiveIdentity>,
	/// The last *received* record: all from 1 to this one are in the index.
	#[serde(with = "decimal")]
	pub receipt_through: u64,
	/// The last *hashed* record: all from 1 to this one are in the chain of prefix
	/// hashes.
	#[serde(with = "decimal")]
	pub hashed_through: u64,
	/// The highest record in the index, even if records before it are missing.
	#[serde(with = "decimal")]
	pub highest_sequence: u64,
	/// The last *processed* record: all from 1 to this one are in the active checkpoint.
	#[serde(with = "decimal")]
	pub processed_through: u64,
	/// The batch that [`OnlineArchive::append`](crate::OnlineArchive::append) has begun
	/// but not finished. `None` if there is none.
	#[serde(deserialize_with = "nullable")]
	pub pending: Option<ReceiptIntent>,
	/// Whether a parser upgrade was begun and not finished, or a rebind has changed the
	/// authority and was not finished. `None` if
	/// [`setup_parser_upgrade`](crate::setup_parser_upgrade) was not done.
	///
	/// While it is true, the server cannot store records. Repeat the upgrade with the
	/// same plan, or the rebind with the same arguments.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub authority_upgrade_pending: Option<bool>,
}

/// Reads how far the journal of the connection's commander has come.
///
/// # Errors
///
/// Returns an error if there is no commander, or if the query fails or returns something
/// unexpected.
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
