//! Identities that existing databases, backups and archives already contain. SQL
//! and earlier binaries produce the same bytes, so a rename must not change them.
use crate::repository::sha;
use uuid::Uuid;

pub(crate) const BACKUP_DOMAIN: &[u8] = b"edda-commander-backup-v1\0";
pub(crate) const GENERATIONS_V1_DOMAIN: &[u8] = b"edda-commander-generations-v1\0";
pub(crate) const GENERATIONS_V2_DOMAIN: &[u8] = b"edda-commander-generations-v2\0";
pub(crate) const GENERATIONS_V3_DOMAIN: &[u8] = b"edda-commander-generations-v3\0";
pub(crate) const AUTHORITY_TRANSITIONS_DOMAIN: &[u8] = b"edda-authority-transitions-v1\0";
pub(crate) const RESTORE_MARKER_PREFIX: &str = "edda-restore-v1:";

/// The content of the file `.restore-incomplete` in a restored archive.
///
/// A restore writes this file, so that no program uses the copy before
/// [`perform_physical_rebind_with_hook`](crate::perform_physical_rebind_with_hook) has
/// given it an authority of its own. `backup_id` is the ID of the backup.
#[must_use]
pub fn restore_marker(backup_id: Uuid) -> String {
	format!("{RESTORE_MARKER_PREFIX}{backup_id}\n")
}

/// Matches `source_generation` in the commander SQL views.
pub(crate) fn source_generation(profile: Uuid, generation: Uuid) -> String {
	sha(format!("edda-commander-v1:{profile}:{generation}"))
}

#[cfg(test)]
mod tests {
	use super::*;

	// Digests computed outside this crate. A text replacement cannot update them.
	#[test]
	fn hash_domains_keep_their_original_bytes() {
		for (domain, digest) in [
			(
				BACKUP_DOMAIN,
				"1738b7749b02d151f3a55aec5e5c09bebc5f40e1d2d1de792324103ca5cecaff",
			),
			(
				GENERATIONS_V1_DOMAIN,
				"0d7c9d2b5271959ccf3c9090e07d79bffa83d5012280a83aa6d663f0cb5eebaa",
			),
			(
				GENERATIONS_V2_DOMAIN,
				"9675790d53cdeef2de6ceaa45750360c6540b1d789bf6ab2219073f0267b13eb",
			),
			(
				GENERATIONS_V3_DOMAIN,
				"98acbbc9eea2d9c19eda5239a9f8876b25b12813c7f8a4d115829823727ab4c4",
			),
			(
				AUTHORITY_TRANSITIONS_DOMAIN,
				"9fc20db68ae8e9022ffb6ac53a4029073f53c6cf76c2c657f0ef0eecbacb0b69",
			),
		] {
			assert_eq!(sha(domain), digest);
		}
	}

	#[test]
	fn restore_marker_keeps_its_original_bytes() {
		assert_eq!(
			sha(restore_marker(Uuid::from_u128(
				0x1111_1111_1111_4111_8111_1111_1111_1111
			))),
			"b4ae4b283970151c62f4fdbd6e0c5624fad818f9385287ee451d8cbac9694f87"
		);
	}

	#[test]
	fn source_generation_matches_every_sql_definition() {
		let profile = Uuid::from_u128(0x1111_1111_1111_4111_8111_1111_1111_1111);
		let generation = Uuid::from_u128(0x2222_2222_2222_4222_8222_2222_2222_2222);
		let expected = source_generation(profile, generation);
		assert_eq!(
			expected,
			"b2c33721aa2a858f150b651f9b8b79ebd40d81a57396f99c460cdac3d526d6d7"
		);
		for (sql, definitions) in [
			(
				include_str!("../../migrations/0023_commander_metadata.sql"),
				2,
			),
			(
				include_str!("../../migrations/0027_commander_receipt_authority.sql"),
				1,
			),
			(
				include_str!("../../migrations/0028_quarantined_commander_rebind.sql"),
				1,
			),
			(
				include_str!("../../migrations/0032_commander_parser_upgrade.sql"),
				1,
			),
		] {
			let prefixes: Vec<_> = sql
				.split("sha256(convert_to('")
				.skip(1)
				.filter_map(|rest| rest.split_once("'||p.id::text||':'||"))
				.map(|(prefix, _)| prefix)
				.collect();
			assert_eq!(prefixes.len(), definitions);
			for prefix in prefixes {
				assert_eq!(sha(format!("{prefix}{profile}:{generation}")), expected);
			}
		}
	}
}
