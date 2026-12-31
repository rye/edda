use super::{migrations::MIGRATIONS, *};
use crate::ArchiveIdentity;
use edd_commander_state::CheckpointBounds;
use std::sync::LazyLock;
use uuid::Uuid;

/// All migrations as a database has them on record.
static ALL_MIGRATIONS: LazyLock<Vec<BackupMigration>> = LazyLock::new(|| {
	MIGRATIONS
		.iter()
		.map(|(version, sql)| BackupMigration {
			version: *version,
			sha256: sha(sql),
		})
		.collect()
});

/// A valid snapshot of three records in two files, from a database with the first
/// `migrations` migrations.
fn snapshot(migrations: usize) -> BackupSnapshot {
	let profile = CommanderProfile {
		profile_id: Uuid::from_u128(1),
		commander_id: "commander".parse().unwrap(),
		collector_id: "collector".parse().unwrap(),
		stream_id: "stream".into(),
		max_history_records: 1000,
		max_raw_bytes: 10_000_000,
		max_archive_bytes: 20_000_000,
		max_artifacts: 100,
		checkpoint: CheckpointBounds {
			max_bytes: 1_048_576,
			max_material_items_per_category: 512,
			max_material_name_bytes: 128,
			max_exploration_systems: 128,
			max_exploration_bodies_per_system: 128,
			max_warning_codes: 64,
		},
	};
	let (lifecycle, aborts, upgrades) = (migrations >= 5, migrations >= 6, migrations >= 7);
	BackupSnapshot {
		version: 1 + u32::from(lifecycle) + u32::from(aborts) + u32::from(upgrades),
		authority: ApiAuthority {
			version: 1,
			profile_id: profile.profile_id,
			authority_id: Uuid::from_u128(2),
			generation_id: Uuid::from_u128(3),
			filesystem: ArchiveIdentity {
				root_device: 1,
				root_inode: 2,
				lock_device: 1,
				lock_inode: 3,
			},
		},
		profile,
		roles: CommanderRoles::default(),
		migrations: ALL_MIGRATIONS[..migrations].to_vec(),
		indexed_records: 3,
		raw_bytes: 300,
		artifacts: 2,
		archive_bytes: 400,
		receipt_through: "3".into(),
		highest_sequence: "3".into(),
		hashed_through: "3".into(),
		prefix_sha256: sha("prefix"),
		generation_count: 3,
		generation_policy: lifecycle.then(|| GenerationPolicy {
			version: 1,
			revision: 1,
			configured: true,
			resident_limit: 4,
			metadata_limit: 128,
			sha256: sha("policy"),
		}),
		resident_generation_count: lifecycle.then_some(if aborts { 1 } else { 2 }),
		pruned_checkpoint_count: lifecycle.then_some(1),
		aborted_generation_count: aborts.then_some(1),
		authority_transition_count: upgrades.then_some(2),
		authority_transitions_sha256: upgrades.then(|| sha("transitions")),
		metadata_sha256: sha("metadata"),
		extent_sha256: sha("extents"),
		generations_sha256: sha("generations"),
	}
}

/// The error for the snapshot after `change`.
fn refused(migrations: usize, change: impl FnOnce(&mut BackupSnapshot)) -> String {
	let mut changed = snapshot(migrations);
	change(&mut changed);
	changed.validate().unwrap_err().to_string()
}

const INVALID: &str = "invalid bounded commander backup snapshot";

#[test]
fn a_snapshot_is_valid_after_every_setup() {
	for migrations in 3..=MIGRATIONS.len() {
		snapshot(migrations).validate().unwrap();
	}
	assert_eq!(refused(3, |s| s.migrations.truncate(2)), INVALID);
	assert_eq!(refused(3, |s| s.migrations.swap(0, 1)), INVALID);
	assert_eq!(
		refused(3, |s| s.migrations[0].sha256 = sha("other")),
		INVALID
	);
	// A migration in the middle is missing.
	assert_eq!(refused(11, |s| drop(s.migrations.remove(5))), INVALID);
}

#[test]
fn the_version_and_the_optional_parts_follow_from_the_migrations() {
	for migrations in 3..=MIGRATIONS.len() {
		let right = snapshot(migrations).version;
		for wrong in (0..=5).filter(|version| *version != right) {
			assert_eq!(refused(migrations, |s| s.version = wrong), INVALID);
		}
		// Everything fits together, but for another set of migrations.
		for other in 3..=MIGRATIONS.len() {
			let mut mixed = snapshot(other);
			mixed.migrations = snapshot(migrations).migrations;
			assert_eq!(mixed.validate().is_ok(), mixed.version == right);
		}
	}
	assert_eq!(refused(11, |s| s.generation_policy = None), INVALID);
	assert_eq!(refused(11, |s| s.resident_generation_count = None), INVALID);
	assert_eq!(refused(11, |s| s.pruned_checkpoint_count = None), INVALID);
	assert_eq!(refused(11, |s| s.aborted_generation_count = None), INVALID);
	assert_eq!(
		refused(11, |s| s.authority_transition_count = None),
		INVALID
	);
	assert_eq!(
		refused(11, |s| s.authority_transitions_sha256 = None),
		INVALID
	);
}

#[test]
fn an_invalid_policy_has_its_own_error() {
	let error = refused(11, |s| {
		s.generation_policy.as_mut().unwrap().resident_limit = 5;
		s.version = 0;
	});
	assert_eq!(error, "invalid finite commander generation policy");
}

#[test]
fn counts_and_identities_must_fit_together() {
	let changes: [fn(&mut BackupSnapshot); 34] = [
		|s| s.generation_count = 4,
		|s| s.resident_generation_count = Some(0),
		|s| s.pruned_checkpoint_count = Some(128),
		|s| s.aborted_generation_count = Some(128),
		|s| s.generation_policy.as_mut().unwrap().metadata_limit = 2,
		|s| s.authority_transition_count = Some(3),
		|s| s.authority_transitions_sha256 = Some("x".into()),
		|s| s.authority.version = 2,
		|s| s.authority.profile_id = Uuid::from_u128(9),
		|s| s.authority.authority_id = Uuid::nil(),
		|s| s.authority.generation_id = Uuid::nil(),
		|s| s.authority.filesystem.lock_device = 2,
		|s| s.authority.filesystem.root_inode = 0,
		|s| s.authority.filesystem.lock_inode = 0,
		|s| s.profile.max_history_records = 2,
		|s| s.profile.max_raw_bytes = 299,
		|s| s.profile.max_artifacts = 1,
		|s| s.profile.max_archive_bytes = 399,
		|s| s.indexed_records = 0,
		|s| s.indexed_records = u64::MAX,
		|s| s.raw_bytes = 0,
		|s| s.raw_bytes = 2,
		|s| s.raw_bytes = 3 * 1_048_576 + 1,
		|s| s.artifacts = 0,
		|s| s.artifacts = u64::MAX,
		|s| s.archive_bytes = 0,
		|s| s.archive_bytes = 299,
		|s| s.archive_bytes = 2 * 8_388_608 + 1,
		|s| s.receipt_through = "03".into(),
		|s| s.highest_sequence = "4".into(),
		|s| s.hashed_through = "2".into(),
		|s| s.prefix_sha256 = sha("prefix").to_uppercase(),
		|s| s.metadata_sha256.truncate(63),
		|s| s.extent_sha256 = String::new(),
	];
	for (index, change) in changes.into_iter().enumerate() {
		assert_eq!(refused(11, change), INVALID, "change {index}");
	}
	assert_eq!(refused(11, |s| s.generations_sha256.push('0')), INVALID);
	// More records than fit in the files.
	let too_many = |s: &mut BackupSnapshot| {
		s.indexed_records = 513;
		s.raw_bytes = 600;
		s.archive_bytes = 700;
		for through in [
			&mut s.receipt_through,
			&mut s.highest_sequence,
			&mut s.hashed_through,
		] {
			*through = "513".into();
		}
	};
	assert_eq!(refused(11, too_many), INVALID);
}

#[test]
fn an_empty_archive_has_no_prefix_hash() {
	let empty = |s: &mut BackupSnapshot| {
		(s.indexed_records, s.raw_bytes) = (0, 0);
		(s.artifacts, s.archive_bytes) = (0, 0);
		for through in [
			&mut s.receipt_through,
			&mut s.highest_sequence,
			&mut s.hashed_through,
		] {
			*through = "0".into();
		}
	};
	assert_eq!(refused(3, empty), INVALID);
	let mut valid = snapshot(3);
	empty(&mut valid);
	valid.prefix_sha256 = "0".repeat(64);
	valid.validate().unwrap();
}
