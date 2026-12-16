use super::{Connection, Context, Digest, PgConnection, Result, Row, Sha256, Value, ensure, json};

use crate::drop_retained;

const SPANSH_REPLAY: i32 = 49;
const RECORD_NAMES: i32 = 59;
const EDDN_OUTCOMES: i32 = 61;
const ENTITY_ANALYZE: i32 = 66;
/// Migrations that lock a populated table, and its name. They give up after a
/// short wait, so that queued readers, writers and maintenance are not held back.
const TABLE_LOCKS: [(i32, &str); 4] = [
	(SPANSH_REPLAY, "system record"),
	(RECORD_NAMES, "system record"),
	(EDDN_OUTCOMES, "worker status"),
	(ENTITY_ANALYZE, "entity"),
];
/// Drops the X/Y index and the views that migration 59 left for old programs.
const DROP_SUPERSEDED: i32 = 64;

const TRANSACTIONAL: &[(i32, &str, &str)] = &[
	(
		44,
		include_str!("../../migrations/0044_galaxy_import_progress.sql"),
		"import progress",
	),
	(
		45,
		include_str!("../../migrations/0045_galaxy_write_timing.sql"),
		"write timing",
	),
	(
		47,
		include_str!("../../migrations/0047_galaxy_shard_import.sql"),
		"shard import",
	),
	(
		48,
		include_str!("../../migrations/0048_galaxy_archive_receipt.sql"),
		"archive receipts",
	),
	(
		SPANSH_REPLAY,
		include_str!("../../migrations/0049_galaxy_spansh_replay.sql"),
		"Spansh replay",
	),
	(
		51,
		include_str!("../../migrations/0051_galaxy_backfill.sql"),
		"backfill cursor",
	),
	(
		52,
		include_str!("../../migrations/0052_galaxy_maintenance.sql"),
		"scheduled maintenance",
	),
	(
		53,
		include_str!("../../migrations/0053_galaxy_body_signal.sql"),
		"body signals",
	),
	(
		54,
		include_str!("../../migrations/0054_galaxy_body_value.sql"),
		"body values",
	),
	(
		56,
		include_str!("../../migrations/0056_galaxy_backfill_toast.sql"),
		"TOAST backfill cursor",
	),
	(
		57,
		include_str!("../../migrations/0057_galaxy_explorer_tile.sql"),
		"explorer tiles",
	),
	(
		58,
		include_str!("../../migrations/0058_galaxy_eddn_worker_status.sql"),
		"EDDN worker status",
	),
	(
		RECORD_NAMES,
		include_str!("../../migrations/0059_galaxy_record_names.sql"),
		"system record names",
	),
	(
		60,
		include_str!("../../migrations/0060_galaxy_query_performance.sql"),
		"query performance",
	),
	(
		EDDN_OUTCOMES,
		include_str!("../../migrations/0061_galaxy_eddn_outcomes.sql"),
		"EDDN outcome totals",
	),
	(
		63,
		include_str!("../../migrations/0063_galaxy_station_stock.sql"),
		"station stock",
	),
	(
		65,
		include_str!("../../migrations/0065_galaxy_body_footfall.sql"),
		"body footfall",
	),
	(
		ENTITY_ANALYZE,
		include_str!("../../migrations/0066_galaxy_entity_analyze.sql"),
		"entity analyze threshold",
	),
	(
		67,
		include_str!("../../migrations/0067_galaxy_body_organic.sql"),
		"body organic",
	),
];

/// Versions of the registered legacy migrations that add relations. Catalogs
/// that enumerate `edda_galaxy` relations must register each version's
/// relations explicitly.
pub fn additive_migration_versions() -> impl Iterator<Item = i32> {
	TRANSACTIONAL
		.iter()
		.map(|&(version, _, _)| version)
		.filter(|version| ![SPANSH_REPLAY, EDDN_OUTCOMES, ENTITY_ANALYZE].contains(version))
}

/// # Errors
/// Returns an error if the migration lock, schema verification, or database operation fails.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	// Serializes concurrent first-time schema installation without global locks.
	sqlx::query("SELECT pg_advisory_xact_lock(3671360036)")
		.execute(&mut *tx)
		.await?;
	let previous_path: String = sqlx::query_scalar("SELECT current_setting('search_path')")
		.fetch_one(&mut *tx)
		.await?;
	sqlx::query("SELECT set_config('search_path','pg_catalog,public',true)")
		.execute(&mut *tx)
		.await?;
	let sql = include_str!("../../migrations/0036_galaxy_state.sql");
	let digest = format!("{:x}", Sha256::digest(sql.as_bytes()));
	let installed: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_galaxy.migration') IS NOT NULL")
			.fetch_one(&mut *tx)
			.await?;
	let schema_exists: bool =
		sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_namespace WHERE nspname='edda_galaxy')")
			.fetch_one(&mut *tx)
			.await?;
	ensure!(
		!schema_exists || installed,
		"untracked galaxy schema; refusing to adopt existing objects"
	);
	if installed {
		check(&mut tx).await?;
	}
	if !installed {
		sqlx::raw_sql(sql).execute(&mut *tx).await?;
		let shape = schema_shape(&mut tx, 36).await?;
		sqlx::query("INSERT INTO edda_galaxy.migration(version,checksum,shape) VALUES(36,$1,$2) ON CONFLICT DO NOTHING").bind(digest).bind(shape).execute(&mut *tx).await?;
	}

	// These changes are independent of the optional concurrent indexes.
	for &(version, sql, name) in TRANSACTIONAL {
		let installed: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM edda_galaxy.migration WHERE version=$1)",
		)
		.bind(version)
		.fetch_one(&mut *tx)
		.await?;
		if !installed {
			if let Some((_, table)) = TABLE_LOCKS.iter().find(|(locks, _)| *locks == version) {
				let previous: String = sqlx::query_scalar("SHOW lock_timeout")
					.fetch_one(&mut *tx)
					.await?;
				sqlx::query("SET LOCAL lock_timeout = '2s'")
					.execute(&mut *tx)
					.await?;
				sqlx::raw_sql(sql).execute(&mut *tx).await.with_context(|| {
					format!("migration {version} ({name}) requires a brief {table} table lock; retry after competing transactions finish")
				})?;
				sqlx::query("SELECT set_config('lock_timeout',$1,true)")
					.bind(previous)
					.execute(&mut *tx)
					.await?;
			} else {
				sqlx::raw_sql(sql).execute(&mut *tx).await?;
			}
			let shape = schema_shape(&mut tx, version).await?;
			sqlx::query(
				"INSERT INTO edda_galaxy.migration(version,checksum,shape) VALUES($1,$2,$3)",
			)
			.bind(version)
			.bind(checksum(sql))
			.bind(shape)
			.execute(&mut *tx)
			.await?;
		}
	}

	sqlx::query("SELECT set_config('search_path',$1,true)")
		.bind(previous_path)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(())
}
async fn schema_shape(db: &mut PgConnection, version: i32) -> Result<Value> {
	Ok(sqlx::query_scalar(include_str!("shape.sql"))
		.bind(version)
		.fetch_one(db)
		.await?)
}
/// The SQL and index names are those of the original schema: the SQL checksum is
/// recorded, and `shape.sql` reports objects under the names they were created
/// with. Use `current_names` for anything that reaches the live catalog.
struct OnlineMigration {
	version: i32,
	sql: &'static str,
	change: Change,
	indexes: &'static [(&'static str, &'static str)],
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
	/// One statement for each index.
	Build,
	/// One statement for each index, then one that runs in the transaction that
	/// records the version. What it drops is there until the version is complete.
	Drop,
}
/// Recorded rows are matched to this list by position, in version order. Give a
/// new online migration a higher version than the last one here.
const ONLINE: &[OnlineMigration] = &[
	OnlineMigration {
		version: 37,
		sql: include_str!("../../migrations/0037_galaxy_commodity_keys.sql"),
		change: Change::Build,
		indexes: &[(
			"galaxy_station_commodity_keys",
			"CREATE INDEX galaxy_station_commodity_keys ON edda_galaxy.entity USING gin (jsonb_path_query_array(data, '$.\"market\".\"commodities\"?(@.type() == \"object\").keyvalue().\"key\"'::jsonpath)) WHERE ((world = 'live'::text) AND (kind = 'station'::text))",
		)],
	},
	OnlineMigration {
		version: 38,
		sql: include_str!("../../migrations/0038_galaxy_station_address.sql"),
		change: Change::Build,
		indexes: &[(
			"galaxy_station_address",
			"CREATE INDEX galaxy_station_address ON edda_galaxy.entity USING btree ((((data -> 'position'::text) ->> 'systemAddress'::text))) WHERE ((world = 'live'::text) AND (kind = 'station'::text))",
		)],
	},
	OnlineMigration {
		version: 46,
		sql: include_str!("../../migrations/0046_galaxy_baseline_system_chunk.sql"),
		change: Change::Build,
		indexes: &[(
			"galaxy_baseline_system_chunk",
			"CREATE INDEX galaxy_baseline_system_chunk ON edda_galaxy.baseline_system USING btree (chunk)",
		)],
	},
	OnlineMigration {
		version: 50,
		sql: include_str!("../../migrations/0050_galaxy_system_lookup.sql"),
		change: Change::Build,
		indexes: &[
			(
				"galaxy_system_prefix",
				"CREATE INDEX galaxy_system_prefix ON edda_galaxy.entity USING btree (lower((data ->> 'name'::text)) text_pattern_ops) WHERE ((world = 'live'::text) AND (kind = 'system'::text))",
			),
			(
				"galaxy_system_xz",
				"CREATE INDEX galaxy_system_xz ON edda_galaxy.entity USING gist (point((((data -> 'coords'::text) ->> 0))::double precision, (((data -> 'coords'::text) ->> 2))::double precision)) WHERE ((world = 'live'::text) AND (kind = 'system'::text))",
			),
		],
	},
	OnlineMigration {
		version: 62,
		sql: include_str!("../../migrations/0062_galaxy_system_search.sql"),
		change: Change::Build,
		indexes: &[
			(
				"galaxy_system_settled_xz",
				"CREATE INDEX galaxy_system_settled_xz ON edda_galaxy.entity USING gist (point((((data -> 'coords'::text) ->> 0))::double precision, (((data -> 'coords'::text) ->> 2))::double precision)) WHERE ((world = 'live'::text) AND (kind = 'system'::text) AND (((data -> 'population'::text) > '0'::jsonb) OR ((data ->> 'allegiance'::text) <> ''::text)))",
			),
			(
				"galaxy_system_described_xz",
				"CREATE INDEX galaxy_system_described_xz ON edda_galaxy.entity USING gist (point((((data -> 'coords'::text) ->> 0))::double precision, (((data -> 'coords'::text) ->> 2))::double precision)) WHERE ((world = 'live'::text) AND (kind = 'system'::text) AND (data ?| '{mainStarClass,bodyCount,population}'::text[]))",
			),
		],
	},
	OnlineMigration {
		version: DROP_SUPERSEDED,
		sql: include_str!("../../migrations/0064_galaxy_drop_superseded.sql"),
		change: Change::Drop,
		indexes: &[(
			"galaxy_system_xy",
			"CREATE INDEX galaxy_system_xy ON edda_galaxy.entity USING gist (point((((data -> 'coords'::text) ->> 0))::double precision, (((data -> 'coords'::text) ->> 1))::double precision)) WHERE ((world = 'live'::text) AND (kind = 'system'::text) AND (data ? 'coords'::text))",
		)],
	},
];
/// Translate online migration SQL or an index name to the schema that migration
/// 59 leaves behind. Online steps always run after the transactional ones.
fn current_names(sql: &str) -> String {
	sql.replace("baseline_system", "system_record_location")
}
pub(crate) fn checksum(sql: &str) -> String {
	format!("{:x}", Sha256::digest(sql.as_bytes()))
}
fn without_online_indexes(
	mut shape: Value,
	migration: &OnlineMigration,
	complete: bool,
) -> Result<Value> {
	let indexes = shape["indexes"]
		.as_array_mut()
		.context("invalid schema shape")?;
	for &(name, definition) in migration.indexes {
		if let Some(i) = indexes.iter().position(|v| v[0] == name) {
			ensure!(
				indexes[i][1] == definition,
				"galaxy schema drift: unexpected online index {name}: {}",
				indexes[i][1]
			);
			indexes.remove(i);
		} else {
			ensure!(!complete, "missing online index {name}");
		}
	}
	Ok(shape)
}
/// Check that `after` is `before` with only this migration's indexes built or
/// dropped. A migration that is not complete can have changed any of them.
fn follows(
	before: &Value,
	after: Value,
	migration: &OnlineMigration,
	complete: bool,
) -> Result<bool> {
	Ok(match migration.change {
		Change::Build => without_online_indexes(after, migration, complete)? == *before,
		Change::Drop => {
			let expected = without_online_indexes(before.clone(), migration, true)?;
			if complete {
				after == expected
			} else {
				without_online_indexes(after, migration, false)? == expected
			}
		}
	})
}
/// What is left of a recorded shape once the retained tables are dropped.
/// Recorded shapes have the names that the tables were created with.
fn without_retained(mut shape: Value) -> Result<Value> {
	let is_dropped = |table: &str| {
		drop_retained::RETAINED_TABLES.contains(&table)
			|| ["baseline_chunk", "baseline_system"].contains(&table)
	};
	for (part, items) in shape.as_object_mut().context("invalid schema shape")? {
		let Some(rows) = items.as_array_mut() else {
			continue;
		};
		rows.retain(|row| {
			let table = match &**part {
				// An index has a name of its own, and its definition names the table.
				"indexes" => row[1]
					.as_str()
					.and_then(|definition| definition.split_once(" ON edda_galaxy."))
					.and_then(|(_, table)| table.split(' ').next()),
				// Both are only about the record tables.
				"names" | "views" => return false,
				_ => row[0].as_str(),
			};
			!table.is_some_and(is_dropped)
		});
		// An aggregate of no rows is null.
		if rows.is_empty() {
			*items = Value::Null;
		}
	}
	Ok(shape)
}
/// Whether every migration that [`migrate`] runs is recorded.
pub(crate) async fn is_complete(db: &mut PgConnection) -> Result<bool> {
	let versions: Vec<i32> = sqlx::query_scalar("SELECT version FROM edda_galaxy.migration")
		.fetch_all(db)
		.await?;
	Ok(TRANSACTIONAL
		.iter()
		.all(|(version, ..)| versions.contains(version)))
}
pub(crate) async fn has_pending(db: &mut PgConnection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT EXISTS(SELECT FROM edda_galaxy.migration WHERE shape ? 'pending')",
	)
	.fetch_one(db)
	.await?)
}
pub(crate) async fn check(db: &mut PgConnection) -> Result<()> {
	let mut rows =
		sqlx::query("SELECT version,checksum,shape FROM edda_galaxy.migration ORDER BY version")
			.fetch_all(&mut *db)
			.await?;
	ensure!(
		rows.first().is_some_and(|r| r.get::<i32, _>(0) == 36),
		"untracked galaxy migration; refusing to adopt existing objects"
	);
	let retained_drop = rows
		.iter()
		.position(|row| row.get::<i32, _>(0) == drop_retained::VERSION)
		.map(|index| rows.remove(index));
	if let Some(row) = &retained_drop {
		ensure!(
			row.get::<String, _>(1) == checksum(drop_retained::SQL),
			"galaxy migration checksum drift: dropped tables"
		);
	}
	let left = |shape: Value| match retained_drop {
		Some(_) => without_retained(shape),
		None => Ok(shape),
	};
	let dropped = rows.iter().any(|row| {
		row.get::<i32, _>(0) == DROP_SUPERSEDED && row.get::<Value, _>(2).get("pending").is_none()
	});
	for &(version, sql, name) in TRANSACTIONAL {
		let shape = schema_shape(db, version).await?;
		if let Some(index) = rows.iter().position(|r| r.get::<i32, _>(0) == version) {
			let migration = rows.remove(index);
			ensure!(
				migration.get::<String, _>(1) == checksum(sql),
				"galaxy migration checksum drift: {name}"
			);
			let mut expected: Value = migration.get(2);
			if version == RECORD_NAMES && dropped {
				expected["views"] = Value::Null;
			}
			ensure!(left(expected)? == shape, "galaxy schema drift: {name}");
		} else {
			ensure!(
				shape
					.as_object()
					.is_some_and(|shape| shape.values().all(Value::is_null)),
				"untracked galaxy {name} schema"
			);
		}
	}

	ensure!(rows.len() <= ONLINE.len() + 1, "unknown galaxy migration");
	ensure!(
		rows[0].get::<String, _>(1)
			== checksum(include_str!("../../migrations/0036_galaxy_state.sql")),
		"galaxy migration checksum drift"
	);
	let mut tracked: Value = rows[0].get(2);
	let mut pending = None;
	for (offset, row) in rows.iter().skip(1).enumerate() {
		let migration = &ONLINE[offset];
		ensure!(
			row.get::<i32, _>(0) == migration.version,
			"unknown galaxy migration"
		);
		ensure!(
			row.get::<String, _>(1) == checksum(migration.sql),
			"galaxy migration checksum drift"
		);
		let next: Value = row.get(2);
		if let Some(base) = next.get("pending") {
			ensure!(
				offset + 2 == rows.len() && next == json!({"pending": tracked}),
				"galaxy schema drift: invalid pending history"
			);
			ensure!(*base == tracked, "galaxy schema drift");
			pending = Some(migration);
		} else {
			ensure!(
				next != tracked && follows(&tracked, next.clone(), migration, true)?,
				"galaxy schema drift: invalid migration history"
			);
			tracked = next;
		}
	}
	let shape = schema_shape(db, 36).await?;
	let current = if let Some(migration) = pending {
		follows(&tracked, shape, migration, false)?
	} else {
		shape == left(tracked)?
	};
	ensure!(current, "galaxy schema drift");
	// Only indexes owned by the latest committed pending intent may be INVALID. Older indexes must remain ready, valid and live throughout recovery.
	let invalid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_index i JOIN pg_class c ON c.oid=i.indexrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_galaxy' AND c.relname::text <> ALL($1::text[]) AND NOT (i.indisvalid AND i.indisready AND i.indislive))")
		.bind(pending.into_iter().flat_map(|m| m.indexes).flat_map(|&(name, _)| [name.to_owned(), current_names(name)]).collect::<Vec<_>>())
		.fetch_one(db).await?;
	ensure!(!invalid, "galaxy schema drift: invalid index");
	Ok(())
}

/// Explicit online upgrade, on a dedicated autocommit connection (not a pool
/// transaction). Uses a session lock and restores session settings on errors.
/// Cancellation requires discarding the connection; persisted pending intent
/// allows a subsequent invocation to recover its own incomplete index.
///
/// # Errors
/// Returns an error if migration state is invalid or a database operation fails.
pub async fn migrate_online(db: &mut PgConnection) -> Result<()> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let settings: (String,String,String) = sqlx::query_as("SELECT current_setting('lock_timeout'),current_setting('statement_timeout'),current_setting('search_path')").fetch_one(&mut *db).await?;
	let mut locked = false;
	let result = async {
		sqlx::query(
			"SELECT set_config('lock_timeout','2s',false),
				set_config('statement_timeout',
					(SELECT greatest(setting::bigint,1800000)::text
					 FROM pg_catalog.pg_settings WHERE name='statement_timeout'),false),
				set_config('search_path','pg_catalog,public',false)",
		)
		.execute(&mut *db)
		.await?;
		// Bounded acquisition: never queue behind another online migrator.
		locked = sqlx::query_scalar("SELECT pg_try_advisory_lock(3671360036)")
			.fetch_one(&mut *db)
			.await?;
		ensure!(locked, "another galaxy migration is running");
		migrate(db).await?;
		upgrade(db).await
	}
	.await;
	let unlock = if locked {
		sqlx::query("SELECT pg_advisory_unlock(3671360036)")
			.execute(&mut *db)
			.await
			.map(|_| ())
	} else {
		Ok(())
	};
	let restore = sqlx::query("SELECT set_config('lock_timeout',$1,false),set_config('statement_timeout',$2,false),set_config('search_path',$3,false)").bind(settings.0).bind(settings.1).bind(settings.2).execute(&mut *db).await;
	result?;
	unlock?;
	restore?;
	Ok(())
}
async fn upgrade(db: &mut PgConnection) -> Result<()> {
	// These are all about the indexes of retained tables.
	if drop_retained::is_retained_dropped(db).await? {
		return Ok(());
	}
	for migration in ONLINE {
		upgrade_step(db, migration).await?;
	}
	Ok(())
}
async fn upgrade_step(db: &mut PgConnection, migration: &OnlineMigration) -> Result<()> {
	// Audit before recording intent, so no arbitrary pre-existing object is adopted.
	check(db).await?;
	let tracked: Option<Value> =
		sqlx::query_scalar("SELECT shape FROM edda_galaxy.migration WHERE version=$1")
			.bind(migration.version)
			.fetch_optional(&mut *db)
			.await?;
	if tracked.as_ref().is_some_and(|v| v.get("pending").is_none()) {
		return Ok(());
	}
	let base = if let Some(intent) = tracked {
		intent["pending"].clone()
	} else {
		let base = schema_shape(db, 36).await?;
		sqlx::query("INSERT INTO edda_galaxy.migration(version,checksum,shape) VALUES($1,$2,$3)")
			.bind(migration.version)
			.bind(checksum(migration.sql))
			.bind(json!({"pending":base}))
			.execute(&mut *db)
			.await?;
		base
	};
	// Each concurrent index must execute as its own autocommit statement.
	let mut statements: Vec<_> =
		if migration.indexes.len() == 1 && migration.change == Change::Build {
			vec![migration.sql]
		} else {
			migration
				.sql
				.split(';')
				.map(str::trim)
				.filter(|s| !s.is_empty())
				.collect()
		};
	let last = match migration.change {
		Change::Build => None,
		Change::Drop => statements.pop(),
	};
	ensure!(
		statements.len() == migration.indexes.len(),
		"invalid online migration SQL"
	);
	for (&(name, _), statement) in migration.indexes.iter().zip(statements) {
		match migration.change {
			Change::Build => {
				ensure_online_index(db, &current_names(name), &current_names(statement)).await?;
			}
			Change::Drop => {
				sqlx::raw_sql(statement).execute(&mut *db).await?;
			}
		}
	}
	check(db).await?;
	let shape = schema_shape(db, 36).await?;
	ensure!(
		follows(&base, shape.clone(), migration, true)?,
		"galaxy schema drift: incomplete online migration"
	);
	if let Some(last) = last {
		return complete_drop(db, migration, last, shape).await;
	}
	// check() tolerates INVALID indexes while intent is pending; never record one.
	let names: Vec<_> = migration
		.indexes
		.iter()
		.map(|&(name, _)| current_names(name))
		.collect();
	let usable: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_index i JOIN pg_class c ON c.oid=i.indexrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_galaxy' AND c.relname::text = ANY($1::text[]) AND i.indisvalid AND i.indisready AND i.indislive")
		.bind(&names)
		.fetch_one(&mut *db)
		.await?;
	ensure!(
		usize::try_from(usable)? == names.len(),
		"online index is not valid"
	);
	sqlx::query("UPDATE edda_galaxy.migration SET shape=$1 WHERE version=$2")
		.bind(shape)
		.bind(migration.version)
		.execute(&mut *db)
		.await?;
	check(db).await
}

/// Run the last statement of a drop and record the version together. A store
/// without the dropped relations therefore always says so.
async fn complete_drop(
	db: &mut PgConnection,
	migration: &OnlineMigration,
	statement: &'static str,
	shape: Value,
) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql(statement).execute(&mut *tx).await?;
	sqlx::query("UPDATE edda_galaxy.migration SET shape=$1 WHERE version=$2")
		.bind(shape)
		.bind(migration.version)
		.execute(&mut *tx)
		.await?;
	check(&mut tx).await?;
	tx.commit().await?;
	Ok(())
}

async fn ensure_online_index(db: &mut PgConnection, name: &str, statement: &str) -> Result<()> {
	let qualified = format!("edda_galaxy.{name}");
	let state: Option<bool> = sqlx::query_scalar("SELECT i.indisvalid AND i.indisready AND i.indislive FROM pg_index i WHERE i.indexrelid=to_regclass($1)")
		.bind(&qualified).fetch_optional(&mut *db).await?;
	if state == Some(false) {
		// check() validated committed intent, canonical definitions and older indexes.
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"DROP INDEX CONCURRENTLY {qualified}"
		)))
		.execute(&mut *db)
		.await?;
	}
	if state != Some(true) {
		sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
			.execute(db)
			.await?;
	}
	Ok(())
}

/// Run the documented rollback of migration 0064.
#[cfg(test)]
pub(crate) async fn undo_drop(db: &mut PgConnection) -> Result<()> {
	// Each concurrent statement needs a message of its own.
	let (indexes, views) = include_str!("rollback_0064.sql")
		.split_once("BEGIN;")
		.context("rollback statements")?;
	for statement in indexes.split_inclusive(";\n") {
		sqlx::raw_sql(statement).execute(&mut *db).await?;
	}
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("BEGIN;{views}")))
		.execute(db)
		.await?;
	Ok(())
}

#[cfg(test)]
mod index_tests;
