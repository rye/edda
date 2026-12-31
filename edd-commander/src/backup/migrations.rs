//! The migrations of this crate, and which of its tables exist after them.
use super::BackupMigration;
use crate::repository::sha;
use anyhow::{Result, ensure};
use sqlx::{PgConnection, Row};

/// Every migration in the order in which they are done, with its number and its SQL text.
pub(super) const MIGRATIONS: [(i32, &str); 11] = [
	(
		23,
		include_str!("../../../migrations/0023_commander_metadata.sql"),
	),
	(
		24,
		include_str!("../../../migrations/0024_commander_service_profile.sql"),
	),
	(
		27,
		include_str!("../../../migrations/0027_commander_receipt_authority.sql"),
	),
	(
		28,
		include_str!("../../../migrations/0028_quarantined_commander_rebind.sql"),
	),
	(
		30,
		include_str!("../../../migrations/0030_commander_checkpoint_lifecycle.sql"),
	),
	(
		31,
		include_str!("../../../migrations/0031_commander_abandoned_builds.sql"),
	),
	(
		32,
		include_str!("../../../migrations/0032_commander_parser_upgrade.sql"),
	),
	(
		35,
		include_str!("../../../migrations/0035_commander_expanded_parser.sql"),
	),
	(
		55,
		include_str!("../../../migrations/0055_commander_material_neutral_parser.sql"),
	),
	(
		86,
		include_str!("../../../migrations/0086_commander_material_spend_parser.sql"),
	),
	(
		90,
		include_str!("../../../migrations/0090_several_commanders.sql"),
	),
];

/// How far a database is set up.
///
/// Each step needs the ones before it. So `setup >= Setup::GenerationAbort` tells whether
/// the tables of that step exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Setup {
	/// [`migrate`](crate::migrate), without which there is nothing to back up.
	Basic,
	/// The table for rebinds. The first rebind creates it, or else the next step does.
	PhysicalRebind,
	/// [`setup_generation_lifecycle`](crate::setup_generation_lifecycle).
	GenerationLifecycle,
	/// [`setup_generation_abort`](crate::setup_generation_abort).
	GenerationAbort,
	/// [`setup_parser_upgrade`](crate::setup_parser_upgrade), for one parser or more.
	ParserUpgrade,
	/// [`setup_several_commanders`](crate::setup_several_commanders).
	SeveralCommanders,
}

impl Setup {
	/// The last step that is among `migrations`. They must be [valid](are_valid), because
	/// this does not look for the steps before it.
	pub(super) fn of(migrations: &[BackupMigration]) -> Self {
		[
			(90, Self::SeveralCommanders),
			(32, Self::ParserUpgrade),
			(31, Self::GenerationAbort),
			(30, Self::GenerationLifecycle),
			(28, Self::PhysicalRebind),
		]
		.into_iter()
		.find(|(version, _)| migrations.iter().any(|done| done.version == *version))
		.map_or(Self::Basic, |(_, setup)| setup)
	}

	/// The [version](super::BackupSnapshot::version) of a snapshot of such a database.
	pub(super) fn snapshot_version(self) -> u32 {
		match self {
			Self::Basic | Self::PhysicalRebind => 1,
			Self::GenerationLifecycle => 2,
			Self::GenerationAbort => 3,
			Self::ParserUpgrade | Self::SeveralCommanders => 4,
		}
	}
}

/// Whether these are the first of [`MIGRATIONS`], in order and with the same SQL text, and
/// at least those of [`Setup::Basic`].
pub(super) fn are_valid(migrations: &[BackupMigration]) -> bool {
	(3..=MIGRATIONS.len()).contains(&migrations.len())
		&& migrations
			.iter()
			.zip(&MIGRATIONS)
			.all(|(done, (version, sql))| done.version == *version && done.sha256 == sha(sql))
}

/// The migrations that the database has on record, if they are valid.
pub(super) async fn read(db: &mut PgConnection) -> Result<Vec<BackupMigration>> {
	let migrations: Vec<BackupMigration> = sqlx::query(
		"SELECT version,sha256 FROM edda_commander.schema_migration \
		ORDER BY version LIMIT $1",
	)
	// One more than there can be, to notice an unknown one.
	.bind(i64::try_from(MIGRATIONS.len() + 1)?)
	.fetch_all(db)
	.await?
	.into_iter()
	.map(|row| BackupMigration {
		version: row.get("version"),
		sha256: row.get("sha256"),
	})
	.collect();
	ensure!(
		are_valid(&migrations),
		"unsupported commander backup migration inventory/checksum"
	);
	Ok(migrations)
}
