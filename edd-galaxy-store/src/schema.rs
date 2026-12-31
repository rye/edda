//! Creating the schema and keeping its vocabularies up to date.
use crate::{copy::Rows, send};
use anyhow::{Context, Result, ensure};
use edd_galaxy_model::{
	catalog::{COMMODITIES, MODULES, ONFOOT_MATERIALS, SHIPS},
	names::{regions, sectors},
	vocabulary::{ALL, FIRST_NEW_CODE},
};
use sqlx::{Connection, PgConnection};
use std::time::{Duration, Instant};

const TABLES: i32 = 69;
const INDEXES: i32 = 70;
/// What changed after the schema was first in use, in order.
const CHANGES: [(i32, &str); 7] = [
	(
		71,
		include_str!("../../migrations/0071_galaxy_region_names.sql"),
	),
	(
		72,
		include_str!("../../migrations/0072_galaxy_history_time.sql"),
	),
	(
		73,
		include_str!("../../migrations/0073_galaxy_system_unseen.sql"),
	),
	(
		74,
		include_str!("../../migrations/0074_galaxy_carrier_materials.sql"),
	),
	(
		75,
		include_str!("../../migrations/0075_galaxy_codex_held_messages.sql"),
	),
	(
		76,
		include_str!("../../migrations/0076_galaxy_body_value.sql"),
	),
	(
		78,
		include_str!("../../migrations/0078_galaxy_market_system.sql"),
	),
];
const FIRST_INDEXES: &str = include_str!("../../migrations/0070_galaxy_indexes.sql");
/// Indexes on tables that are in use, with their names. They only make reading
/// faster, so nothing has to wait for them.
const LATER_INDEXES: [(i32, &[&str], &str); 2] = [
	(
		77,
		&["system_region"],
		include_str!("../../migrations/0077_galaxy_system_region.sql"),
	),
	(
		84,
		&["market_wanted", "market_in_stock"],
		include_str!("../../migrations/0084_galaxy_market_offers.sql"),
	),
];
/// The lock of everything that changes the schema.
const LOCK: i64 = 0x6761_6c61_7879;
/// The lock of building [`LATER_INDEXES`].
const INDEX_LOCK: i64 = LOCK + 1;
/// The lock that every session of a load shares, and that whoever builds the
/// first indexes takes alone.
pub(crate) const LOAD_LOCK: i64 = LOCK + 2;
/// How long to wait for the sessions of a program that has just ended.
pub(crate) const PATIENCE: Duration = Duration::from_secs(3);
/// How long to wait for another program that installs an empty schema.
const INSTALL_PATIENCE: Duration = Duration::from_secs(30);

/// Creates what is missing of the schema and adds the model's new terms.
///
/// It sets up an empty database, and brings an existing store up to date after an update of
/// the program. It does what [`create_tables`] and [`create_indexes`] do. Don't call it
/// between a [`load()`](crate::load()) and [`finish_load`](crate::finish_load), because a
/// load refuses a store with indexes.
///
/// A store can stay in use. Changes of its tables can make others wait until they are
/// done. A new index can take long, but others read and write while it is built.
///
/// # Errors
/// Returns an error if a statement fails, if the database was set up by a newer program, or
/// if the store is being loaded or finished. Tables and indexes that were already committed
/// are kept.
pub async fn install(db: &mut PgConnection) -> Result<()> {
	set_up(db, true).await
}

/// Builds the indexes, after the tables if they are wanted, while no load can run.
async fn set_up(db: &mut PgConnection, with_tables: bool) -> Result<()> {
	// A load refuses a store with its first indexes, which can stay in use.
	let is_locked = !is_applied(db, INDEXES).await?;
	if is_locked {
		lock_out_loads(db, INSTALL_PATIENCE).await?;
	}
	let result = async {
		if with_tables {
			create_tables(db).await?;
		}
		build_indexes(db, |_| Ok(())).await
	}
	.await;
	if is_locked {
		let unlocked = unlock_loads(db).await;
		result?;
		return unlocked;
	}
	result
}

/// Takes [`LOAD_LOCK`] alone. It waits only as long as `patience` for another
/// program that has it so, and at most [`PATIENCE`] for a load.
pub(crate) async fn lock_out_loads(db: &mut PgConnection, patience: Duration) -> Result<()> {
	let start = Instant::now();
	loop {
		let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
			.bind(LOAD_LOCK)
			.fetch_one(&mut *db)
			.await?;
		if locked {
			return Ok(());
		}
		let is_loading: bool = sqlx::query_scalar(
			"SELECT EXISTS (SELECT FROM pg_locks
				WHERE locktype = 'advisory' AND mode = 'ShareLock' AND granted AND objsubid = 1
					AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
					AND (classid::bigint << 32 | objid::bigint) = $1)",
		)
		.bind(LOAD_LOCK)
		.fetch_one(&mut *db)
		.await?;
		let waited = start.elapsed();
		ensure!(
			waited < patience && !(is_loading && waited >= PATIENCE),
			"a load, an install or another finish is running, or the server has not noticed yet \
			that one was interrupted; pg_stat_activity shows its sessions"
		);
		tokio::time::sleep(Duration::from_millis(250)).await;
	}
}

pub(crate) async fn unlock_loads(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SELECT pg_advisory_unlock($1)")
		.bind(LOAD_LOCK)
		.execute(db)
		.await?;
	Ok(())
}

/// Applies the changes that the schema does not have yet.
async fn change(db: &mut PgConnection) -> Result<()> {
	let mut changed = false;
	for (version, statements) in CHANGES {
		if !is_applied(db, version).await? {
			sqlx::raw_sql(statements)
				.execute(&mut *db)
				.await
				.with_context(|| format!("failed to apply galaxy migration {version}"))?;
			record(db, version).await?;
			changed = true;
		}
	}
	if changed {
		grant_reader(db).await?;
	}
	Ok(())
}

/// Builds the later indexes that are missing while others read and write.
async fn create_later_indexes(
	db: &mut PgConnection,
	before: impl Fn(&str) -> Result<()> + Send + Sync,
) -> Result<()> {
	// The build waits for every older transaction. One that waits for a lock of
	// this session would never end, so nobody may wait for this one.
	while !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)")
		.bind(INDEX_LOCK)
		.fetch_one(&mut *db)
		.await?
	{
		tokio::time::sleep(Duration::from_secs(1)).await;
	}
	let result = create_locked(db, before).await;
	sqlx::query("SELECT pg_advisory_unlock($1)")
		.bind(INDEX_LOCK)
		.execute(db)
		.await?;
	result
}

async fn create_locked(
	db: &mut PgConnection,
	before: impl Fn(&str) -> Result<()> + Send + Sync,
) -> Result<()> {
	for (version, names, script) in LATER_INDEXES {
		if is_applied(db, version).await? {
			continue;
		}
		// An interrupted build leaves an index that is kept up to date but that no
		// query uses.
		let broken: Vec<String> = sqlx::query_scalar(
			"SELECT name FROM unnest($1) AS name JOIN pg_index
				ON indexrelid = to_regclass('galaxy.' || name) AND NOT indisvalid",
		)
		.bind(names)
		.fetch_all(&mut *db)
		.await?;
		for name in broken {
			sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
				"DROP INDEX CONCURRENTLY galaxy.{name}"
			)))
			.execute(&mut *db)
			.await?;
		}
		for statement in statements(script) {
			before(statement)?;
			sqlx::raw_sql(statement)
				.execute(&mut *db)
				.await
				.with_context(|| format!("failed to apply galaxy migration {version}"))?;
		}
		record(db, version).await?;
	}
	Ok(())
}

/// Creates the tables and applies later changes, all or none, without the indexes
/// that a first load builds at its end.
///
/// # Errors
/// Returns an error if a statement fails, or if the database was set up by a newer program.
/// Nothing is changed then.
pub async fn create_tables(db: &mut PgConnection) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(LOCK)
		.execute(&mut *tx)
		.await?;
	if !is_applied(&mut tx, TABLES).await? {
		sqlx::raw_sql(include_str!("../../migrations/0069_galaxy_schema.sql"))
			.execute(&mut *tx)
			.await
			.context("failed to create the galaxy schema")?;
		fill_names(&mut tx).await?;
		record(&mut tx, TABLES).await?;
		grant_reader(&mut tx).await?;
	}
	refuse_newer(&mut tx).await?;
	// The first load fills columns that these add.
	change(&mut tx).await?;
	add_terms(&mut tx).await?;
	tx.commit().await?;
	Ok(())
}

async fn refuse_newer(db: &mut PgConnection) -> Result<()> {
	let newest: i32 = sqlx::query_scalar("SELECT max(version) FROM galaxy.migration")
		.fetch_one(db)
		.await?;
	let known = CHANGES
		.map(|(version, _)| version)
		.into_iter()
		.chain(LATER_INDEXES.map(|(version, ..)| version))
		.max();
	ensure!(
		Some(newest) <= known,
		"a newer program set up the galaxy schema (version {newest})"
	);
	Ok(())
}

/// Refuses tables that another version of the program loaded. The load fills
/// columns that the changes add, so adding them afterward would leave them empty.
pub(crate) async fn check_tables(db: &mut PgConnection) -> Result<()> {
	refuse_newer(db).await?;
	let mut missing = Vec::new();
	for (version, _) in CHANGES {
		if !is_applied(db, version).await? {
			missing.push(version);
		}
	}
	ensure!(
		missing.is_empty(),
		"an older program loaded the store, without the galaxy migrations {missing:?}. Finish it \
		with that program, or load the dump into a new store with this one"
	);
	Ok(())
}

/// Creates the keys and indexes. If this is interrupted, the next time goes on with the
/// first one that is missing.
///
/// [`install`] and [`finish_load`](crate::finish_load) do it too. Call it alone only if you
/// want nothing else of what they do.
///
/// # Errors
/// Returns an error if a statement fails, or if the store is being loaded, installed or
/// finished. The indexes that were already built are kept.
pub async fn create_indexes(db: &mut PgConnection) -> Result<()> {
	set_up(db, false).await
}

/// Like [`create_indexes`], for a caller that keeps loads out. `before` is called
/// with each statement that is about to run, and an error from it ends the
/// building.
pub(crate) async fn build_indexes(
	db: &mut PgConnection,
	before: impl Fn(&str) -> Result<()> + Send + Sync,
) -> Result<()> {
	for (step, statement) in (0_i64..).zip(statements(FIRST_INDEXES)) {
		let mut tx = db.begin().await?;
		sqlx::query("SELECT pg_advisory_xact_lock($1)")
			.bind(LOCK)
			.execute(&mut *tx)
			.await?;
		let is_new = sqlx::query(
			"INSERT INTO galaxy.progress (task, step) \
			VALUES ('indexes', $1) ON CONFLICT DO NOTHING",
		)
		.bind(step)
		.execute(&mut *tx)
		.await?
		.rows_affected();
		if is_new == 1 {
			before(statement)?;
			sqlx::raw_sql(statement)
				.execute(&mut *tx)
				.await
				.with_context(|| format!("failed: {statement}"))?;
		}
		tx.commit().await?;
	}
	sqlx::query("INSERT INTO galaxy.migration (version) VALUES ($1) ON CONFLICT DO NOTHING")
		.bind(INDEXES)
		.execute(&mut *db)
		.await?;
	create_later_indexes(db, before).await
}

/// The keys and indexes that a finished store has besides those that come with
/// the tables: what the scripts create and don't drop again.
fn index_names() -> Vec<String> {
	let mut names = Vec::new();
	let scripts = LATER_INDEXES.map(|(_, _, script)| script);
	for statement in [FIRST_INDEXES]
		.into_iter()
		.chain(scripts)
		.flat_map(statements)
	{
		let words: Vec<_> = statement
			.lines()
			.filter(|line| !line.starts_with("--"))
			.flat_map(str::split_whitespace)
			.collect();
		match words[..] {
			["ALTER", "TABLE", table, "ADD", "PRIMARY", "KEY", ..] => {
				names.push(format!("{}_pkey", table.trim_start_matches("galaxy.")));
			}
			[
				"CREATE",
				"INDEX",
				"CONCURRENTLY",
				"IF",
				"NOT",
				"EXISTS",
				name,
				..,
			]
			| ["CREATE", "INDEX", name, ..] => names.push(name.to_owned()),
			["DROP", "INDEX", .., name] => {
				let name = name.trim_start_matches("galaxy.").trim_end_matches(';');
				names.retain(|one| one != name);
			}
			_ => {}
		}
	}
	names
}

/// The names of the indexes that are missing or that queries cannot use.
pub(crate) async fn unusable_indexes(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT name FROM unnest($1::text[]) AS name
		WHERE NOT EXISTS (SELECT FROM pg_index
			WHERE indexrelid = to_regclass('galaxy.' || name) AND indisvalid AND indisready)",
	)
	.bind(index_names())
	.fetch_all(db)
	.await?)
}

fn statements(script: &str) -> impl Iterator<Item = &str> {
	script
		.split_inclusive(";\n")
		.map(str::trim)
		.filter(|statement| !statement.is_empty())
}

/// Whether the schema is there with its first indexes and every change, so that
/// reports can be merged.
///
/// Indexes that were added later may still be missing. The searches need some of those
/// changes only, so `edd-galaxy-search` has an `is_ready` of its own, which can be true
/// while this is false.
///
/// # Errors
/// Returns an error if the database cannot be read.
pub async fn is_ready(db: &mut PgConnection) -> Result<bool> {
	for version in CHANGES
		.map(|(version, _)| version)
		.into_iter()
		.chain([INDEXES])
	{
		if !is_applied(db, version).await? {
			return Ok(false);
		}
	}
	Ok(true)
}

async fn is_applied(db: &mut PgConnection, version: i32) -> Result<bool> {
	let exists: bool = sqlx::query_scalar("SELECT to_regclass('galaxy.migration') IS NOT NULL")
		.fetch_one(&mut *db)
		.await?;
	if !exists {
		return Ok(false);
	}
	Ok(
		sqlx::query_scalar("SELECT EXISTS (SELECT FROM galaxy.migration WHERE version = $1)")
			.bind(version)
			.fetch_one(db)
			.await?,
	)
}

async fn record(db: &mut PgConnection, version: i32) -> Result<()> {
	sqlx::query("INSERT INTO galaxy.migration (version) VALUES ($1)")
		.bind(version)
		.execute(db)
		.await?;
	Ok(())
}

async fn fill_names(db: &mut PgConnection) -> Result<()> {
	let mut rows = Rows::new(4);
	for (sector, name) in sectors() {
		let [x, y, z] = sector.0.map(i16::from);
		rows.row().put(x).put(y).put(z).put(name);
	}
	send(db, "galaxy.sector (x, y, z, name)", &mut rows).await?;
	let mut rows = Rows::new(6);
	for region in regions() {
		let [x, y, z] = region
			.corner
			.map(|at| i16::try_from(at).unwrap_or(i16::MAX));
		rows.row()
			.put(region.id.0)
			.put(region.name)
			.put(i16::from(region.size))
			.put(x)
			.put(y)
			.put(z);
	}
	send(db, "galaxy.region (id, name, size, x, y, z)", &mut rows).await
}

/// Adds the terms that the model has gained since the last time, and corrects
/// names that it has changed.
async fn add_terms(db: &mut PgConnection) -> Result<()> {
	let (mut vocabularies, mut codes, mut names) = (Vec::new(), Vec::new(), Vec::new());
	for vocabulary in ALL {
		if matches!(
			vocabulary.name,
			"commodity" | "module" | "ship" | "onfoot_material"
		) {
			continue;
		}
		for term in vocabulary.terms() {
			ensure!(term.code < FIRST_NEW_CODE);
			vocabularies.push(vocabulary.name);
			codes.push(term.code);
			names.push(&*term.name);
		}
	}
	sqlx::query(
		"INSERT INTO galaxy.term AS t (vocabulary, code, name, known)
		SELECT *, true FROM unnest($1::text[], $2::smallint[], $3::text[])
		ON CONFLICT (vocabulary, code) DO UPDATE SET name = excluded.name
		WHERE t.name <> excluded.name",
	)
	.bind(&vocabularies)
	.bind(&codes)
	.bind(&names)
	.execute(&mut *db)
	.await?;

	let ids = |count: usize| (1..=i16::try_from(count).unwrap_or(i16::MAX)).collect::<Vec<_>>();
	let items = &*COMMODITIES;
	sqlx::query(
		"INSERT INTO galaxy.commodity AS t (id, symbol, game_id, name, category, rare)
		SELECT * FROM unnest($1::smallint[], $2::text[], $3::bigint[], $4::text[], $5::text[],
			$6::boolean[])
		ON CONFLICT (id) DO UPDATE SET symbol = excluded.symbol, game_id = excluded.game_id,
			name = excluded.name, category = excluded.category, rare = excluded.rare
		WHERE t IS DISTINCT FROM excluded",
	)
	.bind(ids(items.len()))
	.bind(items.iter().map(|one| one.symbol).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.game_id).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.name).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.category).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.rare).collect::<Vec<_>>())
	.execute(&mut *db)
	.await?;

	let items = &*MODULES;
	sqlx::query(
		"INSERT INTO galaxy.module AS t (id, symbol, game_id, name, category, class, rating, ship)
		SELECT * FROM unnest($1::smallint[], $2::text[], $3::bigint[], $4::text[], $5::text[],
			$6::smallint[], $7::text[], $8::text[])
		ON CONFLICT (id) DO UPDATE SET symbol = excluded.symbol, game_id = excluded.game_id,
			name = excluded.name, category = excluded.category, class = excluded.class,
			rating = excluded.rating, ship = excluded.ship
		WHERE t IS DISTINCT FROM excluded",
	)
	.bind(ids(items.len()))
	.bind(items.iter().map(|one| one.symbol).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.game_id).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.name).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.category).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.class).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.rating).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.ship).collect::<Vec<_>>())
	.execute(&mut *db)
	.await?;

	let items = &*SHIPS;
	sqlx::query(
		"INSERT INTO galaxy.ship AS t (id, symbol, game_id, name)
		SELECT * FROM unnest($1::smallint[], $2::text[], $3::bigint[], $4::text[])
		ON CONFLICT (id) DO UPDATE SET symbol = excluded.symbol, game_id = excluded.game_id,
			name = excluded.name
		WHERE t IS DISTINCT FROM excluded",
	)
	.bind(ids(items.len()))
	.bind(items.iter().map(|one| one.symbol).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.game_id).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.name).collect::<Vec<_>>())
	.execute(&mut *db)
	.await?;

	let items = &*ONFOOT_MATERIALS;
	sqlx::query(
		"INSERT INTO galaxy.onfoot_material AS t (id, symbol, game_id, name, category)
		SELECT * FROM unnest($1::smallint[], $2::text[], $3::bigint[], $4::text[], $5::text[])
		ON CONFLICT (id) DO UPDATE SET symbol = excluded.symbol, game_id = excluded.game_id,
			name = excluded.name, category = excluded.category
		WHERE t IS DISTINCT FROM excluded",
	)
	.bind(ids(items.len()))
	.bind(items.iter().map(|one| one.symbol).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.game_id).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.name).collect::<Vec<_>>())
	.bind(items.iter().map(|one| one.category).collect::<Vec<_>>())
	.execute(db)
	.await?;
	Ok(())
}

/// Lets the role that serves public queries read the schema, if there is one.
async fn grant_reader(db: &mut PgConnection) -> Result<()> {
	let bound: bool =
		sqlx::query_scalar("SELECT to_regclass('edda_runtime.role_binding') IS NOT NULL")
			.fetch_one(&mut *db)
			.await?;
	if !bound {
		return Ok(());
	}
	let reader: Option<String> = sqlx::query_scalar(
		"SELECT quote_ident(roles->>'public_reader') \
		FROM edda_runtime.role_binding WHERE singleton",
	)
	.fetch_optional(&mut *db)
	.await?
	.flatten();
	let Some(reader) = reader else { return Ok(()) };
	let privileged: bool = sqlx::query_scalar(
		"SELECT rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls
		FROM pg_roles WHERE quote_ident(rolname) = $1",
	)
	.bind(&reader)
	.fetch_one(&mut *db)
	.await?;
	ensure!(!privileged, "unsafe galaxy reader role");
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"GRANT USAGE ON SCHEMA galaxy TO {reader};
		GRANT SELECT ON ALL TABLES IN SCHEMA galaxy TO {reader}"
	)))
	.execute(db)
	.await?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_index_script_says_what_a_finished_store_has() {
		let names = index_names();
		assert_eq!(
			names,
			[
				"system_pkey",
				"body_pkey",
				"ring_pkey",
				"body_signal_pkey",
				"market_pkey",
				"system_cell",
				"system_populated_cell",
				"system_name",
				"system_faction_faction",
				"system_signal_kind",
				"body_signal_signal",
				"body_name",
				"station_system",
				"station_cell",
				"station_name",
				"station_services",
				"station_modules",
				"station_ships",
				"system_region",
				"market_wanted",
				"market_in_stock",
			]
		);
		for (_, later, _) in LATER_INDEXES {
			assert!(later.iter().all(|one| names.iter().any(|name| name == one)));
		}
	}
}
