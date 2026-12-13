//! Historical selections reuse the owning archive's verified replay boundary.
//! These values certify raw-prefix scope, not game semantics or market context.
use super::{ApiAuthority, OnlineArchive, ProcessedReadBudget, receipt_status};
use crate::{CommanderProfile, StoredRecord};
use anyhow::{Context, Result, ensure};
use sqlx::PgConnection;
use std::sync::Arc;

pub const PROCESSED_READ_CONTRACT: &str = "edda-commander-processed-read-v1";

/// Ephemeral identity for one successful open, not a persisted generation. A
/// retained fence keeps its allocation alive, so a later open cannot reuse the
/// same pointer while that fence exists, even on the same database session.
#[derive(Clone)]
pub(super) struct OpenIncarnation(Arc<()>);
impl OpenIncarnation {
	pub(super) fn new() -> Self {
		Self(Arc::new(()))
	}
}
impl PartialEq for OpenIncarnation {
	fn eq(&self, other: &Self) -> bool {
		Arc::ptr_eq(&self.0, &other.0)
	}
}
impl Eq for OpenIncarnation {}

/// Server-constructed, nonserializable fence. A captured prefix never grows when
/// newer journal records arrive. Cache policy/mapping versions belong above this
/// raw authority boundary and must additionally invalidate their derived state.
#[derive(Clone, PartialEq, Eq)]
pub struct ProcessedReadFence {
	authority: ApiAuthority,
	profile: CommanderProfile,
	backend: (i32, String, String, String),
	open_incarnation: OpenIncarnation,
	through: u64,
}
impl ProcessedReadFence {
	#[must_use]
	pub fn processed_through(&self) -> u64 {
		self.through
	}
	#[must_use]
	pub fn profile(&self) -> &CommanderProfile {
		&self.profile
	}
	/// Bound an authenticated original attempt to its historical captured cursor,
	/// even when the server has already processed later journal records. This can
	/// only narrow an existing checked extent; it cannot create future authority.
	///
	/// # Errors
	///
	/// Returns an error if the prefix or owning session is invalid, or the processed cursor or
	/// checkpoint cannot be read.
	pub fn at_prefix(&self, through: u64) -> Result<Self> {
		ensure!(through <= self.through, "prefix exceeds checked extent");
		let mut prefix = self.clone();
		prefix.through = through;
		Ok(prefix)
	}
	/// Prefix advancement is allowed; authority, enrollment, generation and
	/// physical rebinds, owning backend changes or archive reopenings are not
	/// interchangeable epochs.
	#[must_use]
	pub fn same_authority(&self, other: &Self) -> bool {
		self.authority == other.authority
			&& self.profile == other.profile
			&& self.backend == other.backend
			&& self.open_incarnation == other.open_incarnation
	}
}

/// Records and the exact fence/starting cursor are published together. No
/// public constructor or deserializer can turn caller hints into verified data.
pub struct ProcessedReadPage {
	fence: ProcessedReadFence,
	after: u64,
	records: Vec<StoredRecord>,
}
impl ProcessedReadPage {
	#[must_use]
	pub fn fence(&self) -> &ProcessedReadFence {
		&self.fence
	}
	#[must_use]
	pub fn after(&self) -> u64 {
		self.after
	}
	#[must_use]
	pub fn records(&self) -> &[StoredRecord] {
		&self.records
	}
}

impl OnlineArchive {
	/// Call only on this archive's existing dedicated Ingest worker/connection.
	/// No role/grant, source mirror, checkpoint or canonical row is created.
	///
	/// # Errors
	///
	/// Returns an error if the prefix or owning session is invalid, or the processed cursor or
	/// checkpoint cannot be read.
	pub async fn capture_processed_read_fence(
		&self,
		db: &mut PgConnection,
	) -> Result<ProcessedReadFence> {
		edda_pg_session::ensure_idle_connection(db).await?;
		self.verify_local()?;
		// Opening the archive already acquired its owning session exclusion.
		// This read never acquires one for a borrowed connection.
		let backend: (i32, String, String, String) = sqlx::query_as(
			"SELECT pg_catalog.pg_backend_pid(),d.oid::pg_catalog.text,
			 pg_catalog.pg_postmaster_start_time()::pg_catalog.text,
			 (SELECT a.backend_start::pg_catalog.text FROM pg_catalog.pg_stat_activity a
			 WHERE a.pid OPERATOR(pg_catalog.=) pg_catalog.pg_backend_pid())
			 FROM pg_catalog.pg_database d
			 WHERE d.datname OPERATOR(pg_catalog.=) pg_catalog.current_database()
			 AND EXISTS(SELECT 1 FROM pg_catalog.pg_locks l
			 WHERE l.locktype OPERATOR(pg_catalog.=) 'advisory'::pg_catalog.text
			 AND l.database OPERATOR(pg_catalog.=) d.oid
			 AND l.classid OPERATOR(pg_catalog.=) 0::pg_catalog.oid
			 AND l.objid OPERATOR(pg_catalog.=) 734781944::pg_catalog.oid
			 AND l.objsubid OPERATOR(pg_catalog.=) 1::pg_catalog.int2
			 AND l.mode OPERATOR(pg_catalog.=) 'ExclusiveLock'::pg_catalog.text
			 AND l.granted AND l.pid OPERATOR(pg_catalog.=) pg_catalog.pg_backend_pid())",
		)
		.fetch_optional(&mut *db)
		.await?
		.context("processed read requires the owning writer session")?;
		let profile: CommanderProfile = serde_json::from_value(
			sqlx::query_scalar::<_, serde_json::Value>("SELECT edda_commander.ingest_profile()")
				.fetch_one(&mut *db)
				.await?,
		)?;
		profile.validate()?;
		ensure!(profile == self.profile, "processed read profile changed");
		let status = receipt_status(db).await?;
		for (key, expected) in [
			("profile_id", self.authority.profile_id),
			("authority_id", self.authority.authority_id),
			("generation_id", self.authority.generation_id),
		] {
			ensure!(
				status[key].as_str() == Some(expected.to_string().as_str()),
				"processed read authority changed"
			);
		}
		ensure!(
			status["filesystem"] == serde_json::to_value(&self.authority.filesystem)?,
			"processed read physical binding changed"
		);
		let text = status["processed_through"]
			.as_str()
			.context("processed read cursor missing")?;
		let through: u64 = text.parse()?;
		ensure!(
			through.to_string() == text,
			"processed read cursor malformed"
		);
		self.verify_local()?;
		Ok(ProcessedReadFence {
			authority: self.authority.clone(),
			profile,
			backend,
			open_incarnation: self.read_incarnation.clone(),
			through,
		})
	}

	async fn fenced_processed_read(
		&self,
		db: &mut PgConnection,
		fence: &ProcessedReadFence,
		after: u64,
		one: bool,
		budget: Option<&mut ProcessedReadBudget>,
	) -> Result<ProcessedReadPage> {
		ensure!(after <= fence.through, "read cursor beyond captured prefix");
		let before = self.capture_processed_read_fence(db).await?;
		ensure!(
			fence.same_authority(&before) && fence.through <= before.through,
			"captured processed read authority unavailable"
		);
		let mut records = if after == fence.through {
			Vec::new()
		} else {
			// Reuse the established SQL locator/artifact/hash/slot/event/sequence
			// checker. Its SQL page is <=256 records/4MiB logical raw bytes.
			// Reading one selected row still verifies one bounded existing page;
			// it never scans the history to reach the requested sequence.
			self.read_processed_records_inner(db, after, budget)
				.await?
				.1
		};
		records.retain(|r| r.record.sequence <= fence.through);
		if one {
			records.truncate(1);
		}
		let expected = after.checked_add(1);
		ensure!(
			after == fence.through
				|| records
					.first()
					.is_some_and(|r| Some(r.record.sequence) == expected),
			"captured processed prefix missing"
		);
		let mut bytes = 0usize;
		for record in &records {
			bytes = bytes
				.checked_add(record.record.raw_line.len())
				.context("processed page byte overflow")?;
		}
		ensure!(
			records.len() <= 256 && bytes <= 4 * 1024 * 1024,
			"processed page bound differs"
		);
		let recheck = self.capture_processed_read_fence(db).await?;
		ensure!(
			before == recheck,
			"processed read authority moved during selection"
		);
		Ok(ProcessedReadPage {
			fence: fence.clone(),
			after,
			records,
		})
	}

	/// One <=256-record/4MiB logical page, clipped to the captured fence. Source
	/// artifact decode buffers are additional; this is not an allocator quota.
	///
	/// # Errors
	///
	/// Returns an error if the fence, requested range, or archive evidence is invalid, a work
	/// limit is exceeded, or a read fails.
	pub async fn read_fenced_processed_page(
		&self,
		db: &mut PgConnection,
		fence: &ProcessedReadFence,
		after: u64,
	) -> Result<ProcessedReadPage> {
		self.fenced_processed_read(db, fence, after, false, None)
			.await
	}

	/// The sequence is a selection hint, not authority. Zero or an identity
	/// beyond the captured prefix refuses; returned content uses fresh archive
	/// verification, including when a former caller cached the same artifact.
	///
	/// # Errors
	///
	/// Returns an error if the fence, requested range, or archive evidence is invalid, a work
	/// limit is exceeded, or a read fails.
	pub async fn read_fenced_processed_record(
		&self,
		db: &mut PgConnection,
		fence: &ProcessedReadFence,
		sequence: u64,
	) -> Result<ProcessedReadPage> {
		ensure!(
			sequence > 0 && sequence <= fence.through,
			"selected sequence outside captured prefix"
		);
		self.fenced_processed_read(db, fence, sequence - 1, true, None)
			.await
	}

	/// Share one budget across the entire caller operation. Cached artifact hits
	/// in a page are free; every actual cache miss is charged before bounded I/O.
	///
	/// # Errors
	///
	/// Returns an error if the fence, requested range, or archive evidence is invalid, a work
	/// limit is exceeded, or a read fails.
	pub async fn read_fenced_processed_page_with_budget(
		&self,
		db: &mut PgConnection,
		fence: &ProcessedReadFence,
		after: u64,
		budget: &mut ProcessedReadBudget,
	) -> Result<ProcessedReadPage> {
		budget.page()?;
		self.fenced_processed_read(db, fence, after, false, Some(budget))
			.await
	}
	/// # Errors
	///
	/// Returns an error if the fence, requested range, or archive evidence is invalid, a work
	/// limit is exceeded, or a read fails.
	pub async fn read_fenced_processed_record_with_budget(
		&self,
		db: &mut PgConnection,
		fence: &ProcessedReadFence,
		sequence: u64,
		budget: &mut ProcessedReadBudget,
	) -> Result<ProcessedReadPage> {
		budget.page()?;
		ensure!(
			sequence > 0 && sequence <= fence.through,
			"selected sequence outside captured prefix"
		);
		self.fenced_processed_read(db, fence, sequence - 1, true, Some(budget))
			.await
	}
}
