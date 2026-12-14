//! Test-only catalog/read-privilege preflight. No application row extraction.
use super::*;
use sqlx::{Postgres, Row, Transaction};
type Result<T> = std::result::Result<T, &'static str>;
const VIEWS: &[&str] = &[
	"edda_galaxy_v1.legacy_overlay",
	"edda_market.current",
	"edda_market.retained_history",
];
// Relations added by registered legacy galaxy migrations, required by name,
// kind and persistence once their version is recorded. Legacy migration shape
// checks cover their columns. Component dumps keep their data and the coverage
// sequence value; the descriptive row proof omits their contents. A unit test
// fails when edda_galaxy registers an additive migration missing from this list.
const ADDITIVE_RELATIONS: &[(i32, &str, &str)] = &[
	(44, "edda_galaxy.import_progress", "r"),
	(44, "edda_galaxy.coverage_snapshot", "r"),
	(44, "edda_galaxy.coverage_snapshot_id_seq", "S"),
	(44, "edda_galaxy.coverage_import_categories", "r"),
	(45, "edda_galaxy.write_timing", "r"),
	(47, "edda_galaxy.shard_import", "r"),
	(48, "edda_galaxy.archive_receipt", "r"),
	(51, "edda_galaxy.backfill_cursor", "r"),
	(52, "edda_galaxy.maintenance_lease", "r"),
	(52, "edda_galaxy.maintenance_status", "r"),
	(53, "edda_galaxy.body_signal", "r"),
	(54, "edda_galaxy.body_value", "r"),
	(56, "edda_galaxy.backfill_toast_cursor", "r"),
	(57, "edda_galaxy.explorer_generation", "r"),
	(57, "edda_galaxy.explorer_tile", "r"),
	(58, "edda_galaxy.eddn_worker_status", "r"),
	(58, "edda_galaxy.eddn_recent_outcome", "r"),
	// Old names of the system record tables. Migration 0064 drops them.
	(59, "edda_galaxy.baseline_chunk", "v"),
	(59, "edda_galaxy.baseline_system", "v"),
	(60, "edda_galaxy.query_statement", "r"),
	(60, "edda_galaxy.query_component", "r"),
	(60, "edda_galaxy.query_window", "r"),
	(60, "edda_galaxy.query_window_summary", "r"),
	(60, "edda_galaxy.query_finding", "r"),
	(60, "edda_galaxy.query_collector_status", "r"),
	(63, "edda_galaxy.station_stock", "r"),
	(65, "edda_galaxy.body_footfall", "r"),
	(67, "edda_galaxy.body_organic", "r"),
];
/// Relations that a completed later migration dropped.
const DROPPED_RELATIONS: &[(i32, &str)] = &[
	(64, "edda_galaxy.baseline_chunk"),
	(64, "edda_galaxy.baseline_system"),
];
const FUNCTIONS: &[&str] = &[
	"pg_catalog.timestamptz_send(pg_catalog.timestamptz)",
	"public.cube_dim(public.cube)",
	"public.cube_ll_coord(public.cube,pg_catalog.int4)",
	"public.cube_ur_coord(public.cube,pg_catalog.int4)",
];
/// Descriptive compatibility only; no endpoint/role/quiescence/capture authority.
pub(super) async fn inspect_catalog_and_privileges(
	tx: &mut Transaction<'_, Postgres>,
) -> Result<()> {
	edda_galaxy::tiered::audit_tiered_snapshot_tx(tx)
		.await
		.map_err(|_| "snapshot audit refused")?;
	inspect(tx).await
}
async fn inspect(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
	let schemas:Vec<bool>=sqlx::query_scalar("SELECT pg_catalog.has_schema_privilege(n.oid,'USAGE'::pg_catalog.text) FROM pg_catalog.pg_namespace n WHERE n.nspname IN ('pg_catalog','public','edda_galaxy','edda_galaxy_v1','edda_market') ORDER BY n.nspname LIMIT 6").fetch_all(&mut **tx).await.map_err(|_|"catalog schema read refused")?;
	if schemas.len() != 5 || schemas.iter().any(|v| !*v) {
		return Err("catalog schema usage refused");
	}
	// Dropped relations are still there while their migration is pending.
	let versions: Vec<i32> =
		sqlx::query_scalar("SELECT version FROM edda_galaxy.migration WHERE version = ANY($1) AND NOT shape OPERATOR(pg_catalog.?) 'pending'::pg_catalog.text")
			.bind(
				ADDITIVE_RELATIONS
					.iter()
					.map(|&(version, _, _)| version)
					.chain(DROPPED_RELATIONS.iter().map(|&(version, _)| version))
					.collect::<Vec<_>>(),
			)
			.fetch_all(&mut **tx)
			.await
			.map_err(|_| "catalog migration read refused")?;
	let additive: Vec<_> = ADDITIVE_RELATIONS
		.iter()
		.filter(|(version, relation, _)| {
			versions.contains(version)
				&& !DROPPED_RELATIONS
					.iter()
					.any(|(dropped, name)| name == relation && versions.contains(dropped))
		})
		.collect();
	let expected_count = TABLES.len() + VIEWS.len() + additive.len() + 1;
	let rows=sqlx::query("SELECT n.nspname::pg_catalog.text||'.'||c.relname::pg_catalog.text AS name,c.relkind::pg_catalog.text AS kind,c.relpersistence::pg_catalog.text AS persistence,c.relrowsecurity AS rls,c.relforcerowsecurity AS force,c.relispartition AS partition,EXISTS(SELECT 1 FROM pg_catalog.pg_inherits i WHERE i.inhrelid=c.oid OR i.inhparent=c.oid) AS inheritance FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname IN ('edda_galaxy','edda_galaxy_v1','edda_market') AND c.relkind NOT IN ('i','t') ORDER BY n.nspname,c.relname LIMIT $1").bind(i64::try_from(expected_count + 1).map_err(|_| "catalog relation read refused")?).fetch_all(&mut **tx).await.map_err(|_|"catalog relation read refused")?;
	// The read is bounded one row past the expected set. Names are distinct, so
	// a surplus row always includes an unregistered relation; checking names
	// first reports it as such instead of as a count mismatch.
	let found = rows.len();
	let mut seen = std::collections::BTreeSet::new();
	for row in rows {
		let name: String = row
			.try_get("name")
			.map_err(|_| "catalog metadata invalid")?;
		let kind: String = row
			.try_get("kind")
			.map_err(|_| "catalog metadata invalid")?;
		let persistence: String = row
			.try_get("persistence")
			.map_err(|_| "catalog metadata invalid")?;
		if !seen.insert(name.clone())
			|| row
				.try_get::<bool, _>("rls")
				.map_err(|_| "catalog metadata invalid")?
			|| row
				.try_get::<bool, _>("force")
				.map_err(|_| "catalog metadata invalid")?
			|| row
				.try_get::<bool, _>("partition")
				.map_err(|_| "catalog metadata invalid")?
			|| row
				.try_get::<bool, _>("inheritance")
				.map_err(|_| "catalog metadata invalid")?
		{
			return Err("catalog relation flags refused");
		}
		if let Some(table) = TABLES.iter().find(|t| t.relation() == name) {
			let expected = if table.persistence == Persistence::Durable {
				"p"
			} else {
				"u"
			};
			if kind != "r" || persistence != expected {
				return Err("catalog table persistence mismatch");
			}
		} else if VIEWS.contains(&name.as_str()) {
			if kind != "v" || persistence != "p" {
				return Err("catalog view mismatch");
			}
		} else if name == SEQUENCE {
			if kind != "S" || persistence != "p" {
				return Err("catalog sequence relation mismatch");
			}
		} else if let Some((_, _, expected_kind)) =
			additive.iter().find(|(_, relation, _)| *relation == name)
		{
			if kind != *expected_kind || persistence != "p" {
				return Err("catalog additive relation mismatch");
			}
		} else {
			return Err("unregistered catalog relation");
		}
	}
	if found != expected_count {
		return Err("registered catalog relation missing");
	}
	for table in TABLES {
		columns(tx, table).await?;
	}
	sequence(tx).await?;
	for signature in FUNCTIONS {
		let permitted:Option<bool>=sqlx::query_scalar("SELECT pg_catalog.has_function_privilege(p.oid,'EXECUTE'::pg_catalog.text) AND NOT p.prosecdef AND p.proconfig IS NULL AND p.prokind='f' AND NOT p.proretset FROM pg_catalog.pg_proc p WHERE p.oid=pg_catalog.to_regprocedure($1)").bind(signature).fetch_optional(&mut **tx).await.map_err(|_|"catalog function check refused")?;
		if permitted != Some(true) {
			return Err("catalog projection function refused");
		}
	}
	Ok(())
}
async fn columns(tx: &mut Transaction<'_, Postgres>, table: &Table) -> Result<()> {
	// Legacy migration audit validates the two replay-proof columns. Their
	// contents are rebuildable, so the descriptive row projection omits them.
	// Component dumps preserve the full system_record_location table.
	let rows=sqlx::query("SELECT a.attname::pg_catalog.text AS name,n.nspname::pg_catalog.text||'.'||t.typname::pg_catalog.text AS kind,a.attnotnull AS required,t.typtype::pg_catalog.text AS type_kind,bn.nspname::pg_catalog.text||'.'||b.typname::pg_catalog.text AS base,a.attidentity::pg_catalog.text AS identity,a.attgenerated::pg_catalog.text AS generated,a.atttypmod AS typmod,a.attislocal AS local,a.attinhcount AS inherited,cn.nspname::pg_catalog.text||'.'||co.collname::pg_catalog.text AS collation,pg_catalog.has_column_privilege(a.attrelid,a.attnum,'SELECT'::pg_catalog.text) AS readable FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_type t ON t.oid=a.atttypid JOIN pg_catalog.pg_namespace n ON n.oid=t.typnamespace LEFT JOIN pg_catalog.pg_type b ON b.oid=t.typbasetype LEFT JOIN pg_catalog.pg_namespace bn ON bn.oid=b.typnamespace LEFT JOIN pg_catalog.pg_collation co ON co.oid=a.attcollation LEFT JOIN pg_catalog.pg_namespace cn ON cn.oid=co.collnamespace WHERE a.attrelid=pg_catalog.to_regclass($1) AND a.attnum>0 AND NOT a.attisdropped AND NOT ($1='edda_galaxy.system_record_location' AND a.attname IN ('source_digest','source_batch')) ORDER BY a.attnum LIMIT $2").bind(table.relation()).bind(i64::try_from(table.columns.len()+1).map_err(|_| "catalog column read refused")?).fetch_all(&mut **tx).await.map_err(|_|"catalog column read refused")?;
	if rows.len() != table.columns.len() {
		return Err("catalog column count mismatch");
	}
	for (row, c) in rows.iter().zip(table.columns) {
		let text = |name| {
			row.try_get::<String, _>(name)
				.map_err(|_| "catalog column metadata invalid")
		};
		let domain = matches!(c.kind, Kind::World | Kind::GameId | Kind::Instant);
		let base: Option<String> = row
			.try_get("base")
			.map_err(|_| "catalog column metadata invalid")?;
		let collation: Option<String> = row
			.try_get("collation")
			.map_err(|_| "catalog column metadata invalid")?;
		let expected_collation = matches!(
			c.kind,
			Kind::Text | Kind::World | Kind::GameId | Kind::Instant
		)
		.then_some("pg_catalog.default");
		let expected_identity =
			if table.name == "edda_galaxy_v1.source_descriptor" && c.name == "id" {
				"a"
			} else {
				""
			};
		if text("name")? != c.name
			|| text("kind")? != c.kind.sql_type()
			|| row
				.try_get::<bool, _>("required")
				.map_err(|_| "catalog column metadata invalid")?
				== c.nullable
			|| text("type_kind")? != if domain { "d" } else { "b" }
			|| base.as_deref() != domain.then_some("pg_catalog.text")
			|| text("identity")? != expected_identity
			|| !text("generated")?.is_empty()
			|| row
				.try_get::<i32, _>("typmod")
				.map_err(|_| "catalog column metadata invalid")?
				!= -1
			|| !row
				.try_get::<bool, _>("local")
				.map_err(|_| "catalog column metadata invalid")?
			|| row
				.try_get::<i16, _>("inherited")
				.map_err(|_| "catalog column metadata invalid")?
				!= 0
			|| collation.as_deref() != expected_collation
			|| !row
				.try_get::<bool, _>("readable")
				.map_err(|_| "catalog column metadata invalid")?
		{
			return Err("catalog column layout or privilege mismatch");
		}
	}
	let (count,key):(i64,Vec<String>)=sqlx::query_as("SELECT (SELECT count(*) FROM pg_catalog.pg_constraint p WHERE p.conrelid=pg_catalog.to_regclass($1) AND p.contype='p'),ARRAY(SELECT a.attname::pg_catalog.text FROM pg_catalog.pg_constraint p CROSS JOIN LATERAL pg_catalog.unnest(p.conkey) WITH ORDINALITY k(attnum,pos) JOIN pg_catalog.pg_attribute a ON a.attrelid=p.conrelid AND a.attnum=k.attnum WHERE p.conrelid=pg_catalog.to_regclass($1) AND p.contype='p' ORDER BY k.pos LIMIT $2)").bind(table.relation()).bind(i64::try_from(table.key.len()+1).map_err(|_| "catalog primary key read refused")?).fetch_one(&mut **tx).await.map_err(|_|"catalog primary key read refused")?;
	if count != 1 || !key.iter().map(String::as_str).eq(table.key.iter().copied()) {
		return Err("catalog primary key mismatch");
	}
	Ok(())
}
async fn sequence(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
	let row=sqlx::query("SELECT tn.nspname::pg_catalog.text||'.'||t.typname::pg_catalog.text AS kind,s.seqstart,s.seqincrement,s.seqmax,s.seqmin,s.seqcache,s.seqcycle,pg_catalog.has_sequence_privilege(s.seqrelid,'SELECT'::pg_catalog.text) AS readable,(SELECT count(*) FROM pg_catalog.pg_depend d WHERE d.classid='pg_catalog.pg_class'::pg_catalog.regclass AND d.objid=s.seqrelid AND d.objsubid=0 AND d.deptype IN ('a','i')) AS links,EXISTS(SELECT 1 FROM pg_catalog.pg_depend d JOIN pg_catalog.pg_attribute a ON a.attrelid=d.refobjid AND a.attnum=d.refobjsubid WHERE d.classid='pg_catalog.pg_class'::pg_catalog.regclass AND d.objid=s.seqrelid AND d.objsubid=0 AND d.refclassid='pg_catalog.pg_class'::pg_catalog.regclass AND d.refobjid=pg_catalog.to_regclass('edda_galaxy_v1.source_descriptor') AND a.attname='id' AND a.attidentity='a' AND d.deptype='i') AS linked FROM pg_catalog.pg_sequence s JOIN pg_catalog.pg_type t ON t.oid=s.seqtypid JOIN pg_catalog.pg_namespace tn ON tn.oid=t.typnamespace WHERE s.seqrelid=pg_catalog.to_regclass($1)").bind(SEQUENCE).fetch_optional(&mut **tx).await.map_err(|_|"catalog sequence read refused")?.ok_or("catalog sequence missing")?;
	let n = |field| {
		row.try_get::<i64, _>(field)
			.map_err(|_| "catalog sequence metadata invalid")
	};
	if row
		.try_get::<String, _>("kind")
		.map_err(|_| "catalog sequence metadata invalid")?
		!= "pg_catalog.int4"
		|| n("seqstart")? != 1
		|| n("seqincrement")? != 1
		|| n("seqmax")? != i64::from(i32::MAX)
		|| n("seqmin")? != 1
		|| n("seqcache")? != 1
		|| row
			.try_get::<bool, _>("seqcycle")
			.map_err(|_| "catalog sequence metadata invalid")?
		|| n("links")? != 1
		|| !row
			.try_get::<bool, _>("linked")
			.map_err(|_| "catalog sequence metadata invalid")?
		|| !row
			.try_get::<bool, _>("readable")
			.map_err(|_| "catalog sequence metadata invalid")?
	{
		return Err("catalog sequence definition, link or privilege mismatch");
	}
	Ok(())
}

#[cfg(test)]
#[path = "state_catalog_tests.rs"]
mod tests;
