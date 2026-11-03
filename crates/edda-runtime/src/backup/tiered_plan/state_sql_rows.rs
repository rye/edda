//! Test-only descriptive traversal. No capture, sequence quiescence or physical authority.
use super::state_catalog::inspect_catalog_and_privileges;
use super::state_ordered_rows::Framer;
use super::state_projection::{MAX_COLUMNS, Projection};
use super::state_read_budget::{Budget, ReadLimits};
use super::*;
use sqlx::postgres::{PgRow, PgValueFormat};
use sqlx::{Column as _, Postgres, Row, Transaction, Type, ValueRef};
use std::time::Instant;
type Result<T> = std::result::Result<T, &'static str>;

// Never Debug/serialize the stamp: it is not snapshot/role authentication.
#[derive(PartialEq, Eq)]
struct Stamp {
	pid: i32,
	vxid: String,
	snapshot: String,
	session: String,
	current: String,
	schemas: Vec<String>,
	settings: Vec<(String, String)>,
}
fn deadline_check(deadline: Instant) -> Result<()> {
	if Instant::now() >= deadline {
		Err("descriptive deadline")
	} else {
		Ok(())
	}
}
async fn stamp(tx: &mut Transaction<'_, Postgres>, major: u32) -> Result<Stamp> {
	// Qualified metadata only before admission. Snapshot text is SQL-bounded
	// before it crosses the wire; other metadata has no arbitrary-server envelope.
	let row=sqlx::query("WITH s AS MATERIALIZED (SELECT pg_catalog.pg_current_snapshot()::pg_catalog.text AS snap) SELECT pg_catalog.pg_backend_pid() AS pid,CASE WHEN pg_catalog.octet_length(snap) OPERATOR(pg_catalog.<=) 4096 THEN snap END AS snapshot,SESSION_USER::pg_catalog.text AS session,CURRENT_USER::pg_catalog.text AS effective,pg_catalog.current_schemas(true::pg_catalog.bool) AS schemas FROM s").fetch_one(&mut **tx).await.map_err(|_|"descriptive context read refused")?;
	let pid = row
		.try_get("pid")
		.map_err(|_| "descriptive context refused")?;
	let snapshot: Option<String> = row
		.try_get("snapshot")
		.map_err(|_| "descriptive snapshot refused")?;
	let vx:Vec<String>=sqlx::query_scalar("SELECT l.virtualtransaction::pg_catalog.text FROM pg_catalog.pg_locks l WHERE l.pid OPERATOR(pg_catalog.=) pg_catalog.pg_backend_pid() AND l.locktype OPERATOR(pg_catalog.=) 'virtualxid'::pg_catalog.text AND l.mode OPERATOR(pg_catalog.=) 'ExclusiveLock'::pg_catalog.text AND l.granted LIMIT 2").fetch_all(&mut **tx).await.map_err(|_|"descriptive transaction read refused")?;
	if vx.len() != 1 || vx[0].is_empty() {
		return Err("descriptive transaction refused");
	}
	let settings:Vec<(String,String)>=sqlx::query_as("SELECT name::pg_catalog.text,setting::pg_catalog.text FROM pg_catalog.pg_settings WHERE name IN ('transaction_isolation','transaction_read_only','search_path','session_replication_role','row_security','statement_timeout','lock_timeout','client_encoding','server_encoding','server_version_num','work_mem','hash_mem_multiplier','temp_file_limit','max_parallel_workers_per_gather','jit','log_min_messages','log_min_error_statement','log_error_verbosity') ORDER BY name COLLATE \"C\" LIMIT 19").fetch_all(&mut **tx).await.map_err(|e|match e {sqlx::Error::Database(ref d) if d.code().as_deref()==Some("42702")=>"descriptive settings ambiguous",sqlx::Error::Database(ref d) if d.code().as_deref()==Some("42703")=>"descriptive settings undefined column",sqlx::Error::Database(ref d)=>{eprintln!("settings diagnostic SQLSTATE: {}",d.code().as_deref().unwrap_or("none"));"descriptive settings SQL refused"},sqlx::Error::ColumnDecode{..}=>"descriptive settings decode refused",_=>"descriptive settings read refused"})?;
	let value = Stamp {
		pid,
		vxid: vx[0].clone(),
		snapshot: snapshot.ok_or("descriptive snapshot limit")?,
		session: row
			.try_get("session")
			.map_err(|_| "descriptive user refused")?,
		current: row
			.try_get("effective")
			.map_err(|_| "descriptive user refused")?,
		schemas: row
			.try_get("schemas")
			.map_err(|_| "descriptive schema context refused")?,
		settings,
	};
	value.validate(major)?;
	Ok(value)
}
impl Stamp {
	fn setting(&self, name: &str) -> Result<&str> {
		self.settings
			.iter()
			.find(|(n, _)| n == name)
			.map(|(_, v)| v.as_str())
			.ok_or("descriptive setting missing")
	}
	fn number(&self, name: &str) -> Result<i64> {
		self.setting(name)?
			.parse()
			.map_err(|_| "descriptive setting invalid")
	}
	fn validate(&self, major: u32) -> Result<()> {
		if self.pid <= 0
			|| self.snapshot.is_empty()
			|| self.snapshot.len() > 4096
			|| self.session.is_empty()
			|| self.current.is_empty()
			|| self.settings.len() != 18
		{
			return Err("descriptive context refused");
		}
		if self
			.schemas
			.iter()
			.map(String::as_str)
			.ne(["pg_catalog", "public"])
			|| !self
				.setting("search_path")?
				.bytes()
				.filter(|b| !b.is_ascii_whitespace())
				.eq(b"pg_catalog,public".iter().copied())
		{
			return Err("descriptive search path refused");
		}
		if !matches!(
			self.setting("transaction_isolation")?,
			"repeatable read" | "serializable"
		) || self.setting("transaction_read_only")? != "on"
			|| self.setting("session_replication_role")? != "origin"
			|| self.setting("row_security")? != "off"
			|| !(1..=10000).contains(&self.number("statement_timeout")?)
			|| !(1..=2000).contains(&self.number("lock_timeout")?)
		{
			return Err("descriptive snapshot settings refused");
		}
		let multiplier = self.setting("hash_mem_multiplier")?;
		let one = multiplier == "1"
			|| multiplier
				.strip_prefix("1.")
				.is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b == b'0'));
		if self.number("server_version_num")? / 10000 != i64::from(major)
			|| !["client_encoding", "server_encoding"]
				.iter()
				.all(|n| self.setting(n) == Ok("UTF8"))
			|| !(64..=4096).contains(&self.number("work_mem")?)
			|| !one
			|| !(0..=16384).contains(&self.number("temp_file_limit")?)
			|| self.number("max_parallel_workers_per_gather")? != 0
			|| self.setting("jit")? != "off"
			|| self.setting("log_min_messages")? != "panic"
			|| self.setting("log_min_error_statement")? != "panic"
			|| self.setting("log_error_verbosity")? != "terse"
		{
			return Err("descriptive server settings refused");
		}
		Ok(())
	}
}
// Only the owned fixture wrapper supplies a barrier. Public port uses None.
struct Barrier {
	after: &'static str,
	reached: std::sync::Arc<tokio::sync::Notify>,
	resume: std::sync::Arc<tokio::sync::Notify>,
}
#[derive(Default)]
struct Trace {
	queries: u32,
	wire: u64,
	max_wire: u64,
	max_frame: u64,
	max_key: u64,
}
async fn rows_inner(
	tx: &mut Transaction<'_, Postgres>,
	limits: ReadLimits,
	mut budget: Budget,
	barrier: Option<&Barrier>,
	trace: &mut Trace,
) -> Result<Vec<RowReport>> {
	let deadline = budget.deadline();
	let initial = stamp(tx, limits.expected_pg_major).await?;
	inspect_catalog_and_privileges(tx).await?;
	let mut reports = Vec::with_capacity(26);
	for table in TABLES
		.iter()
		.filter(|t| t.persistence == Persistence::Durable)
	{
		deadline_check(deadline)?;
		budget
			.open_table(table.name)
			.map_err(|_| "descriptive table budget refused")?;
		let plan = Projection::new(table.name)?;
		let mut framer =
			Framer::new(plan.table(), limits.bounds).map_err(|_| "descriptive framer refused")?;
		let mut previous: Option<PgRow> = None;
		loop {
			// A real attempt, including every EOF/count-limit probe, is charged first.
			let allowance = budget
				.begin_query()
				.map_err(|_| "descriptive query budget refused")?;
			trace.queries += 1;
			let mut keys = [Cell::Null; MAX_COLUMNS];
			if let Some(row) = &previous {
				let cells = plan.decode(row, limits.projection)?;
				for (i, key) in table.key.iter().enumerate() {
					let at = table
						.columns
						.iter()
						.position(|c| c.name == *key)
						.ok_or("descriptive key refused")?;
					keys[i] = cells[at];
				}
			}
			let next = plan
				.next(
					tx,
					previous.as_ref().map(|_| &keys[..table.key.len()]),
					allowance,
				)
				.await?;
			let Some(row) = next else {
				budget
					.finish_query(None)
					.map_err(|_| "descriptive EOF refused")?;
				break;
			};
			let actual = plan.data_row_bytes(&row)?;
			trace.wire += actual;
			trace.max_wire = trace.max_wire.max(actual);
			budget
				.finish_query(Some(actual))
				.map_err(|_| "descriptive transfer budget refused")?;
			let cells = plan.decode(&row, allowance)?;
			framer
				.push(&cells[..table.columns.len()])
				.map_err(|_| "descriptive frame refused")?;
			// decode verified this length against actual initialized cells; Framer
			// independently checks it again through the close-table report totals.
			let framed: u64 = row
				.try_get::<i64, _>(1)
				.map_err(|_| "descriptive frame count refused")?
				.try_into()
				.map_err(|_| "descriptive frame count refused")?;
			trace.max_frame = trace.max_frame.max(framed);
			trace.max_key = trace.max_key.max(
				row.try_get::<i64, _>(2)
					.map_err(|_| "descriptive key count refused")? as u64,
			);
			budget
				.accept_row(framed)
				.map_err(|_| "descriptive row budget refused")?;
			deadline_check(deadline)?;
			previous = Some(row);
		}
		let report = framer.finish().map_err(|_| "descriptive report refused")?;
		budget
			.close_table(&report)
			.map_err(|_| "descriptive close refused")?;
		reports.push(report);
		if let Some(b) = barrier.filter(|b| b.after == table.name) {
			b.reached.notify_one();
			b.resume.notified().await;
		}
	}
	inspect_catalog_and_privileges(tx).await?;
	if stamp(tx, limits.expected_pg_major).await? != initial {
		return Err("descriptive context changed");
	}
	budget
		.finish()
		.map_err(|_| "descriptive completion refused")?;
	deadline_check(deadline)?;
	Ok(reports)
}
async fn rows_with_barrier(
	tx: &mut Transaction<'_, Postgres>,
	limits: ReadLimits,
	barrier: Option<&Barrier>,
	trace: &mut Trace,
) -> Result<Vec<RowReport>> {
	let budget = Budget::new(limits).map_err(|_| "descriptive limits refused")?;
	let deadline = budget.deadline();
	let reports = tokio::time::timeout_at(
		tokio::time::Instant::from_std(deadline),
		rows_inner(tx, limits, budget, barrier, trace),
	)
	.await
	.map_err(|_| "descriptive deadline")??;
	deadline_check(deadline)?;
	Ok(reports)
}
async fn read_descriptive_rows(
	tx: &mut Transaction<'_, Postgres>,
	limits: ReadLimits,
) -> Result<Vec<RowReport>> {
	rows_with_barrier(tx, limits, None, &mut Trace::default()).await
}
async fn read_sequence_once(
	tx: &mut Transaction<'_, Postgres>,
	limits: ReadLimits,
) -> Result<SequenceState> {
	let deadline = limits
		.start_deadline()
		.map_err(|_| "descriptive limits refused")?;
	if limits.projection.field_bytes < 8 {
		return Err("descriptive sequence field limit");
	}
	let value=tokio::time::timeout_at(tokio::time::Instant::from_std(deadline),async {
		let initial=stamp(tx,limits.expected_pg_major).await?;
		inspect_catalog_and_privileges(tx).await?;
		let row=sqlx::query("SELECT last_value::pg_catalog.int8 AS last_value,is_called::pg_catalog.bool AS is_called FROM edda_galaxy_v1.source_descriptor_id_seq").fetch_one(&mut **tx).await.map_err(|_|"descriptive sequence SQL refused")?;
		if row.len()!=2 {return Err("descriptive sequence layout refused");}
		for (i,(name,ty,len)) in [("last_value",i64::type_info(),8),("is_called",bool::type_info(),1)].iter().enumerate() {
			let raw=row.try_get_raw(i).map_err(|_|"descriptive sequence value refused")?;
			if row.column(i).name()!=*name || row.column(i).type_info()!=ty || raw.format()!=PgValueFormat::Binary || raw.is_null() || raw.as_bytes().map_err(|_|"descriptive sequence bytes refused")?.len()!=*len {return Err("descriptive sequence metadata refused");}
		}
		// 7 protocol bytes, two four-byte headers, int8 and bool = exactly24.
		let value=SequenceState{last_value:row.try_get(0).map_err(|_|"descriptive sequence value refused")?,is_called:row.try_get(1).map_err(|_|"descriptive sequence value refused")?};
		if !value.validate() {return Err("descriptive sequence range refused");}
		deadline_check(deadline)?;
		inspect_catalog_and_privileges(tx).await?;
		if stamp(tx,limits.expected_pg_major).await?!=initial {return Err("descriptive context changed");}
		deadline_check(deadline)?;Ok(value)
	}).await.map_err(|_|"descriptive deadline")??;
	deadline_check(deadline)?;
	Ok(value)
}
#[cfg(test)]
#[path = "state_sql_rows_tests.rs"]
mod tests;
