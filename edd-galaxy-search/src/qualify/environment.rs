//! What decides plans and work besides the request.
use super::Reason;
use crate::measure;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, types::Json};
use std::collections::{BTreeMap, BTreeSet};

/// Below this size a table counts as this large. A small one can grow many times
/// over and still take a few milliseconds to read.
const SMALL_TABLE: u64 = 1024 * 1024;

/// The state of a galaxy database, as far as catalogs tell it. It has no rows of the
/// galaxy.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
	/// When it was read, by the clock of the database.
	pub read_at: DateTime<Utc>,
	/// The operator's name for the hardware and its usual load. Nothing here can see
	/// those, so evidence counts only where the operator gives the same name.
	pub deployment: String,
	/// `server_version_num`.
	pub postgres: i32,
	/// The migrations of the schema `galaxy`.
	pub migrations: BTreeSet<i32>,
	/// The definitions of its indexes that the planner may use.
	pub indexes: BTreeSet<String>,
	/// Settings of the session that decide plans, memory and reading.
	pub settings: BTreeMap<String, String>,
	/// Tables without their indexes, partitions added up.
	pub table_bytes: BTreeMap<String, u64>,
}

impl Environment {
	/// Reads the catalogs. Use a session with the login and the settings that searches
	/// have, because both can change plans.
	///
	/// # Errors
	/// Returns an error if the database cannot be read or has no galaxy schema.
	pub async fn read(db: &mut PgConnection, deployment: &str) -> Result<Self> {
		let _measured = measure::statement();
		let environment: Json<Self> = sqlx::query_scalar(
			"SELECT jsonb_build_object(
				'read_at', clock_timestamp(),
				'deployment', $1::text,
				'postgres', current_setting('server_version_num')::int,
				'migrations', ARRAY(SELECT version FROM galaxy.migration),
				'indexes', ARRAY(SELECT pg_get_indexdef(i.indexrelid) FROM pg_index AS i
					JOIN pg_class AS c ON c.oid = i.indrelid
					WHERE c.relnamespace = 'galaxy'::regnamespace AND i.indisvalid AND i.indisready),
				'settings', (SELECT jsonb_object_agg(name, coalesce(setting, '')) FROM pg_settings
					WHERE category LIKE 'Query Tuning%' OR category LIKE 'Resource Usage%'),
				'table_bytes', (SELECT coalesce(jsonb_object_agg(name, bytes), '{}') FROM (
					SELECT root.relname AS name, sum(pg_relation_size(c.oid))::bigint AS bytes
					FROM pg_class AS c
					JOIN pg_class AS root ON root.oid = coalesce(pg_partition_root(c.oid), c.oid)
					WHERE c.relnamespace = 'galaxy'::regnamespace AND c.relkind IN ('r', 'p', 'm')
					GROUP BY root.relname) AS sizes))",
		)
		.bind(deployment)
		.fetch_one(db)
		.await?;
		Ok(environment.0)
	}

	/// Why evidence from here does not hold there, or nothing if it does.
	#[must_use]
	pub fn difference(&self, other: &Self, max_size_change: f64) -> Option<Reason> {
		if self.deployment != other.deployment {
			return Some(Reason::DeploymentChanged);
		}
		if self.postgres != other.postgres {
			return Some(Reason::PostgresChanged);
		}
		if (&self.migrations, &self.indexes) != (&other.migrations, &other.indexes) {
			return Some(Reason::SchemaChanged);
		}
		if self.settings != other.settings {
			return Some(Reason::SettingsChanged);
		}
		let changed = self
			.table_bytes
			.keys()
			.chain(other.table_bytes.keys())
			.any(|table| {
				let size = |of: &Self| of.table_bytes.get(table).copied().unwrap_or(0);
				let (one, two) = (size(self).max(SMALL_TABLE), size(other).max(SMALL_TABLE));
				#[expect(
					clippy::cast_precision_loss,
					reason = "a ratio of sizes needs no exact bytes"
				)]
				let ratio = one.max(two) as f64 / one.min(two) as f64;
				ratio > max_size_change
			});
		changed.then_some(Reason::SizeChanged)
	}
}
