use super::DashboardDatabase;
use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;

/// The tables that merges change. The others hardly ever change.
pub(crate) const TABLES: [&str; 17] = [
	"system",
	"system_faction",
	"system_conflict",
	"system_power",
	"system_signal",
	"body",
	"ring",
	"body_signal",
	"body_claim",
	"body_organism",
	"station",
	"market",
	"faction",
	"price_history",
	"population_history",
	"influence_history",
	"unmapped_fact",
];

/// The name of a table in the typed `galaxy` schema.
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String")]
pub(crate) struct Table(String);

impl Table {
	pub(crate) fn name(&self) -> &str {
		&self.0
	}
}

impl TryFrom<String> for Table {
	type Error = &'static str;

	fn try_from(name: String) -> std::result::Result<Self, Self::Error> {
		if TABLES.contains(&&*name) {
			Ok(Self(name))
		} else {
			Err("not a table to maintain")
		}
	}
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Command {
	Analyze,
	Vacuum,
}

impl Command {
	pub(crate) fn sql(self) -> &'static str {
		match self {
			Self::Analyze => "ANALYZE",
			Self::Vacuum => "VACUUM (ANALYZE)",
		}
	}
}

impl DashboardDatabase {
	/// The sizes and use of the galaxy tables and indexes.
	pub(crate) async fn storage(&self) -> Result<Value> {
		let mut db = self.0.acquire().await?;
		let mut tx = db.begin().await?;
		sqlx::query("SET TRANSACTION READ ONLY")
			.execute(&mut *tx)
			.await?;
		sqlx::query("SET LOCAL statement_timeout='5000ms'")
			.execute(&mut *tx)
			.await?;
		let database: Value = sqlx::query_scalar(
			"SELECT jsonb_build_object('name',d.datname,'size_bytes',\
			pg_database_size(d.datname),'connections',d.numbackends,'commits',d.xact_commit,\
			'rollbacks',d.xact_rollback,'deadlocks',d.deadlocks,'stats_reset',d.stats_reset,\
			'cache_hit_ratio',CASE WHEN d.blks_hit+d.blks_read>0 THEN \
			d.blks_hit::numeric/(d.blks_hit+d.blks_read) ELSE NULL END,'maintenance_user',\
			current_user) FROM pg_stat_database d \
			WHERE datname=current_database()",
		)
		.fetch_one(&mut *tx)
		.await?;
		let mut tables: Vec<Value> = sqlx::query_scalar(
			"SELECT jsonb_build_object('schema',s.schemaname,'name',s.relname,'description',\
			obj_description(s.relid,'pg_class'),'table_bytes',pg_table_size(s.relid),\
			'index_bytes',pg_indexes_size(s.relid),'total_bytes',\
			pg_total_relation_size(s.relid),'live_rows_estimate',s.n_live_tup,\
			'dead_rows_estimate',s.n_dead_tup,'last_vacuum',s.last_vacuum,'last_autovacuum',\
			s.last_autovacuum,'last_analyze',s.last_analyze,'last_autoanalyze',\
			s.last_autoanalyze,'inserts_since_stats_reset',s.n_tup_ins,\
			'updates_since_stats_reset',s.n_tup_upd,'deletes_since_stats_reset',s.n_tup_del,\
			'can_maintain',pg_has_role(c.relowner,'USAGE') OR EXISTS(SELECT 1 FROM pg_roles \
			r WHERE r.rolname=current_user AND r.rolsuper)) \
			FROM pg_stat_user_tables s JOIN pg_class c ON c.oid=s.relid \
			WHERE s.schemaname IN ('galaxy','edda_galaxy') \
			ORDER BY pg_total_relation_size(s.relid) DESC LIMIT 128",
		)
		.fetch_all(&mut *tx)
		.await?;
		let mut indexes: Vec<Value> = sqlx::query_scalar(
			"SELECT jsonb_build_object('schema',schemaname,'name',indexrelname,'table',\
			relname,'bytes',pg_relation_size(indexrelid),'scans',idx_scan) \
			FROM pg_stat_user_indexes \
			WHERE schemaname IN ('galaxy','edda_galaxy') \
			ORDER BY pg_relation_size(indexrelid) DESC LIMIT 128",
		)
		.fetch_all(&mut *tx)
		.await?;
		describe(&mut tables);
		describe(&mut indexes);
		let activity: Value = sqlx::query_scalar(
			"SELECT jsonb_build_object('active',count(*) FILTER(WHERE state='active'),\
			'idle_in_transaction',count(*) FILTER(WHERE state LIKE 'idle in transaction%'),\
			'waiting',count(*) FILTER(WHERE wait_event_type='Lock'),'autovacuum',count(*) \
			FILTER(WHERE backend_type='autovacuum worker'),'longest_transaction_seconds',\
			max(extract(epoch from clock_timestamp()-xact_start))) \
			FROM pg_stat_activity WHERE datname=current_database() \
			AND pid<>pg_backend_pid()",
		)
		.fetch_one(&mut *tx)
		.await?;
		tx.commit().await?;
		Ok(
			json!({"status":"available","sampled_at_unix":crate::now(),"database":database,"tables":tables,"indexes":indexes,"activity":activity,
		"accounting":"Table bytes include TOAST; indexes are added once. Database size excludes source \
		files, raw queue, WAL and backups. Row/dead-row counts are PostgreSQL estimates; \
		dead rows are not a bloat measurement."}),
		)
	}

	/// Runs outside a transaction, as `VACUUM` has to.
	pub(crate) async fn maintain(&self, command: Command, table: &Table) -> Result<()> {
		let sql = format!("{} galaxy.\"{}\"", command.sql(), table.name());
		sqlx::query(sqlx::AssertSqlSafe(sql))
			.execute(&self.0)
			.await?;
		Ok(())
	}
}

/// Adds what each table or index is for, and whether maintenance may run on it.
fn describe(rows: &mut [Value]) {
	for row in rows {
		let name = row["name"].as_str().unwrap_or_default();
		let typed = row["schema"] == "galaxy";
		let description = if typed {
			edd_galaxy_store::description(name)
		} else {
			edd_galaxy::table_description(name).or_else(|| edd_galaxy::index_description(name))
		};
		let offered = typed && TABLES.contains(&name);
		if let Some(description) = description {
			row["description"] = json!(description);
		}
		if let Some(owner) = row["can_maintain"].as_bool() {
			row["can_maintain"] = json!(owner && offered);
		}
	}
}
