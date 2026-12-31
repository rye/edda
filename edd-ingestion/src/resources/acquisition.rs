//! Reservations for programs that write files.
use super::{
	AtomicBool, Connection, Context, Duration, Instant, Json, Mutex, MutexGuard, Ordering, Path,
	PathBuf, PgConnection, ResourceAdmission, ResourceGrowth, ResourcePolicy, Result, Row,
	Serialize, device, ensure, local_resource_identity, observe_resources, release_resources,
	reserve_resources, resource_admission, tree_bytes,
};
/// Reserved room for a program that writes files, and the two places that it may write to.
///
/// The program writes to [`staging_target`](Self::staging_target), and moves the finished
/// result to [`source_target`](Self::source_target). It calls
/// [`check_live`](Self::check_live) or [`check_progress`](Self::check_progress) often, and
/// [`validate_acquisition`] before it publishes. After success it calls
/// [`finish_acquisition`].
///
/// If the program fails, crashes or drops the value, the reservation stays in the database
/// and blocks new work after it has run out. That is on purpose, because files may have been
/// left behind. An operator looks at them, and then calls
/// [`release_resources`](super::release_resources) and
/// [`observe_resources`](super::observe_resources).
///
/// The deadline here is measured with the clock of this process, from before the reservation
/// was made, so it comes before the one in the database.
pub struct AcquisitionReservation {
	id: uuid::Uuid,
	lease: Mutex<AcquisitionLease>,
	overall_deadline: Instant,
	renewal_seconds: Option<u32>,
	terminal: AtomicBool,
	policy_revision: i64,
	source_target: PathBuf,
	staging_target: PathBuf,
	max_bytes: u64,
}

impl std::fmt::Debug for AcquisitionReservation {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("AcquisitionReservation")
			.field("id", &self.id)
			.field("max_bytes", &self.max_bytes)
			.finish_non_exhaustive()
	}
}

struct AcquisitionLease {
	deadline: Instant,
	fence: i64,
}
impl AcquisitionReservation {
	fn lease(&self) -> Result<MutexGuard<'_, AcquisitionLease>> {
		self.lease
			.lock()
			.map_err(|_poisoned| anyhow::anyhow!("acquisition lease lock failed"))
	}
	/// Ends the reservation for this process.
	///
	/// All later checks fail, also in other threads that share the value. The reservation
	/// stays in the database.
	pub fn cancel(&self) {
		self.terminal.store(true, Ordering::Release);
	}
	/// When to look at the reservation again.
	///
	/// For one that can still be extended it is half its length before it runs out, and
	/// otherwise its end.
	///
	/// # Errors
	///
	/// Returns an error if the reservation has run out or was canceled.
	pub fn next_lease_check(&self) -> Result<Instant> {
		self.check_live()?;
		let lease = self.lease()?;
		Ok(match self.renewal_seconds {
			Some(seconds) if lease.deadline < self.overall_deadline => lease
				.deadline
				.checked_sub(Duration::from_secs(u64::from(seconds)) / 2)
				.context("the renewal midpoint is out of range")?,
			_ => lease.deadline,
		})
	}
	/// Whether it is time to call [`renew_acquisition`]. It is false for a reservation that
	/// can't be extended.
	///
	/// # Errors
	///
	/// Returns an error if the reservation has run out or was canceled.
	pub fn renewal_due(&self) -> Result<bool> {
		self.check_live()?;
		Ok(self.renewal_seconds.is_some() && Instant::now() >= self.next_lease_check()?)
	}
	/// The revision of the policy that it was made under. If the policy changes,
	/// [`validate_acquisition`] fails.
	pub fn policy_revision(&self) -> i64 {
		self.policy_revision
	}
	/// Where the finished result goes: an absolute path below the source root.
	pub fn source_target(&self) -> &Path {
		&self.source_target
	}
	/// Where unfinished files go: an absolute path below the staging root.
	pub fn staging_target(&self) -> &Path {
		&self.staging_target
	}
	/// The ID of the reservation in the database.
	pub fn id(&self) -> uuid::Uuid {
		self.id
	}
	/// Checks that the reservation has not run out, and was not canceled.
	///
	/// It asks no database, so call it before each part of the work. It can't interrupt a
	/// read or write that hangs.
	///
	/// # Errors
	///
	/// Returns an error if the reservation has run out or was canceled.
	pub fn check_live(&self) -> Result<()> {
		let deadline = self.lease()?.deadline;
		if Instant::now() >= deadline || Instant::now() >= self.overall_deadline {
			self.cancel();
		}
		ensure!(
			!self.terminal.load(Ordering::Acquire),
			"resource acquisition reservation expired or cancelled"
		);
		Ok(())
	}
	/// Checks the same as [`check_live`](Self::check_live), and that the files are not too
	/// large.
	///
	/// Each of the two sizes, in bytes, may be as large as the reservation. The caller has to
	/// count them.
	///
	/// # Errors
	///
	/// Returns an error if the reservation has run out or was canceled, or a size is too
	/// large.
	pub fn check_progress(&self, source_bytes: u64, staging_bytes: u64) -> Result<()> {
		self.check_live()?;
		ensure!(
			source_bytes <= self.max_bytes && staging_bytes <= self.max_bytes,
			"acquisition exceeds reserved source/staging byte budget"
		);
		Ok(())
	}
}
pub(super) async fn read_resource_policy(db: &mut PgConnection) -> Result<(i64, ResourcePolicy)> {
	let row = sqlx::query(
		"SELECT revision,to_jsonb(p)-'singleton'-'revision' AS policy \
		FROM edda_ingestion.resource_policy p WHERE singleton",
	)
	.fetch_one(db)
	.await?;
	Ok((
		row.get("revision"),
		serde_json::from_value(row.get("policy"))?,
	))
}
pub(super) fn checked_target(target: &Path, root: &Path, expected_device: &str) -> Result<PathBuf> {
	ensure!(
		target.is_absolute()
			&& target.components().all(|c| matches!(
				c,
				std::path::Component::RootDir | std::path::Component::Normal(_)
			)),
		"acquisition target requires an absolute normalized path"
	);
	let text = target.to_str().context("acquisition target is not UTF-8")?;
	ensure!(
		text.len() <= 4096 && !text.chars().any(char::is_control),
		"invalid bounded acquisition target"
	);
	let configured_root = root;
	let root = std::fs::canonicalize(configured_root)?;
	ensure!(
		root.as_path() == configured_root,
		"resource root changed after attestation"
	);
	let mut ancestor = target;
	let mut missing = vec![];
	loop {
		match std::fs::symlink_metadata(ancestor) {
			Ok(_) => break,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
				missing.push(
					ancestor
						.file_name()
						.context("acquisition target has no parent")?
						.to_os_string(),
				);
				ancestor = ancestor
					.parent()
					.context("acquisition target has no existing parent")?;
			}
			Err(e) => return Err(e.into()),
		}
	}
	let mut canonical = std::fs::canonicalize(ancestor)?;
	ensure!(
		canonical.is_dir()
			&& canonical.starts_with(&root)
			&& device(&canonical)? == expected_device,
		"acquisition target escapes measured root/volume"
	);
	for component in missing.into_iter().rev() {
		canonical.push(component);
	}
	ensure!(
		canonical != root,
		"acquisition target must be beneath its measured root"
	);
	Ok(canonical)
}
pub(super) async fn checked_policy_host(db: &mut PgConnection) -> Result<(i64, ResourcePolicy)> {
	let (revision, policy) = read_resource_policy(db).await?;
	policy.validate()?;
	let identity = local_resource_identity(db).await?;
	ensure!(
		identity.matches(&policy)?,
		"acquisition PostgreSQL host identity does not match operator attestation"
	);
	Ok((revision, policy))
}
/// Reserves room for `max_bytes` of files at each of two new places, for `seconds`.
///
/// `source_target` and `staging_target` are absolute paths below the two roots of the
/// [`ResourcePolicy`]. They don't have to exist, and the function doesn't create them.
/// `seconds` is from 1 to 300.
///
/// # Errors
///
/// Returns an error if there is no policy, PostgreSQL or the volume is not that of the
/// policy, a path is outside its root, a value is out of its range, or the policy refuses the
/// work.
pub async fn begin_acquisition(
	db: &mut PgConnection,
	source_target: &Path,
	staging_target: &Path,
	max_bytes: u64,
	seconds: u32,
) -> Result<AcquisitionReservation> {
	begin_acquisition_mode(db, source_target, staging_target, max_bytes, seconds, None).await
}
/// Like [`begin_acquisition`], but the reservation can be extended.
///
/// Each renewal gives it another `seconds`, but not beyond `overall_seconds` from the start,
/// which is at most a day. The caller has to call [`renew_acquisition`] when it is
/// [due](AcquisitionReservation::renewal_due).
///
/// # Errors
///
/// Returns an error for the same reasons, if `overall_seconds` is less than `seconds` or more
/// than 86,400, the connection is in a transaction, or the login doesn't have the rights of
/// the database owner.
pub async fn begin_renewable_acquisition(
	db: &mut PgConnection,
	source_target: &Path,
	staging_target: &Path,
	max_bytes: u64,
	seconds: u32,
	overall_seconds: u32,
) -> Result<AcquisitionReservation> {
	ensure!(
		overall_seconds >= seconds && overall_seconds <= 86400,
		"renewable acquisition requires TTL<=overall budget<=86400 seconds"
	);
	begin_acquisition_mode(
		db,
		source_target,
		staging_target,
		max_bytes,
		seconds,
		Some(overall_seconds),
	)
	.await
}
pub(super) async fn begin_acquisition_mode(
	db: &mut PgConnection,
	source_target: &Path,
	staging_target: &Path,
	max_bytes: u64,
	seconds: u32,
	overall_seconds: Option<u32>,
) -> Result<AcquisitionReservation> {
	if overall_seconds.is_some() {
		ensure_renewal_idle(db).await?;
		ensure_renewal_operator(db).await?;
	}
	ensure!(
		(1..=300).contains(&seconds),
		"acquisition TTL must be 1..300 seconds"
	);
	let started = Instant::now();
	let (revision, policy) = checked_policy_host(db).await?;
	let source = checked_target(source_target, &policy.source_root, &policy.volume_device)?;
	let staging = checked_target(staging_target, &policy.staging_root, &policy.volume_device)?;
	let receipt = if let Some(overall) = overall_seconds {
		let mut tx = db.begin().await?;
		crate::lock(&mut tx).await?;
		let Json(value) =
			sqlx::query_scalar("SELECT edda_ingestion.reserve_renewable_resources($1,$2,$3,$4)")
				.bind(i64::try_from(max_bytes)?)
				.bind(i32::try_from(seconds)?)
				.bind(i32::try_from(overall)?)
				.bind(revision)
				.fetch_one(&mut *tx)
				.await?;
		tx.commit().await?;
		value
	} else {
		reserve_resources(db, max_bytes, seconds).await?
	};
	ensure!(
		receipt.allowed,
		"acquisition resource admission refused: {:?}",
		receipt.reason
	);
	let id = receipt
		.reservation_id
		.context("resource reservation token missing")?;
	ensure!(
		receipt.policy_revision == Some(revision),
		"acquisition policy changed before reservation; release token {id:?} explicitly"
	);
	let id = id.parse()?;
	let guard = AcquisitionReservation {
		id,
		lease: Mutex::new(AcquisitionLease {
			deadline: started + Duration::from_secs(u64::from(seconds)),
			fence: 0,
		}),
		overall_deadline: started
			+ Duration::from_secs(u64::from(overall_seconds.unwrap_or(seconds))),
		renewal_seconds: overall_seconds.map(|_| seconds),
		terminal: AtomicBool::new(false),
		policy_revision: revision,
		source_target: source,
		staging_target: staging,
		max_bytes,
	};
	guard.check_live()?;
	Ok(guard)
}
/// A renewal that succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Renewal {
	/// How often the reservation was extended.
	///
	/// A renewal has to name the current number, so a late or repeated request can't extend
	/// it again.
	pub fence: i64,
	/// Whether the reservation was extended. It is false if it already ran to its last
	/// possible end.
	pub extended: bool,
}
/// Extends a renewable reservation, after a new measurement of the disk.
///
/// Call it outside a transaction, and between two parts of the work.
///
/// # Errors
///
/// Returns an error if the reservation can't be extended, has run out or was canceled, the
/// resources don't allow it, or the database fails. An error
/// [cancels](AcquisitionReservation::cancel) the reservation, and so does dropping the
/// future.
pub async fn renew_acquisition(
	db: &mut PgConnection,
	guard: &AcquisitionReservation,
) -> Result<Renewal> {
	struct Attempt<'a> {
		guard: &'a AcquisitionReservation,
		succeeded: bool,
	}
	impl Drop for Attempt<'_> {
		fn drop(&mut self) {
			if !self.succeeded {
				self.guard.cancel();
			}
		}
	}
	let mut attempt = Attempt {
		guard,
		succeeded: false,
	};
	let operation = async {
		ensure_renewal_idle(db).await?;
		ensure_renewal_operator(db).await?;
		guard.check_live()?;
		let seconds = guard
			.renewal_seconds
			.context("acquisition is not renewable")?;
		let started = Instant::now();
		let fence = guard.lease()?.fence;
		let observed = observe_resources(db).await?;
		ensure!(observed.allowed, "renewal resource observation refused");
		guard.check_live()?;
		// Includes host/target identity and each commitment's actual byte cap.
		// The observation above has already committed independently.
		validate_acquisition(db, guard).await?;
		let revision = guard.policy_revision;
		let mut tx = db.begin().await?;
		crate::lock(&mut tx).await?;
		let Json(receipt): Json<ResourceAdmission> =
			sqlx::query_scalar("SELECT edda_ingestion.renew_resources($1::text::uuid,$2,$3)")
				.bind(guard.id.to_string())
				.bind(fence)
				.bind(revision)
				.fetch_one(&mut *tx)
				.await?;
		ensure!(receipt.allowed, "resource renewal refused");
		let next = receipt
			.renewal_fence
			.context("resource renewal fence missing")?;
		let extended = receipt
			.extended
			.context("resource renewal extension missing")?;
		ensure!(
			next == fence || fence.checked_add(1) == Some(next),
			"resource renewal fence mismatch"
		);
		tx.commit().await?;
		// A successful server extension with a late/lost acknowledgement cannot
		// revive local work after any producer observed expiry/cancellation.
		guard.check_live()?;
		let mut lease = guard.lease()?;
		// Scheduling or another clone holding the lock may consume the old
		// lease after the pre-lock check. Expiry wins under the same lock used
		// to install an extension; no thread needs to notice it first.
		if Instant::now() >= lease.deadline || Instant::now() >= guard.overall_deadline {
			guard.cancel();
		}
		ensure!(
			lease.fence == fence && !guard.terminal.load(Ordering::Acquire),
			"resource renewal owner changed"
		);
		lease.deadline =
			(started + Duration::from_secs(u64::from(seconds))).min(guard.overall_deadline);
		lease.fence = next;
		Ok::<_, anyhow::Error>(Renewal {
			fence: next,
			extended,
		})
	}
	.await;
	if operation.is_err() {
		guard.cancel();
	} else {
		attempt.succeeded = true;
	}
	operation
}
/// The generic session probe has no deadline policy; renewable acquisition
/// retains its owning one-second bound before any observation or mutation.
pub(super) async fn ensure_renewal_idle(db: &mut PgConnection) -> Result<()> {
	tokio::time::timeout(
		Duration::from_secs(1),
		edd_pg_session::ensure_idle_connection(db),
	)
	.await
	.context("resource renewal idle session probe timed out")?
	.context("resource renewal requires an idle SQL connection")
}

/// Qualification precedes observation invalidation, even for an operator
/// session deliberately downscoped to a private schema owner with table rights.
pub(super) async fn ensure_renewal_operator(db: &mut PgConnection) -> Result<()> {
	let operator: bool = tokio::time::timeout(
		Duration::from_secs(1),
		sqlx::query_scalar(
			"SELECT coalesce(pg_catalog.bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,\
			'pg_database_owner','MEMBER')),false) \
			FROM pg_catalog.pg_roles r \
			WHERE r.rolname OPERATOR(pg_catalog.=) current_user \
			OR r.rolname OPERATOR(pg_catalog.=) session_user",
		)
		.fetch_one(db),
	)
	.await
	.context("resource renewal operator qualification timed out")??;
	ensure!(
		operator,
		"renewable acquisition requires current and session operator authority"
	);
	Ok(())
}
/// Checks that the reservation still allows the result to be published.
///
/// It compares the policy, the machine and the paths with those from the start, measures the
/// files at both places, and asks the database whether the reservation and the admission are
/// still valid.
///
/// # Errors
///
/// Returns an error if one of these is not as it should be.
pub async fn validate_acquisition(
	db: &mut PgConnection,
	guard: &AcquisitionReservation,
) -> Result<()> {
	guard.check_live()?;
	let (revision, policy) = checked_policy_host(db).await?;
	ensure!(
		revision == guard.policy_revision,
		"acquisition policy changed"
	);
	ensure!(
		checked_target(
			&guard.source_target,
			&policy.source_root,
			&policy.volume_device
		)? == guard.source_target
			&& checked_target(
				&guard.staging_target,
				&policy.staging_root,
				&policy.volume_device
			)? == guard.staging_target,
		"acquisition path changed"
	);
	let source = if guard.source_target.exists() {
		tree_bytes(&guard.source_target, policy.max_tree_entries)?
	} else {
		0
	};
	let staging = if guard.staging_target.exists() {
		tree_bytes(&guard.staging_target, policy.max_tree_entries)?
	} else {
		0
	};
	guard.check_progress(source, staging)?;
	let Json(receipt): Json<ResourceAdmission> =
		sqlx::query_scalar("SELECT edda_ingestion.validate_resource_reservation($1::text::uuid)")
			.bind(guard.id.to_string())
			.fetch_one(db)
			.await?;
	ensure!(
		receipt.allowed,
		"acquisition postflight refused: {:?}",
		receipt.reason
	);
	guard.check_live()
}
/// Releases the reservation after the work has succeeded.
///
/// New work then needs a new measurement. See
/// [`release_resources`](super::release_resources).
///
/// # Errors
///
/// Returns an error if the database fails. The reservation may then still be there.
pub async fn finish_acquisition(
	db: &mut PgConnection,
	guard: AcquisitionReservation,
) -> Result<()> {
	release_resources(db, guard.id).await?;
	Ok(())
}
/// Checks that a directory is below the source root, and that new work is allowed.
///
/// # Errors
///
/// Returns an error if the directory is somewhere else, there is no policy, PostgreSQL or the
/// volume is not that of the policy, or the admission refuses new work.
pub async fn require_measured_source(db: &mut PgConnection, directory: &Path) -> Result<()> {
	let (_, policy) = checked_policy_host(db).await?;
	let canonical = std::fs::canonicalize(directory)?;
	ensure!(
		checked_target(&canonical, &policy.source_root, &policy.volume_device)? == canonical,
		"source is outside measured resource root"
	);
	let status = resource_admission(db, ResourceGrowth::default()).await?;
	ensure!(
		status.allowed,
		"source resource admission refused: {:?}",
		status.reason
	);
	Ok(())
}
/// Checks that a file is below the source root, and that new work is allowed.
///
/// It returns the path without symbolic links. The file itself may not be one.
///
/// # Errors
///
/// Returns an error for the same reasons as [`require_measured_source`], or if the path is
/// not a regular file.
pub async fn require_measured_source_file(db: &mut PgConnection, path: &Path) -> Result<PathBuf> {
	let (_, policy) = checked_policy_host(db).await?;
	ensure!(
		std::fs::symlink_metadata(path)?.is_file(),
		"broad source must be a regular non-symlink file"
	);
	let path = std::fs::canonicalize(path)?;
	let root = std::fs::canonicalize(&policy.source_root)?;
	ensure!(
		path.starts_with(root) && device(&path)? == policy.volume_device,
		"broad source is outside measured source root/volume"
	);
	let status = resource_admission(db, ResourceGrowth::default()).await?;
	ensure!(status.allowed, "broad source resource admission refused");
	Ok(path)
}
/// The totals over all registered sources, also those that are marked as missing.
///
/// A system or body counts once for each source that has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RegisteredSources {
	/// How many sources there are.
	pub references: i64,
	/// The size of all their `systems.jsonl` in bytes, as it was when they were registered.
	pub declared_stream_bytes: i64,
	/// How many systems they have.
	pub source_system_entries: i64,
	/// How many bodies they have.
	pub source_body_entries: i64,
}
/// Counts the registered sources and what they have.
///
/// # Errors
///
/// Returns an error if the database fails.
pub async fn registered_resource_summary(db: &mut PgConnection) -> Result<RegisteredSources> {
	let row = sqlx::query(
		"SELECT count(*) AS references,coalesce(sum(bytes),0)::bigint AS stream_bytes,\
		coalesce(sum(cardinality(systems)),0)::bigint AS source_system_entries,\
		coalesce(sum(bodies),0)::bigint AS source_body_entries \
		FROM edda_ingestion.source_reference",
	)
	.fetch_one(db)
	.await?;
	Ok(RegisteredSources {
		references: row.get("references"),
		declared_stream_bytes: row.get("stream_bytes"),
		source_system_entries: row.get("source_system_entries"),
		source_body_entries: row.get("source_body_entries"),
	})
}
