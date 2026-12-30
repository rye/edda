//! Resource policy, host measurements and reservation admission.
use super::{
	Connection, Context, Deserialize, HostIdentity, Json, Path, PathBuf, PgConnection,
	ResourceAdmission, Result, Row, Serialize, ensure,
};
/// Explicit operator policy. No production defaults or inferred host locality.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourcePolicy {
	pub max_database_bytes: u64,
	pub high_percent: u32,
	pub low_percent: u32,
	pub max_source_bytes: u64,
	pub max_staging_bytes: u64,
	pub min_free_bytes: u64,
	pub wal_temp_backup_reserve_bytes: u64,
	pub database_growth_factor: u32,
	pub max_acquisition_bytes: u64,
	pub max_reservations: u32,
	pub observation_max_age_seconds: u32,
	pub max_tree_entries: u32,
	pub source_root: PathBuf,
	pub staging_root: PathBuf,
	pub pg_data_directory: PathBuf,
	pub pg_system_identifier: String,
	pub volume_device: String,
	/// The operator attests this socket is not forwarded to another host.
	pub same_host_untunneled_unix_socket: bool,
}
impl ResourcePolicy {
	/// Checks the limits and the paths of the policy.
	///
	/// # Errors
	/// Returns an error if resource thresholds or measurement limits are invalid.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			(1_048_576..=1_099_511_627_776).contains(&self.max_database_bytes)
				&& (2..=99).contains(&self.high_percent)
				&& (1..self.high_percent).contains(&self.low_percent)
				&& (1..=1_099_511_627_776).contains(&self.max_source_bytes)
				&& (1..=68_719_476_736).contains(&self.max_staging_bytes)
				&& (1..=1_099_511_627_776).contains(&self.min_free_bytes)
				&& self.wal_temp_backup_reserve_bytes <= 1_099_511_627_776
				&& (1..=128).contains(&self.database_growth_factor)
				&& (1..=67_108_864).contains(&self.max_acquisition_bytes)
				&& (1..=2).contains(&self.max_reservations)
				&& (1..=300).contains(&self.observation_max_age_seconds)
				&& (1..=100_000).contains(&self.max_tree_entries),
			"resource policy requires explicit finite budgets and ordered watermarks"
		);
		ensure!(
			self.same_host_untunneled_unix_socket,
			"resource filesystem observation requires explicit same-host untunneled socket attestation"
		);
		for path in [
			&self.source_root,
			&self.staging_root,
			&self.pg_data_directory,
		] {
			let text = path.to_str().context("resource path is not UTF-8")?;
			ensure!(
				path.is_absolute() && text.len() <= 4096 && !text.chars().any(char::is_control),
				"invalid bounded absolute resource path"
			);
		}
		for value in [&self.pg_system_identifier, &self.volume_device] {
			ensure!(
				!value.is_empty() && value.len() <= 20 && value.bytes().all(|c| c.is_ascii_digit()),
				"invalid resource host identity"
			);
		}
		Ok(())
	}
}

/// Operator-only host metadata. A local path alone never proves server locality.
///
/// # Errors
/// Returns an error if the connection cannot establish the required local database
/// identity.
pub async fn local_resource_identity(db: &mut PgConnection) -> Result<HostIdentity> {
	let row=sqlx::query("SELECT inet_server_addr() IS NULL AS unix_socket,current_setting('data_directory') AS data_directory,(SELECT system_identifier::text FROM pg_catalog.pg_control_system()) AS system_identifier").fetch_one(&mut *db).await?;
	ensure!(
		row.get::<bool, _>("unix_socket"),
		"remote/TCP PostgreSQL filesystem headroom is unknown"
	);
	let directory = std::fs::canonicalize(row.get::<String, _>("data_directory"))?;
	let device = device(&directory)?;
	let tablespaces:Vec<String>=sqlx::query_scalar("SELECT pg_catalog.pg_tablespace_location(oid) FROM pg_catalog.pg_tablespace WHERE oid IN (SELECT dattablespace FROM pg_catalog.pg_database WHERE datname=current_database() UNION SELECT reltablespace FROM pg_catalog.pg_class WHERE reltablespace<>0)").fetch_all(&mut *db).await?;
	for path in tablespaces.into_iter().filter(|p| !p.is_empty()) {
		ensure!(
			self::device(Path::new(&path))? == device,
			"database tablespace is on an unmeasured volume"
		);
	}
	Ok(HostIdentity {
		pg_data_directory: directory,
		pg_system_identifier: row.get("system_identifier"),
		volume_device: device,
		requires_operator_same_host_untunneled_socket_attestation: true,
	})
}

/// Replaces the policy and returns its new revision. Work stays paused until the
/// next [`observe_resources`].
///
/// # Errors
/// Returns an error if the policy is invalid, if one of its directories does not exist or
/// is not given by its canonical path, if an acquisition reservation is still open, or if
/// the database update fails.
pub async fn configure_resource_policy(
	db: &mut PgConnection,
	policy: &ResourcePolicy,
) -> Result<i64> {
	policy.validate()?;
	for root in [
		&policy.source_root,
		&policy.staging_root,
		&policy.pg_data_directory,
	] {
		ensure!(
			std::fs::canonicalize(root)? == *root,
			"resource policy roots must be their canonical existing paths"
		);
	}
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	let open: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.resource_reservation")
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		open == 0,
		"release acquisition reservations before resource policy replacement"
	);
	let raw = serde_json::to_value(policy)?;
	let revision:i64=sqlx::query_scalar("INSERT INTO edda_ingestion.resource_policy SELECT true,1,(j->>'max_database_bytes')::bigint,(j->>'high_percent')::integer,(j->>'low_percent')::integer,(j->>'max_source_bytes')::bigint,(j->>'max_staging_bytes')::bigint,(j->>'min_free_bytes')::bigint,(j->>'wal_temp_backup_reserve_bytes')::bigint,(j->>'database_growth_factor')::integer,(j->>'max_acquisition_bytes')::bigint,(j->>'max_reservations')::integer,(j->>'observation_max_age_seconds')::integer,(j->>'max_tree_entries')::integer,j->>'source_root',j->>'staging_root',j->>'pg_data_directory',j->>'pg_system_identifier',j->>'volume_device',(j->>'same_host_untunneled_unix_socket')::boolean FROM (SELECT $1::jsonb j) input ON CONFLICT(singleton) DO UPDATE SET revision=edda_ingestion.resource_policy.revision+1,max_database_bytes=EXCLUDED.max_database_bytes,high_percent=EXCLUDED.high_percent,low_percent=EXCLUDED.low_percent,max_source_bytes=EXCLUDED.max_source_bytes,max_staging_bytes=EXCLUDED.max_staging_bytes,min_free_bytes=EXCLUDED.min_free_bytes,wal_temp_backup_reserve_bytes=EXCLUDED.wal_temp_backup_reserve_bytes,database_growth_factor=EXCLUDED.database_growth_factor,max_acquisition_bytes=EXCLUDED.max_acquisition_bytes,max_reservations=EXCLUDED.max_reservations,observation_max_age_seconds=EXCLUDED.observation_max_age_seconds,max_tree_entries=EXCLUDED.max_tree_entries,source_root=EXCLUDED.source_root,staging_root=EXCLUDED.staging_root,pg_data_directory=EXCLUDED.pg_data_directory,pg_system_identifier=EXCLUDED.pg_system_identifier,volume_device=EXCLUDED.volume_device,same_host_untunneled_unix_socket=EXCLUDED.same_host_untunneled_unix_socket RETURNING revision").bind(raw).fetch_one(&mut *tx).await?;
	sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton")
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(revision)
}

/// Measure actual local filesystem availability and bounded source/staging trees.
/// Invalidate before attempting IO: a failed scan cannot leave a usable old sample.
///
/// # Errors
/// Returns an error if the measurement workflow fails; resource refusal can be returned in
/// the receipt.
pub async fn observe_resources(db: &mut PgConnection) -> Result<ResourceAdmission> {
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton")
		.execute(&mut *tx)
		.await?;
	let row=sqlx::query("SELECT revision,to_jsonb(p)-'singleton'-'revision' AS policy FROM edda_ingestion.resource_policy p WHERE singleton").fetch_one(&mut *tx).await?;
	let revision: i64 = row.get("revision");
	let policy: ResourcePolicy = serde_json::from_value(row.get("policy"))?;
	tx.commit().await?;
	policy.validate()?;
	let identity = local_resource_identity(db).await?;
	let p = policy.clone();
	let (free, source, staging) =
		tokio::task::spawn_blocking(move || measure(&p, &identity)).await??;
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	let current: i64 = sqlx::query_scalar(
		"SELECT revision FROM edda_ingestion.resource_policy WHERE singleton FOR UPDATE",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		current == revision,
		"resource policy changed during observation"
	);
	// Only a committed fresh observation changes the hysteresis latch. Ordinary
	// admission rejection and SQL-trigger rollback never pretend to persist it.
	sqlx::query("INSERT INTO edda_ingestion.resource_observation SELECT true,$1,clock_timestamp(),pg_catalog.pg_postmaster_start_time(),$2,$3,$4,true,pg_catalog.pg_database_size(pg_catalog.current_database())>=(p.max_database_bytes*p.high_percent/100) OR $2<p.min_free_bytes+p.wal_temp_backup_reserve_bytes OR $3>p.max_source_bytes OR $4>p.max_staging_bytes FROM edda_ingestion.resource_policy p WHERE singleton ON CONFLICT(singleton) DO UPDATE SET policy_revision=EXCLUDED.policy_revision,observed_at=EXCLUDED.observed_at,pg_started_at=EXCLUDED.pg_started_at,filesystem_available_bytes=EXCLUDED.filesystem_available_bytes,source_used_bytes=EXCLUDED.source_used_bytes,staging_used_bytes=EXCLUDED.staging_used_bytes,valid=true,pressure_latched=EXCLUDED.pressure_latched OR (edda_ingestion.resource_observation.pressure_latched AND (pg_catalog.pg_database_size(pg_catalog.current_database())>(SELECT max_database_bytes*low_percent/100 FROM edda_ingestion.resource_policy WHERE singleton)))")
        .bind(revision).bind(i64::try_from(free)?).bind(i64::try_from(source)?).bind(i64::try_from(staging)?).execute(&mut *tx).await?;
	let result = resource_admission(&mut tx, ResourceGrowth::default()).await?;
	tx.commit().await?;
	Ok(result)
}

#[cfg(unix)]
pub(super) fn device(path: &Path) -> Result<String> {
	use std::os::unix::fs::MetadataExt;
	Ok(std::fs::metadata(path)?.dev().to_string())
}
#[cfg(not(unix))]
pub(super) fn device(_path: &Path) -> Result<String> {
	anyhow::bail!("filesystem admission measurement is not verified on this platform")
}
pub(super) fn measure(policy: &ResourcePolicy, identity: &HostIdentity) -> Result<(u64, u64, u64)> {
	ensure!(
		identity.matches_volume(policy),
		"PostgreSQL host/volume identity does not match attested resource policy"
	);
	let pg = std::fs::canonicalize(&policy.pg_data_directory)?;
	ensure!(
		identity.pg_data_directory == pg,
		"PostgreSQL data directory does not match attested resource policy"
	);
	let source = std::fs::canonicalize(&policy.source_root)?;
	let staging = std::fs::canonicalize(&policy.staging_root)?;
	ensure!(
		source == policy.source_root
			&& staging == policy.staging_root
			&& pg == policy.pg_data_directory,
		"resource policy root identity changed"
	);
	ensure!(
		!source.starts_with(&staging)
			&& !staging.starts_with(&source)
			&& !pg.starts_with(&source)
			&& !source.starts_with(&pg)
			&& !pg.starts_with(&staging)
			&& !staging.starts_with(&pg),
		"resource source/staging/database roots must be disjoint"
	);
	ensure!(
		device(&source)? == policy.volume_device && device(&staging)? == policy.volume_device,
		"multiple-volume resource headroom is not implemented; observation remains unknown"
	);
	let source_bytes = tree_bytes(&source, policy.max_tree_entries)?;
	let staging_bytes = tree_bytes(&staging, policy.max_tree_entries)?;
	// Sample after walking so this is not an earlier free-space value. Metadata
	// estimates and headroom remain advisory against unrelated host processes.
	let free = fs2::available_space(&pg)?;
	Ok((free, source_bytes, staging_bytes))
}
pub(super) fn tree_bytes(root: &Path, max_entries: u32) -> Result<u64> {
	let root = std::fs::canonicalize(root)?;
	let expected_device = device(&root)?;
	let mut pending = vec![root.clone()];
	let mut count = 0u32;
	let mut bytes = 0u64;
	while let Some(directory) = pending.pop() {
		ensure!(
			std::fs::canonicalize(&directory)?.starts_with(&root),
			"resource tree changed outside measured root"
		);
		for entry in std::fs::read_dir(directory)? {
			let entry = entry?;
			count = count
				.checked_add(1)
				.context("resource tree count overflow")?;
			ensure!(
				count <= max_entries,
				"resource tree exceeds configured finite entry bound"
			);
			let metadata = entry.path().symlink_metadata()?;
			#[cfg(unix)]
			{
				use std::os::unix::fs::MetadataExt;
				ensure!(
					metadata.dev().to_string() == expected_device,
					"resource tree crosses an unmeasured filesystem volume"
				);
			}
			ensure!(
				!metadata.file_type().is_symlink(),
				"resource tree symlinks make filesystem usage unknown"
			);
			if metadata.is_dir() {
				pending.push(entry.path());
			} else {
				ensure!(
					metadata.is_file(),
					"resource tree has an unsupported filesystem entry"
				);
				bytes = bytes
					.checked_add(metadata.len())
					.context("resource byte count overflow")?;
			}
		}
	}
	Ok(bytes)
}
/// How many bytes planned work would add to each storage area. The default is
/// no growth, which asks about the resources as they are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourceGrowth {
	pub database_bytes: u64,
	pub source_bytes: u64,
	pub staging_bytes: u64,
}
/// Whether the resource policy admits work that adds `growth`.
///
/// # Errors
/// Returns an error if input resource values or the database admission query fail.
pub async fn resource_admission(
	db: &mut PgConnection,
	growth: ResourceGrowth,
) -> Result<ResourceAdmission> {
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	let Json(value) = sqlx::query_scalar("SELECT edda_ingestion.resource_admission($1,$2,$3)")
		.bind(i64::try_from(growth.database_bytes)?)
		.bind(i64::try_from(growth.source_bytes)?)
		.bind(i64::try_from(growth.staging_bytes)?)
		.fetch_one(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(value)
}
/// Asks for a reservation of up to `max_bytes` for some seconds.
///
/// # Errors
/// Returns an error if the requested reservation exceeds bounds or the database cannot
/// evaluate it.
pub async fn reserve_resources(
	db: &mut PgConnection,
	max_bytes: u64,
	seconds: u32,
) -> Result<ResourceAdmission> {
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	let Json(value) = sqlx::query_scalar("SELECT edda_ingestion.reserve_resources($1,$2)")
		.bind(i64::try_from(max_bytes)?)
		.bind(i32::try_from(seconds)?)
		.fetch_one(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(value)
}
/// Returns whether the reservation existed. If so, the next admission needs a new
/// observation.
///
/// # Errors
/// Returns an error if the database cannot release the reservation.
pub async fn release_resources(db: &mut PgConnection, id: uuid::Uuid) -> Result<bool> {
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	let released = sqlx::query_scalar(
		"SELECT (edda_ingestion.release_resources($1::text::uuid)->>'released')::boolean",
	)
	.bind(id.to_string())
	.fetch_one(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(released)
}

/// Room that one acquisition holds until it is released.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResourceReservation {
	pub id: uuid::Uuid,
	pub source_bytes: u64,
	pub created_at: String,
	pub expires_at: String,
	pub expired: bool,
	pub renewable: bool,
	pub overall_deadline: Option<String>,
	/// Counts the extensions of the reservation.
	pub renewal_fence: i64,
}
impl ResourceReservation {
	fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self> {
		Ok(Self {
			id: row.get::<String, _>("id").parse()?,
			source_bytes: u64::try_from(row.get::<i64, _>("source_bytes"))?,
			created_at: row.get("created_at"),
			expires_at: row.get("expires_at"),
			expired: row.get("expired"),
			renewable: row.get("renewable"),
			overall_deadline: row.get("overall_deadline"),
			renewal_fence: row.get("renewal_fence"),
		})
	}
}

/// Bounded operator recovery inventory; no source paths or manifests.
///
/// # Errors
/// Returns an error if the reservations query fails.
pub async fn resource_reservations(db: &mut PgConnection) -> Result<Vec<ResourceReservation>> {
	let rows=sqlx::query("SELECT id::text,source_bytes,created_at::text,expires_at::text,expires_at<=clock_timestamp() AS expired,pg_catalog.to_jsonb(r)->>'overall_deadline' AS overall_deadline,coalesce((pg_catalog.to_jsonb(r)->>'renewal_fence')::pg_catalog.int8,0) AS renewal_fence,coalesce(pg_catalog.to_jsonb(r)->>'renewal_policy_revision','')<>'' AS renewable FROM edda_ingestion.resource_reservation r ORDER BY created_at LIMIT 3").fetch_all(db).await?;
	ensure!(
		rows.len() <= 2,
		"resource reservation inventory exceeds enforced capacity"
	);
	rows.iter().map(ResourceReservation::from_row).collect()
}
