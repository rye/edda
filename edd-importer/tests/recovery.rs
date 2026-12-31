#![cfg(unix)]
//! Real restricted worker startup and interruption/restart in a disposable DB.
#[path = "../../edd-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
#[path = "../../edd-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Result, ensure};
use edd_domain::{DetailTier, PositionLy, SystemAddress};
use edd_ingestion::Request;
use edd_prepared_source::PreparedSource;
use edd_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use std::{
	io::{ErrorKind, Write},
	os::{fd::OwnedFd, unix::net::UnixStream},
	process::Stdio,
	time::Duration,
};
use tokio::{
	io::AsyncReadExt,
	process::{Child, Command},
};

fn command(database: &str, name: &str, lease: u32) -> Command {
	let mut command = Command::from(eddington::command("import-work"));
	command
		.args([
			"--database",
			database,
			"work",
			"--worker-id",
			name,
			"--max-jobs",
			"20",
			"--max-seconds",
			"15",
			"--idle-seconds",
			"1",
			"--lease-seconds",
		])
		.arg(lease.to_string())
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::piped())
		.kill_on_drop(true);
	command
}
fn worker(database: &str, name: &str, lease: u32, login: &str) -> Result<Child> {
	Ok(command(database, name, lease)
		.env("PGUSER", login)
		.spawn()?)
}
fn request(id: u64) -> Request {
	Request {
		systems: [SystemAddress::new(id)].into_iter().collect(),
		tier: DetailTier::BodyMaterials,
		priority: 50,
		reasons: ["process_recovery".into()].into_iter().collect(),
		policy_version: "process-proof-v1".into(),
		required_generation: 0,
		required_revision: 2,
		required_observed_after: None,
		retry_seconds: 60,
		max_attempts: 3,
		max_bytes: 1_048_576,
		max_bodies: 100,
	}
}
async fn wait_checkpoint(admin: &mut PgConnection, child: &Child) -> Result<()> {
	ensure!(
		child.id().is_some(),
		"worker exited before fault observation"
	);
	tokio::time::timeout(Duration::from_secs(6), async {
		loop {
			let seen: bool = sqlx::query_scalar(
				"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE \
				datname=current_database() AND application_name='edd-import-work' AND \
				wait_event='PgSleep' AND state='active' AND query LIKE \
				'UPDATE edda_ingestion.attempt SET state=%')",
			)
			.fetch_one(&mut *admin)
			.await?;
			if seen {
				return Ok::<_, anyhow::Error>(());
			}
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	})
	.await??;
	Ok(())
}
async fn wait_backend_exit(admin: &mut PgConnection) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(8), async {
		loop {
			let count: i64 = sqlx::query_scalar(
				"SELECT count(*) FROM pg_catalog.pg_stat_activity \
				WHERE datname=current_database() \
				AND application_name='edd-import-work'",
			)
			.fetch_one(&mut *admin)
			.await?;
			if count == 0 {
				return Ok::<_, anyhow::Error>(());
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await??;
	Ok(())
}
async fn stop(child: &mut Child, admin: &mut PgConnection, graceful: bool) -> Result<()> {
	if graceful {
		edd_test_support::signal(child.id(), libc::SIGINT)?;
	} else {
		child.start_kill()?;
	}
	let status = tokio::time::timeout(Duration::from_secs(8), child.wait()).await??;
	ensure!(
		!graceful || status.success(),
		"graceful worker shutdown failed"
	);
	wait_backend_exit(admin).await
}
async fn delay_checkpoint(admin: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql(
		"CREATE FUNCTION edda_ingestion.delay_checkpoint() RETURNS trigger LANGUAGE \
		plpgsql AS $$ BEGIN PERFORM pg_catalog.pg_sleep(4);RETURN NEW;END $$;REVOKE ALL \
		ON FUNCTION edda_ingestion.delay_checkpoint() \
		FROM PUBLIC;CREATE TRIGGER delay_checkpoint BEFORE UPDATE ON \
		edda_ingestion.attempt FOR EACH ROW WHEN (NEW.state='complete') EXECUTE FUNCTION \
		edda_ingestion.delay_checkpoint();",
	)
	.execute(admin)
	.await?;
	Ok(())
}
async fn remove_delay(admin: &mut PgConnection) -> Result<()> {
	sqlx::raw_sql("DROP TRIGGER delay_checkpoint ON edda_ingestion.attempt;DROP FUNCTION edda_ingestion.delay_checkpoint();").execute(admin).await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL real importer SIGINT/kill, natural lease expiry and restart proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn cancelled_and_killed_workers_recover_fenced_work_without_partial_publication() -> Result<()>
{
	let mut database = TestDatabase::create().await?;
	let roles = edd_runtime::RoleSet::with_prefix(database.name());
	let login = format!("{}_importer_login", database.name());
	let mut cleanup = roles.names();
	cleanup.push(login.clone());
	database.register_role_cleanup(cleanup)?;
	let mut admin = database.connect().await?;
	edd_runtime::migrate(&mut admin).await?;
	let _resources = resources::ResourceFixture::install(&mut admin).await?;
	let public = common::Extract::from_systems(
		&[42u64, 43].map(|id| {
			json!({
				"system_address":id.to_string(),
				"name":format!("Public {id}"),
				"position_ly":PositionLy{
					x:f64::from(u32::try_from(id).expect("bounded fixture value")),
					y:0.0,
					z:0.0
				},
				"observed_at":null,
				"provider":"edsm",
				"bodies":[common::body(1,"Public 1",json!([]),json!({"polonium":0.5}))]
			})
		}),
		"worker-process-recovery",
	)?;
	edd_ingestion::register_prepared_source(&mut admin, &PreparedSource::inspect(&public.0)?)
		.await?;
	edd_runtime::configure_roles(&mut admin, &roles).await?;
	edd_runtime::authorize_login(&mut admin, &login, edd_runtime::ServiceCapability::Importer)
		.await?;
	let rejected = tokio::time::timeout(
		Duration::from_secs(8),
		command(database.name(), "operator-worker", 3).output(),
	)
	.await??;
	ensure!(
		!rejected.status.success(),
		"worker accepted operator credentials by default"
	);
	for (index, (id, graceful)) in [(42, true), (43, false)].into_iter().enumerate() {
		let job = edd_ingestion::enqueue(&mut admin, &request(id))
			.await?
			.job_id()
			.to_owned();
		delay_checkpoint(&mut admin).await?;
		let mut interrupted = worker(database.name(), "interrupted-worker", 3, &login)?;
		wait_checkpoint(&mut admin, &interrupted).await?;
		let fence: i64 = sqlx::query_scalar("SELECT fence FROM edda_ingestion.work WHERE id=$1")
			.bind(&job)
			.fetch_one(&mut admin)
			.await?;
		stop(&mut interrupted, &mut admin, graceful).await?;
		let durable = sqlx::query("SELECT state,receipt FROM edda_ingestion.work WHERE id=$1")
			.bind(&job)
			.fetch_one(&mut admin)
			.await?;
		ensure!(
			durable.get::<String, _>("state") == "leased"
				&& durable.get::<Option<Value>, _>("receipt").is_none(),
			"interrupted transaction published completion"
		);
		ensure!(
			edd_catalog::catalog_generation(&mut admin).await?
				== i64::try_from(index).expect("bounded fixture value"),
			"uncommitted public generation escaped worker process"
		);
		let present: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM edda_catalog.system_catalog WHERE \
			system_address=$1::numeric)",
		)
		.bind(i64::try_from(id).expect("bounded fixture value"))
		.fetch_one(&mut admin)
		.await?;
		ensure!(
			!present,
			"interrupted scoped merge published permanent identity"
		);
		remove_delay(&mut admin).await?;
		// No manual lease edits: the restarted worker waits for the real short
		// lease and recovery backoff, then claims a strictly newer fence.
		let mut restarted = worker(database.name(), "recovered-worker", 10, &login)?;
		tokio::time::timeout(Duration::from_secs(12), async {
			loop {
				let complete: bool = sqlx::query_scalar(
					"SELECT state='complete' FROM edda_ingestion.work WHERE id=$1",
				)
				.bind(&job)
				.fetch_one(&mut admin)
				.await?;
				if complete {
					return Ok::<_, anyhow::Error>(());
				}
				tokio::time::sleep(Duration::from_millis(25)).await;
			}
		})
		.await??;
		stop(&mut restarted, &mut admin, true).await?;
		let recovered = sqlx::query("SELECT fence,attempts FROM edda_ingestion.work WHERE id=$1")
			.bind(&job)
			.fetch_one(&mut admin)
			.await?;
		ensure!(
			recovered.get::<i64, _>("fence") > fence && recovered.get::<i32, _>("attempts") == 2
		);
		let attempts: Vec<String> = sqlx::query_scalar(
			"SELECT state FROM edda_ingestion.attempt WHERE job_id=$1 ORDER BY fence",
		)
		.bind(&job)
		.fetch_all(&mut admin)
		.await?;
		ensure!(
			attempts == ["expired", "complete"],
			"process recovery lost attempt history"
		);
		ensure!(
			edd_catalog::catalog_generation(&mut admin).await?
				== i64::try_from(index).expect("bounded fixture value") + 1
		);
	}
	let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
		.fetch_one(&mut admin)
		.await?;
	ensure!(count == 2);
	Ok(())
}

/// A socket whose peer cannot accept another byte until it is read.
fn full_output() -> Result<(tokio::net::UnixStream, Stdio)> {
	let (reader, mut writer) = UnixStream::pair()?;
	writer.set_nonblocking(true)?;
	for size in [4096, 1] {
		loop {
			match writer.write(&vec![b' '; size]) {
				Ok(_) => {}
				Err(error) if error.kind() == ErrorKind::WouldBlock => break,
				Err(error) => return Err(error.into()),
			}
		}
	}
	writer.set_nonblocking(false)?;
	reader.set_nonblocking(true)?;
	Ok((
		tokio::net::UnixStream::from_std(reader)?,
		OwnedFd::from(writer).into(),
	))
}

#[tokio::test]
#[ignore = "disposable PostgreSQL and a real importer interrupted between two jobs"]
async fn an_interrupt_between_two_jobs_stops_the_worker() -> Result<()> {
	let mut database = TestDatabase::create().await?;
	let roles = edd_runtime::RoleSet::with_prefix(database.name());
	let login = format!("{}_importer_login", database.name());
	let mut cleanup = roles.names();
	cleanup.push(login.clone());
	database.register_role_cleanup(cleanup)?;
	let mut admin = database.connect().await?;
	edd_runtime::migrate(&mut admin).await?;
	let _resources = resources::ResourceFixture::install(&mut admin).await?;
	edd_runtime::configure_roles(&mut admin, &roles).await?;
	edd_runtime::authorize_login(&mut admin, &login, edd_runtime::ServiceCapability::Importer)
		.await?;

	// The worker reports each outcome before it looks for the next job. Output
	// that cannot be written holds it there.
	let (mut output, stdout) = full_output()?;
	let mut child = command(database.name(), "held-worker", 3)
		.env("PGUSER", &login)
		.stdout(stdout)
		.spawn()?;
	tokio::time::timeout(Duration::from_secs(10), async {
		loop {
			ensure!(child.try_wait()?.is_none(), "worker exited early");
			let held: bool = sqlx::query_scalar(
				"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE \
				datname=current_database() AND application_name='edd-import-work' AND \
				state='idle' AND clock_timestamp()-state_change>interval '500 milliseconds')",
			)
			.fetch_one(&mut admin)
			.await?;
			if held {
				return Ok::<_, anyhow::Error>(());
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await??;
	edd_test_support::signal(child.id(), libc::SIGINT)?;
	// The signal is delivered while the worker is still held.
	tokio::time::sleep(Duration::from_millis(300)).await;
	let mut report = String::new();
	tokio::time::timeout(Duration::from_secs(8), output.read_to_string(&mut report)).await??;
	let status = tokio::time::timeout(Duration::from_secs(8), child.wait()).await??;
	ensure!(
		status.success() && report.contains("shutdown"),
		"worker did not stop for the interrupt: {}",
		report.trim()
	);
	wait_backend_exit(&mut admin).await
}
