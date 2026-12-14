//! Test-only dedicated retained conversion lifecycle; no operator entrypoint.
use super::legacy_conversion::{AcceptedBinding, Decision, Progress};
use super::*;
use crate::chunks::retained::{self, Reference};
use std::{
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};
const OLD_LOCK: i64 = 3_671_360_037;
#[derive(Clone, Default)]
pub(crate) struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
	pub(crate) fn cancel(&self) {
		self.0.store(true, Ordering::SeqCst);
	}
	fn check(&self) -> Result<()> {
		ensure!(
			!self.0.load(Ordering::SeqCst),
			"retained conversion cancelled"
		);
		Ok(())
	}
	async fn wait(&self) {
		while self.check().is_ok() {
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	}
}
#[derive(Debug)]
pub(crate) enum ConversionReport {
	Converted {
		reference: Reference,
		binding: [u8; 32],
	},
	Skipped {
		reference: Reference,
		binding: [u8; 32],
	},
	DeferredCommerce {
		reference: Reference,
	},
	NoSource {
		key: SystemKey,
	},
}
#[derive(Default)]
#[expect(
	clippy::struct_field_names,
	reason = "hook names distinguish the failure boundary from the action at that boundary"
)]
struct Hooks {
	before_commit: Option<tokio::sync::mpsc::Sender<()>>,
	fail_before_commit: bool,
	cancel_after_commit: bool,
}
pub(crate) async fn convert_one(
	db: PgConnection,
	key: SystemKey,
	ledger: PathBuf,
	cancel: Cancellation,
) -> Result<ConversionReport> {
	owned(db, key, &ledger, cancel, &Hooks::default()).await
}
async fn reference(db: &mut PgConnection, key: SystemKey) -> Result<Option<Reference>> {
	let row: Option<(String, i32)> = sqlx::query_as(
		"SELECT chunk,ordinal FROM edda_galaxy.system_record_location WHERE address=$1",
	)
	.bind(key.address.to_string())
	.fetch_optional(db)
	.await?;
	row.map(|(chunk, ordinal)| {
		ensure!((0..64).contains(&ordinal), "invalid retained ordinal");
		Ok(Reference {
			key,
			chunk,
			ordinal: ordinal.try_into()?,
		})
	})
	.transpose()
}
async fn allocation(db: &mut PgConnection, ledger: &Path) -> Result<()> {
	markets::audit_allocation(db, &load_market_ledger(ledger)?).await?;
	Ok(())
}
async fn body(
	db: &mut PgConnection,
	key: SystemKey,
	ledger: &Path,
	cancel: &Cancellation,
	hooks: &Hooks,
) -> Result<ConversionReport> {
	let binding = AcceptedBinding::current()?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
		.execute(&mut *tx)
		.await?;
	let Some(current) = reference(&mut tx, key).await? else {
		tx.rollback().await?;
		return Ok(ConversionReport::NoSource { key });
	};
	let row:Option<(String,i32,Option<Vec<u8>>)>=sqlx::query_as("SELECT legacy_chunk,legacy_ordinal,conversion_binding FROM edda_galaxy_v1.conversion_progress WHERE world='live' AND address=$1")
		.bind(key.address.to_string()).fetch_optional(&mut *tx).await?;
	let progress = row.map(|(legacy_chunk, legacy_ordinal, binding)| Progress {
		key,
		legacy_chunk,
		legacy_ordinal,
		binding,
	});
	let member: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT FROM edda_galaxy_v1.membership WHERE world='live' AND address=$1)",
	)
	.bind(key.address.to_string())
	.fetch_one(&mut *tx)
	.await?;
	if legacy_conversion::decision(&binding, progress.as_ref(), Some(&current), member)?
		== Decision::Skip
	{
		tx.rollback().await?;
		return Ok(ConversionReport::Skipped {
			reference: current,
			binding: binding.digest(),
		});
	}
	let source = retained::read(&mut tx, key.address)
		.await?
		.context("retained reference disappeared")?;
	ensure!(
		source.reference == current,
		"retained read reference changed"
	);
	let ready = match legacy_adapter::adapt(&source)? {
		legacy_adapter::Adaptation::DeferredCommerce(reference) => {
			tx.rollback().await?;
			return Ok(ConversionReport::DeferredCommerce { reference });
		}
		legacy_adapter::Adaptation::Ready(ready) => ready,
	};
	cancel.check()?;
	let charges = load_market_ledger(ledger)?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut *tx)
		.await?;
	markets::ingest_tx(&mut tx, &[], &now, &charges, None).await?;
	let report = storage::ingest_retained_details_tx(&mut tx, &ready).await?;
	ensure!(
		report.details_retained && report.pending_commerce.is_empty(),
		"non-commerce retained admission mismatch"
	);
	ensure!(
		reference(&mut tx, key).await? == Some(current.clone()),
		"retained reference changed before publication"
	);
	sqlx::query("INSERT INTO edda_galaxy_v1.conversion_progress(world,address,legacy_chunk,legacy_ordinal,conversion_binding) VALUES('live',$1,$2,$3,$4) ON CONFLICT(world,address) DO UPDATE SET legacy_chunk=EXCLUDED.legacy_chunk,legacy_ordinal=EXCLUDED.legacy_ordinal,conversion_binding=EXCLUDED.conversion_binding")
		.bind(key.address.to_string()).bind(&current.chunk).bind(i32::from(current.ordinal)).bind(binding.digest().as_slice()).execute(&mut *tx).await?;
	allocation(&mut tx, ledger).await?;
	if let Some(ready) = &hooks.before_commit {
		ready.send(()).await.context("fixture observer stopped")?;
		std::future::pending::<()>().await;
	}
	ensure!(!hooks.fail_before_commit, "controlled retained rollback");
	cancel.check()?;
	tx.commit().await?;
	if hooks.cancel_after_commit {
		cancel.cancel();
	}
	cancel.check()?;
	Ok(ConversionReport::Converted {
		reference: current,
		binding: binding.digest(),
	})
}
async fn owned(
	mut db: PgConnection,
	key: SystemKey,
	ledger: &Path,
	cancel: Cancellation,
	hooks: &Hooks,
) -> Result<ConversionReport> {
	let result = tokio::select! {
		biased;
		()=cancel.wait()=>Err(anyhow::anyhow!("retained conversion cancelled")),
		r=async {
			cancel.check()?;
			ensure!(key.world==World::Live,"retained conversion requires Live");
			edda_pg_session::ensure_idle_connection(&mut db).await?;
			let locked:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM pg_catalog.pg_locks WHERE pid=pg_backend_pid() AND locktype='advisory')").fetch_one(&mut db).await?;
			ensure!(!locked,"retained conversion requires an unlocked session");
			sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'").execute(&mut db).await?;
			audit_tiered(&mut db).await?;
			let version:i32=sqlx::query_scalar("SELECT max(version) FROM edda_galaxy_v1.migration").fetch_one(&mut db).await?;
			ensure!(version==TIERED_SCHEMA_VERSION,"retained conversion requires the current audited tiered schema");
			allocation(&mut db,ledger).await?;
			let acquired:bool=sqlx::query_scalar("SELECT pg_try_advisory_lock($1)").bind(OLD_LOCK).fetch_one(&mut db).await?;
			ensure!(acquired,"old retained writer is active");
			let result=body(&mut db,key,ledger,&cancel,hooks).await;
			cancel.check()?;
			// Only ordinary completion reaches this SQL. A cancelled/dropped future
			// closes its socket instead of queueing cleanup behind a blocked query.
			let released:bool=sqlx::query_scalar("SELECT pg_advisory_unlock($1)").bind(OLD_LOCK).fetch_one(&mut db).await?;
			ensure!(released,"owned old exclusion missing at cleanup");
			cancel.check()?;
			result
		}=>r,
	};
	let result = cancel.check().and(result);
	let closed = db.close_hard().await;
	match result {
		Err(error) => Err(error),
		Ok(report) => {
			closed?;
			cancel.check()?;
			Ok(report)
		}
	}
}
#[path = "legacy_conversion_session_tests.rs"]
mod tests;
