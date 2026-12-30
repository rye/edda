//! A commander database with one or two enrolled commanders. Both have the same
//! journal, so their event IDs, sequences and artifacts are equal.
use super::{cache_fixture, private};
use anyhow::{Context, Result};
use edd_commander::*;
use edd_commander_state::CheckpointBounds;
use edd_domain::{CollectorId, CommanderId};
use edd_runtime::{
	RoleSet,
	commander_lifecycle::{
		commander_configure_generation_policy, commander_generation_lifecycle_status,
		commander_setup_generation_abort, commander_setup_generation_lifecycle,
	},
	commander_parser::{
		commander_plan_parser_upgrade, commander_setup_parser_upgrade, commander_upgrade_parser,
	},
};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	fs,
	os::unix::fs::PermissionsExt,
	path::{Path, PathBuf},
};
use uuid::Uuid;

pub(crate) fn limits() -> RebindLimits {
	RebindLimits {
		max_files: 100,
		max_records: 100,
		max_archive_bytes: 2_097_152,
		max_seconds: 60,
	}
}

pub(crate) fn local(cluster: &IsolatedPostgres) -> edd_runtime::backup::LocalTools {
	edd_runtime::backup::LocalTools {
		bin_dir: cluster.bin_dir().into(),
		socket_dir: cluster.socket_dir(),
		same_host_untunneled_unix_socket: true,
	}
}

fn new_archive(root: &Path, name: &str, collector: &str) -> Result<private::Archive> {
	let archive = private::Archive::new(root, name, collector, "journal")?;
	for path in [
		&archive.path,
		&archive.path.join("records"),
		&archive.path.join("batches"),
	] {
		fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
	}
	private::private_write(&archive.path.join("store.lock"), b"")?;
	Ok(archive)
}

/// The enrollment of one commander, before it has a journal.
#[derive(Clone)]
pub(crate) struct Enrollment(CommanderProfile);
impl std::ops::Deref for Enrollment {
	type Target = CommanderProfile;
	fn deref(&self) -> &CommanderProfile {
		&self.0
	}
}
impl Enrollment {
	fn new(name: &str) -> Result<Self> {
		Ok(Self(CommanderProfile {
			profile_id: Uuid::new_v4(),
			commander_id: CommanderId::new(name)?,
			collector_id: CollectorId::new(name)?,
			stream_id: "journal".into(),
			max_history_records: 100,
			max_raw_bytes: 1_048_576,
			max_archive_bytes: 2_097_152,
			max_artifacts: 100,
			checkpoint: CheckpointBounds {
				max_bytes: 1_048_576,
				max_material_items_per_category: 32,
				max_material_name_bytes: 128,
				max_exploration_systems: 32,
				max_exploration_bodies_per_system: 32,
				max_warning_codes: 32,
			},
		}))
	}
	pub(crate) fn another(&self, name: &str) -> Result<CommanderProfile> {
		Ok(CommanderProfile {
			profile_id: Uuid::new_v4(),
			commander_id: CommanderId::new(name)?,
			collector_id: CollectorId::new(name)?,
			..self.0.clone()
		})
	}
}

pub(crate) struct Pilot {
	pub profile: Enrollment,
	pub root: PathBuf,
	pub authority: ApiAuthority,
}
impl Pilot {
	pub(crate) fn archive(&self) -> private::Archive {
		private::Archive {
			path: self.root.clone(),
			collector: self.profile.collector_id.as_str().into(),
			stream: self.profile.stream_id.clone(),
		}
	}
	/// A physical copy of the archive, quarantined with `marker`.
	pub(crate) fn copied(&self, root: &Path, name: &str, marker: &[u8]) -> Result<PathBuf> {
		let copy = new_archive(root, name, self.profile.collector_id.as_str())?.path;
		for folder in ["records", "batches"] {
			for entry in fs::read_dir(self.root.join(folder))? {
				let entry = entry?;
				fs::copy(entry.path(), copy.join(folder).join(entry.file_name()))?;
			}
		}
		private::private_write(
			&copy.join(".commander-authority"),
			&fs::read(self.root.join(".commander-authority"))?,
		)?;
		private::private_write(&copy.join(".restore-incomplete"), marker)?;
		Ok(copy)
	}
	async fn enroll(db: &mut PgConnection, root: &Path, name: &str) -> Result<Self> {
		let profile = Enrollment::new(name)?;
		let roles = if several_commanders(&mut *db).await? {
			edd_runtime::default_commander_roles(&mut *db, profile.profile_id).await?
		} else {
			let database: String = sqlx::query_scalar("SELECT current_database()")
				.fetch_one(&mut *db)
				.await?;
			CommanderRoles::with_prefix(&database)
		};
		edd_runtime::configure_commander_profile(&mut *db, &profile, &roles).await?;
		use_commander(&mut *db, profile.profile_id).await?;
		let archive = new_archive(root, name, name)?;
		for (sequence, event) in (1..).zip([
			json!({"event":"Location","timestamp":"2000-01-01T00:00:00Z","SystemAddress":u64::MAX,"StarPos":[-1,2,3]}),
			json!({"event":"Materials","Raw":[{"Name":"polonium","Count":13}],"Manufactured":[],"Encoded":[]}),
			json!({"event":"Materials","Raw":false}),
			json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}),
		]) {
			archive.legacy(&private::record(sequence, event))?;
		}
		bootstrap_archive(&mut *db, &archive.path, 60).await?;
		let active = new_generation(&mut *db, 1, 1).await?;
		replay_generation(&mut *db, &archive.path, active, 60).await?;
		activate_runtime_generation(&mut *db, active, None).await?;
		let authority = prepare_api(&mut *db, &archive.path, 60).await?;
		Ok(Self {
			profile,
			root: archive.path,
			authority,
		})
	}
	async fn configure_policy(&self, db: &mut PgConnection) -> Result<()> {
		let status = commander_generation_lifecycle_status(db, &self.root, &limits()).await?;
		commander_configure_generation_policy(
			db,
			&self.root,
			&limits(),
			&GenerationPolicyRequest {
				version: 1,
				fence: status.fence,
				resident_limit: 4,
				metadata_limit: 12,
			},
		)
		.await?;
		Ok(())
	}
}

pub(crate) struct Fixture {
	pub cluster: IsolatedPostgres,
	pub database: IsolatedDatabase,
	pub db: PgConnection,
	pub first: Pilot,
	pub second: Option<Pilot>,
}
impl Fixture {
	/// One commander, without the migrations for generations and parsers.
	pub(crate) async fn before_setup() -> Result<Self> {
		let cluster = IsolatedPostgres::start().await?;
		let database = cluster.create_database().await?;
		let mut db = database.connect().await?;
		edd_runtime::migrate(&mut db).await?;
		edd_runtime::configure_roles(&mut db, &RoleSet::with_prefix(database.name())).await?;
		edd_cache::configure(&mut db, &cache_fixture::policy(), None).await?;
		let first = Pilot::enroll(&mut db, cluster.root(), "first").await?;
		Ok(Self {
			cluster,
			database,
			db,
			first,
			second: None,
		})
	}
	pub(crate) async fn finish_setup(&mut self) -> Result<()> {
		let root = &self.first.root;
		commander_setup_generation_lifecycle(&mut self.db, root, &limits()).await?;
		self.first.configure_policy(&mut self.db).await?;
		commander_setup_generation_abort(&mut self.db, root, &limits()).await?;
		commander_setup_parser_upgrade(&mut self.db, root, &limits()).await?;
		Ok(())
	}
	/// One commander with every migration before several commanders.
	pub(crate) async fn one() -> Result<Self> {
		let mut fixture = Self::before_setup().await?;
		fixture.finish_setup().await?;
		Ok(fixture)
	}
	pub(crate) async fn two() -> Result<Self> {
		let mut fixture = Self::one().await?;
		fixture.setup_several().await?;
		fixture.enroll_second().await?;
		Ok(fixture)
	}
	pub(crate) async fn setup_several(&mut self) -> Result<Value> {
		setup_several_commanders(&mut self.db, &self.first.root, &limits()).await
	}
	pub(crate) async fn enroll_second(&mut self) -> Result<()> {
		let second = Pilot::enroll(&mut self.db, self.cluster.root(), "second")
			.await
			.context("enroll the second commander")?;
		second.configure_policy(&mut self.db).await?;
		self.second = Some(second);
		Ok(())
	}
	pub(crate) fn second(&self) -> &Pilot {
		self.second.as_ref().expect("two commanders")
	}
	/// Moves the first commander to parser 2.
	pub(crate) async fn upgraded_parser(&mut self) -> Result<ApiAuthority> {
		let root = &self.first.root;
		let target = new_generation(&mut self.db, 2, 1).await?;
		replay_generation(&mut self.db, root, target, 60).await?;
		let plan = commander_plan_parser_upgrade(&mut self.db, root, &limits(), target).await?;
		Ok(
			commander_upgrade_parser(&mut self.db, root, &limits(), &plan)
				.await?
				.authority,
		)
	}
}
