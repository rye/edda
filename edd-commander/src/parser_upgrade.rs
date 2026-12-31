//! Explicit corrected-parser activation under one physical archive authority.
//! Its reviewed metadata intent quarantines normal opens until SQL, immutable
//! history and the authority marker agree durably. Raw records never move.
use crate::archive::read_file;
use crate::backup::AuditMode;
use crate::commanders::WriterLock;
use crate::online::{bounded_json, publish};
use crate::states::ChangeState;
use crate::{ApiAuthority, BackupSnapshot, GenerationPolicyFence, RebindLimits};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	fs::{self, File},
	path::{Path, PathBuf},
	time::{Duration, Instant},
};
use uuid::Uuid;
const MIGRATIONS: [(i32, &str); 4] = [
	(
		32,
		include_str!("../../migrations/0032_commander_parser_upgrade.sql"),
	),
	(
		35,
		include_str!("../../migrations/0035_commander_expanded_parser.sql"),
	),
	(
		55,
		include_str!("../../migrations/0055_commander_material_neutral_parser.sql"),
	),
	(
		86,
		include_str!("../../migrations/0086_commander_material_spend_parser.sql"),
	),
];
const INTENT: &str = ".commander-upgrade-intent";
const SCRATCH: &str = ".commander-upgrade-authority.pending";
/// A change to another active generation, usually one with a newer parser, as
/// [`plan_parser_upgrade`] prepared it.
///
/// Look above all at the versions and at `through`, then give it to
/// [`perform_parser_upgrade`] unchanged. It describes the situation in which it was made.
/// If anything is different when it is carried out, for example because records were
/// processed, it is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParserUpgradePlan {
	/// The version of this format. Always 1.
	pub version: u32,
	/// A random ID of this upgrade.
	pub operation_id: Uuid,
	/// The authority that applies now, with the generation that is active now.
	pub previous: ApiAuthority,
	/// The authority that will apply, with the generation that will be active.
	pub next: ApiAuthority,
	/// The last record of the journal, as a decimal number. Both generations end there.
	pub through: String,
	/// The [prefix hash](crate::Locator::prefix_sha256) of that record.
	pub prefix_sha256: String,
	/// The SHA-256 of the present checkpoint, in lowercase hexadecimal.
	pub previous_state_sha256: String,
	/// The SHA-256 of the next generation's checkpoint, in lowercase hexadecimal.
	pub target_state_sha256: String,
	/// The parser version of the generation that is active now.
	pub previous_parser: u32,
	/// The reducer version of the generation that is active now.
	pub previous_reducer: u32,
	/// The parser version of the next generation. It is not lower than `previous_parser`.
	pub target_parser: u32,
	/// The reducer version of the next generation. An upgrade cannot change it.
	pub target_reducer: u32,
	/// How many generations there are, including both of these.
	pub generation_count: u32,
	/// A digest of the stored profile, in lowercase hexadecimal.
	pub profile_sha256: String,
	/// A digest of the stored role names, in lowercase hexadecimal.
	pub roles_sha256: String,
	/// Which [policy](crate::GenerationPolicy) applied.
	pub policy_fence: GenerationPolicyFence,
	/// How many records the index has.
	pub indexed_records: u64,
	/// The size of all journal lines together, in bytes.
	pub raw_bytes: u64,
	/// How many archive files the index has.
	pub artifacts: u64,
	/// The size of these files together, in bytes.
	pub archive_bytes: u64,
	/// A digest of the plan, in lowercase hexadecimal. The database computes it, and
	/// refuses a plan that was changed.
	pub sha256: String,
}
/// What [`perform_parser_upgrade`] has done so far, in this order.
///
/// It can be interrupted after any of these. Until `IntentCleared` the archive cannot be
/// used, and the same plan has to be carried out again to finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParserUpgradeStage {
	/// The plan is written to a file in the archive.
	IntentSynced,
	/// The plan is also in the database. The old authority still applies.
	Prepared,
	/// The database has the new authority, and the next generation is active.
	Applied,
	/// The archive has the new authority too.
	AuthoritySynced,
	/// The archive and the database were compared once more, and fit together.
	Verified,
	/// The file from the first stage is deleted, so that the archive can be used.
	IntentCleared,
}
/// What a finished parser upgrade changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParserUpgradeOutcome {
	/// The ID from the plan.
	pub operation_id: Uuid,
	/// The new authority. The server needs it in its settings.
	pub authority: ApiAuthority,
	/// The name of the new generation in the database's views, as
	/// [`RebindOutcome::source_generation`](crate::RebindOutcome::source_generation)
	/// describes.
	pub source_generation: String,
	/// The last record in its checkpoint, as a decimal number.
	pub processed_through: String,
	/// Whether a server was started. Always `false`: that is up to the operator.
	pub services_activated: bool,
	/// Whether the same plan was already finished before, so that this call changed
	/// nothing.
	pub coalesced: bool,
}
impl ParserUpgradePlan {
	/// Checks that the fields fit together, and that this program supports the versions.
	/// It does not ask the database whether the plan is still true, and does not compute
	/// the digest again.
	///
	/// # Errors
	///
	/// Returns an error if a field is not valid, or if a version is not supported.
	pub fn validate(&self) -> Result<()> {
		edd_commander_state::require_supported_versions(
			self.previous_parser,
			self.previous_reducer,
		)?;
		ensure!(
			self.version == 1
				&& !self.operation_id.is_nil()
				&& matches!(
					self.target_parser,
					edd_commander_state::CORRECTED_PARSER_VERSION
						| edd_commander_state::EXPANDED_PARSER_VERSION
						| edd_commander_state::MATERIAL_NEUTRAL_PARSER_VERSION
						| edd_commander_state::MATERIAL_SPEND_PARSER_VERSION
				)
				&& self.target_parser >= self.previous_parser
				&& self.target_reducer == edd_commander_state::REDUCER_VERSION
				&& self.previous.version == 1
				&& self.next.version == 1
				&& self.previous.profile_id == self.next.profile_id
				&& self.previous.authority_id != self.next.authority_id
				&& self.previous.generation_id != self.next.generation_id
				&& self.previous.filesystem == self.next.filesystem
				&& !self.next.authority_id.is_nil()
				&& !self.next.generation_id.is_nil()
				&& (2..=128).contains(&self.generation_count)
				&& self.through.parse::<u64>()?.to_string() == self.through
				&& self.through == self.indexed_records.to_string()
				&& [
					&self.prefix_sha256,
					&self.previous_state_sha256,
					&self.target_state_sha256,
					&self.profile_sha256,
					&self.roles_sha256,
					&self.policy_fence.sha256,
					&self.sha256
				]
				.iter()
				.all(|s| crate::generation_lifecycle::digest(s)),
			"invalid finite parser upgrade plan"
		);
		bounded_json(self, 16384)?;
		Ok(())
	}
	fn matches(&self, s: &BackupSnapshot, applied: bool) -> Result<()> {
		ensure!(
			s.authority
				== if applied {
					self.next.clone()
				} else {
					self.previous.clone()
				}
				&& s.generation_count == self.generation_count
				&& s.receipt_through == self.through
				&& s.prefix_sha256 == self.prefix_sha256
				&& s.indexed_records == self.indexed_records
				&& s.raw_bytes == self.raw_bytes
				&& s.artifacts == self.artifacts
				&& s.archive_bytes == self.archive_bytes
				&& s.generation_policy
					.as_ref()
					.is_some_and(|p| p.fence() == self.policy_fence),
			"parser upgrade archive/policy proof changed"
		);
		Ok(())
	}
	fn outcome(&self, coalesced: bool) -> ParserUpgradeOutcome {
		ParserUpgradeOutcome {
			operation_id: self.operation_id,
			authority: self.next.clone(),
			source_generation: crate::identity::source_generation(
				self.next.profile_id,
				self.next.generation_id,
			),
			processed_through: self.through.clone(),
			services_activated: false,
			coalesced,
		}
	}
}
async fn installed(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_commander.schema_migration WHERE version=32)",
	)
	.fetch_one(db)
	.await?)
}
async fn port(db: &mut PgConnection, sql: &'static str, arg: Value) -> Result<Value> {
	let mut tx = db.begin().await?;
	let result = async {
		crate::repository::lock(&mut tx).await?;
		sqlx::query("SET LOCAL synchronous_commit=on")
			.execute(&mut *tx)
			.await?;
		Ok::<_, anyhow::Error>(
			sqlx::query_scalar(sql)
				.bind(arg)
				.fetch_one(&mut *tx)
				.await?,
		)
	}
	.await;
	match result {
		Ok(v) => {
			tx.commit().await?;
			Ok(v)
		}
		Err(e) => {
			tx.rollback().await?;
			Err(e)
		}
	}
}
async fn acquire(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<(PathBuf, File, WriterLock)> {
	edd_pg_session::ensure_idle_connection(db).await?;
	limits.validate()?;
	crate::rebind::operator(db).await?;
	let (root, held) = crate::rebind::root_lock(path)?;
	let lock = WriterLock::try_acquire(db)
		.await?
		.context("another writer session prevents parser upgrade")?;
	Ok((root, held, lock))
}
fn remaining(start: Instant, limits: &RebindLimits) -> Result<u32> {
	let left = Duration::from_secs(u64::from(limits.max_seconds))
		.checked_sub(start.elapsed())
		.filter(|left| !left.is_zero())
		.context("parser upgrade audit budget exhausted")?;
	Ok(u32::try_from(left.as_secs().max(1))?)
}
async fn audit(
	db: &mut PgConnection,
	root: &Path,
	held: &File,
	limits: &RebindLimits,
	start: Instant,
	intent: Option<&[u8]>,
) -> Result<BackupSnapshot> {
	let limits = RebindLimits {
		max_seconds: remaining(start, limits)?,
		..limits.clone()
	};
	let mode = match intent {
		Some(intent) => AuditMode::Upgrading { intent },
		None => AuditMode::Current,
	};
	crate::backup::verify_archive(db, root, held, &limits, mode).await
}
/// Prepares the database for changes of the parser.
///
/// It is needed once, after [`setup_generation_abort`](crate::setup_generation_abort),
/// and again when a new version of Eddington has a new parser. If nothing is missing, it
/// changes nothing. It is an [audited operation](crate#audited-operations) on the archive
/// in `path`.
///
/// The result is a JSON report, with the supported parser versions. The authority stays
/// the same.
///
/// # Errors
///
/// Returns an error if a requirement of an audited operation is not met, if the earlier
/// setup is missing, or if the database cannot be changed.
pub async fn setup_parser_upgrade(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
) -> Result<Value> {
	let (root, held, lock) = acquire(db, path, limits).await?;
	let start = Instant::now();
	let result = async {
		let before = audit(db, &root, &held, limits, start, None).await?;
		before.authority.verify_archive(&root, &held)?;
		ensure!(
			before.migrations.iter().any(|m| m.version == 31),
			"explicit lifecycle31 setup is required before parser upgrade setup"
		);
		let mut tx = db.begin().await?;
		let result = async {
			crate::repository::lock(&mut tx).await?;
			sqlx::raw_sql("SET LOCAL synchronous_commit=on;SET LOCAL TimeZone='UTC'")
				.execute(&mut *tx)
				.await?;
			sqlx::query("SELECT edda_commander.generation_assert_operator()")
				.execute(&mut *tx)
				.await?;
			for (version, migration) in MIGRATIONS {
				let prior: Option<String> = sqlx::query_scalar(
					"SELECT sha256 FROM edda_commander.schema_migration WHERE version=$1",
				)
				.bind(version)
				.fetch_optional(&mut *tx)
				.await?;
				let hash = crate::repository::sha(migration);
				if let Some(prior) = prior {
					ensure!(prior == hash, "parser upgrade migration checksum differs");
				} else {
					sqlx::raw_sql(migration).execute(&mut *tx).await?;
					sqlx::query("INSERT INTO edda_commander.schema_migration VALUES($1,$2)")
						.bind(version)
						.bind(hash)
						.execute(&mut *tx)
						.await?;
				}
			}
			Ok::<_, anyhow::Error>(())
		}
		.await;
		match result {
			Ok(()) => tx.commit().await?,
			Err(e) => {
				tx.rollback().await?;
				return Err(e);
			}
		}
		let after = audit(db, &root, &held, limits, start, None).await?;
		ensure!(
			before.authority == after.authority && before.prefix_sha256 == after.prefix_sha256,
			"parser setup changed active authority"
		);
		Ok(json!({
			"status":"parser_upgrade_ready",
			"authority":after.authority,
			"supported_parser_versions":[1,2,3,4,5],
			"default_parser_version":1,
			"authority_transition_count":after.authority_transition_count,
			"services_activated":false
		}))
	}
	.await;
	lock.release(db, result).await
}
/// Plans to make `generation` the active one. It changes nothing yet.
///
/// Create the generation with [`new_generation`](crate::new_generation) and move it to
/// the end of the journal with [`replay_generation`](crate::replay_generation) before.
/// Its parser must be version 2 or later, and not older than the present one. It can be
/// the same version. This is an [audited operation](crate#audited-operations) on the
/// archive in `path`.
///
/// # Errors
///
/// Returns an error if the generation does not qualify, if [`setup_parser_upgrade`] was
/// not done, or if a requirement of an audited operation is not met.
pub async fn plan_parser_upgrade(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	generation: Uuid,
) -> Result<ParserUpgradePlan> {
	let (root, held, lock) = acquire(db, path, limits).await?;
	let start = Instant::now();
	let result = async {
		ensure!(
			installed(db).await?,
			"explicit parser upgrade setup32 is required"
		);
		let before = audit(db, &root, &held, limits, start, None).await?;
		before.authority.verify_archive(&root, &held)?;
		let plan: ParserUpgradePlan = serde_json::from_value(
			port(
				db,
				"SELECT \
				edda_commander.parser_upgrade_plan(($1->>'generation_id')::pg_catalog.uuid)",
				json!({"generation_id":generation}),
			)
			.await?,
		)?;
		plan.validate()?;
		plan.matches(&before, false)?;
		Ok(plan)
	}
	.await;
	lock.release(db, result).await
}
/// Changes to the next generation of a plan, and creates a new authority.
///
/// If it is interrupted or fails, call it again with the same plan, and it goes on. After
/// it is finished, the server needs the new authority in its settings. The old generation
/// is retired.
///
/// It is an [audited operation](crate#audited-operations) on the archive in `path`.
///
/// # Errors
///
/// Returns an error, for example, if
///
/// - the plan is invalid, or something has changed since it was made,
/// - another parser upgrade is not finished,
/// - a requirement of an audited operation is not met.
pub async fn perform_parser_upgrade(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &ParserUpgradePlan,
) -> Result<ParserUpgradeOutcome> {
	perform_parser_upgrade_with_hook(db, path, limits, plan, |_| Ok(())).await
}
/// Like [`perform_parser_upgrade`], but calls `hook` after each [`ParserUpgradeStage`].
///
/// This is for tests of a crash. If `hook` returns an error, the call stops there.
///
/// # Errors
///
/// Returns an error if `hook` does, or for the same reasons as `perform_parser_upgrade`.
#[expect(
	clippy::too_many_lines,
	reason = "The upgrade fence, inactive replay and activation have an explicit recovery order"
)]
pub async fn perform_parser_upgrade_with_hook<F>(
	db: &mut PgConnection,
	path: &Path,
	limits: &RebindLimits,
	plan: &ParserUpgradePlan,
	mut hook: F,
) -> Result<ParserUpgradeOutcome>
where
	F: FnMut(ParserUpgradeStage) -> Result<()>,
{
	plan.validate()?;
	let (root, held, lock) = acquire(db, path, limits).await?;
	let start = Instant::now();
	let result = async {
		plan.next.verify_archive(&root, &held)?;
		ensure!(
			installed(db).await?,
			"explicit parser upgrade setup32 is required"
		);
		let bytes = bounded_json(plan, 16384)?;
		let saved: Option<Value> = sqlx::query_scalar(
			"SELECT pg_catalog.to_jsonb(u) \
			FROM edda_commander.parser_upgrade u WHERE singleton",
		)
		.fetch_optional(&mut *db)
		.await?;
		let exists = !edd_files::entry_absent(&root.join(INTENT))?;
		if exists {
			ensure!(
				read_file(&root.join(INTENT), 16384)? == bytes,
				"parser upgrade filesystem intent differs from reviewed plan"
			);
		} else {
			if let Some(saved) = &saved
				&& saved["intent"] == serde_json::to_value(plan)?
			{
				ensure!(
					ChangeState::of(saved) == Some(ChangeState::Verified),
					"pending SQL parser upgrade is missing its filesystem intent"
				);
				let snapshot = audit(db, &root, &held, limits, start, None).await?;
				ensure!(
					snapshot.authority == plan.next,
					"completed parser upgrade was superseded"
				);
				plan.next.verify_archive(&root, &held)?;
				return Ok(plan.outcome(true));
			}
			ensure!(
				saved
					.as_ref()
					.is_none_or(|s| ChangeState::of(s) == Some(ChangeState::Verified)),
				"another SQL parser upgrade is pending"
			);
			let before = audit(db, &root, &held, limits, start, None).await?;
			plan.matches(&before, false)?;
			plan.previous.verify_archive(&root, &held)?;
			// The SQL proof checks the reviewed digest before publishing quarantine.
			port(
				db,
				"SELECT '{}'::pg_catalog.jsonb \
				FROM edda_commander.parser_upgrade_assert_proof($1,false)",
				serde_json::to_value(plan)?,
			)
			.await?;
			publish(&root.join(INTENT), &bytes)?;
		}
		hook(ParserUpgradeStage::IntentSynced)?;
		let state = saved
			.as_ref()
			.filter(|s| s["intent"] == serde_json::to_value(plan).unwrap_or(Value::Null))
			.and_then(ChangeState::of);
		if matches!(state, Some(ChangeState::Applied | ChangeState::Verified)) {
			port(
				db,
				"SELECT '{}'::pg_catalog.jsonb \
				FROM edda_commander.parser_upgrade_assert_proof($1,true)",
				serde_json::to_value(plan)?,
			)
			.await?;
			crate::rebind::replace_authority_pair(&root, &plan.previous, &plan.next, SCRATCH)?;
		} else {
			let before = audit(db, &root, &held, limits, start, Some(&bytes)).await?;
			plan.matches(&before, false)?;
		}
		port(
			db,
			"SELECT edda_commander.parser_upgrade_prepare($1)",
			serde_json::to_value(plan)?,
		)
		.await?;
		hook(ParserUpgradeStage::Prepared)?;
		remaining(start, limits)?;
		port(
			db,
			"SELECT \
			edda_commander.parser_upgrade_apply(($1->>'operation_id')::pg_catalog.uuid)",
			json!({"operation_id":plan.operation_id}),
		)
		.await?;
		hook(ParserUpgradeStage::Applied)?;
		remaining(start, limits)?;
		crate::rebind::replace_authority_pair(&root, &plan.previous, &plan.next, SCRATCH)?;
		hook(ParserUpgradeStage::AuthoritySynced)?;
		plan.next.verify_archive(&root, &held)?;
		let after = audit(db, &root, &held, limits, start, Some(&bytes)).await?;
		plan.matches(&after, true)?;
		port(
			db,
			"SELECT \
			edda_commander.parser_upgrade_verify(($1->>'operation_id')::pg_catalog.uuid)",
			json!({"operation_id":plan.operation_id}),
		)
		.await?;
		hook(ParserUpgradeStage::Verified)?;
		let final_snapshot = audit(db, &root, &held, limits, start, Some(&bytes)).await?;
		plan.matches(&final_snapshot, true)?;
		remaining(start, limits)?;
		ensure!(
			read_file(&root.join(INTENT), 16384)? == bytes,
			"parser upgrade intent changed before durable clear"
		);
		fs::remove_file(root.join(INTENT))?;
		File::open(&root)?.sync_all()?;
		hook(ParserUpgradeStage::IntentCleared)?;
		Ok(plan.outcome(false))
	}
	.await;
	lock.release(db, result).await
}
