//! Reads a page from the catalog. Rows, generation and coverage come from one snapshot.
use crate::{
	MaterialBody, MaterialCoverage, MaterialPage, MaterialQuery, QueryError, query::Cursor,
};
use anyhow::{Result, ensure};
use edd_domain::{DetailTier, HydrationSuggestion};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Postgres, Row, Transaction};
/// The SQL of the search, for tools and tests that measure it.
///
/// [`search_material`] runs it with these parameters. Those from `$7` on may be null.
///
/// | Parameter | Value |
/// |---|---|
/// | `$1` to `$3` | The center: X, Y and Z |
/// | `$4` | The radius in light-years |
/// | `$5` | The material in lowercase |
/// | `$6` | The most rows to return, one more than the page size |
/// | `$7` | Whether the body is landable |
/// | `$8` | The least percentage |
/// | `$9`, `$10` | The lowest and the highest temperature |
/// | `$11`, `$12` | The least and the greatest arrival distance |
/// | `$13` to `$16` | The last result of the page before: distance, percentage, system address and body ID |
pub const MATERIAL_SEARCH_SQL: &str = "
WITH near AS MATERIALIZED (
 SELECT system_id,
        public.cube(ARRAY[x_ly,y_ly,z_ly]) <-> public.cube(ARRAY[$1::float8,$2::float8,$3::float8]) AS distance_ly
 FROM edda_catalog.system_positions
 WHERE public.cube(ARRAY[x_ly,y_ly,z_ly]) <@ public.cube_enlarge(public.cube(ARRAY[$1::float8,$2::float8,$3::float8]),$4::float8,3)
   AND public.cube(ARRAY[x_ly,y_ly,z_ly]) <-> public.cube(ARRAY[$1::float8,$2::float8,$3::float8]) <= $4::float8
)
SELECT sc.system_address::text AS system_address,sc.canonical_name AS system_name,
 b.game_body_id,o.observed_name AS body_name,n.distance_ly,m.percent,
 o.landable,o.arrival_distance_ls,o.temperature_k,o.observed_at::text AS observed_at,
 o.provider,o.source_sha256
FROM near n
JOIN edda_catalog.system_catalog sc ON sc.id=n.system_id
JOIN edda_catalog.body_catalog b ON b.system_id=sc.id
-- Keep whole-observation policy catalog-owned, but evaluate it only for a
-- candidate body. LIMIT is a correlation barrier: a selective sphere must not
-- materialize/sort every body's projection before the spatial join.
JOIN LATERAL (
 SELECT * FROM edda_read.latest_body_observation selected
 WHERE selected.body_id=b.id LIMIT 1
) o ON true
JOIN edda_catalog.body_material_observation m ON m.body_id=o.body_id AND m.artifact_key=o.artifact_key
WHERE o.materials_retained AND m.material_key=$5
 AND ($7::boolean IS NULL OR o.landable=$7)
 AND ($8::float8 IS NULL OR m.percent >= $8)
 AND ($9::float8 IS NULL OR o.temperature_k >= $9)
 AND ($10::float8 IS NULL OR o.temperature_k <= $10)
 AND ($11::float8 IS NULL OR o.arrival_distance_ls >= $11)
 AND ($12::float8 IS NULL OR o.arrival_distance_ls <= $12)
 AND ($13::float8 IS NULL OR
      (n.distance_ly,-m.percent,sc.system_address,b.game_body_id) >
      ($13::float8,-$14::float8,($15::text)::numeric,$16::bigint))
ORDER BY n.distance_ly,m.percent DESC,sc.system_address,b.game_body_id
LIMIT $6
";

/// Finds bodies near a point that have a material, the nearest first.
///
/// This reads one page in a transaction of its own, which changes nothing. PostgreSQL
/// ends a statement that takes longer than five seconds, and the search then fails.
///
/// # Errors
///
/// Returns a [`QueryError`] inside the error if the query does not fit its cursor or the
/// catalog changed since. Other errors mean that the query is invalid, that the cursor is
/// malformed, that the connection is inside a transaction already, or that the database
/// failed.
pub async fn search_material(db: &mut PgConnection, query: &MaterialQuery) -> Result<MaterialPage> {
	let prepared = Prepared::new(query)?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = begin_read(db).await?;
	let page = read_page(&mut tx, &prepared).await?;
	tx.commit().await?;
	Ok(page)
}

/// Does the same as [`search_material`], and adds PostgreSQL's plan of the search.
///
/// It runs the search a second time to measure it. [`MaterialPage::query_plan`] has the
/// result.
///
/// # Errors
///
/// Returns the errors of [`search_material`].
pub async fn explain_material(
	db: &mut PgConnection,
	query: &MaterialQuery,
) -> Result<MaterialPage> {
	let prepared = Prepared::new(query)?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = begin_read(db).await?;
	let mut page = read_page(&mut tx, &prepared).await?;
	page.query_plan = Some(query_plan(&mut tx, &prepared).await?);
	tx.commit().await?;
	Ok(page)
}

/// A valid query, with what a page needs of it before the database is read.
struct Prepared {
	request: MaterialQuery,
	fingerprint: String,
	cursor: Option<Cursor>,
}

impl Prepared {
	fn new(query: &MaterialQuery) -> Result<Self> {
		let request = query.normalized()?;
		let fingerprint = request.fingerprint()?;
		let cursor = request
			.cursor
			.as_deref()
			.map(|cursor| Cursor::decode(cursor, &request, &fingerprint))
			.transpose()?;
		Ok(Self {
			request,
			fingerprint,
			cursor,
		})
	}
}

async fn query_plan(db: &mut PgConnection, prepared: &Prepared) -> Result<Value> {
	let explain = format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {MATERIAL_SEARCH_SQL}");
	let row = bind_material_query(
		sqlx::AssertSqlSafe(explain),
		&prepared.request,
		prepared.cursor.as_ref(),
	)
	.fetch_one(db)
	.await?;
	let plan: sqlx::types::Json<Value> = row.get(0);
	Ok(plan.0)
}

async fn read_page(db: &mut PgConnection, prepared: &Prepared) -> Result<MaterialPage> {
	let Prepared {
		request,
		fingerprint,
		cursor,
	} = prepared;
	let limit = request.limit as usize;
	let suggestion = HydrationSuggestion {
		center: request.center,
		radius_ly: request.radius_ly,
		tier: DetailTier::BodyMaterials,
		query_fingerprint: fingerprint.clone(),
	};
	let generation: i64 =
		sqlx::query_scalar("SELECT generation FROM edda_catalog.catalog_state WHERE singleton")
			.fetch_one(&mut *db)
			.await?;
	ensure!(
		cursor
			.as_ref()
			.is_none_or(|c| c.catalog_generation == generation),
		QueryError::CursorStale
	);
	ensure!(
		request
			.resolved_center_generation
			.is_none_or(|expected| expected == generation),
		QueryError::CenterResolutionStale
	);
	let rows = bind_material_query(MATERIAL_SEARCH_SQL, request, cursor.as_ref())
		.fetch_all(&mut *db)
		.await?;
	let mut results = rows
		.into_iter()
		.map(|r| MaterialBody {
			system_address: r.get("system_address"),
			system_name: r.get("system_name"),
			game_body_id: r.get("game_body_id"),
			body_name: r.get("body_name"),
			distance_ly: r.get("distance_ly"),
			material_percent: r.get("percent"),
			landable: r.get("landable"),
			arrival_distance_ls: r.get("arrival_distance_ls"),
			temperature_k: r.get("temperature_k"),
			observed_at: r.get("observed_at"),
			provider: r.get("provider"),
			source_sha256: r.get("source_sha256"),
		})
		.collect::<Vec<_>>();
	let has_more = results.len() > limit;
	results.truncate(limit);
	let next_cursor = if has_more {
		results
			.last()
			.map(|body| Cursor::new(fingerprint.clone(), generation, body).encode())
			.transpose()?
	} else {
		None
	};
	let coverage = coverage(db, request, results.is_empty()).await?;
	Ok(MaterialPage {
		center_ly: request.center,
		radius_ly: request.radius_ly,
		material: request.material.clone(),
		filters: request.filters.clone(),
		catalog_generation: generation,
		results,
		limit: request.limit,
		has_more,
		next_cursor,
		sort: [
			"distance_ly ascending",
			"material_percent descending",
			"system_address ascending",
			"game_body_id ascending",
		]
		.map(str::to_owned)
		.to_vec(),
		hydration_suggestion: suggestion,
		coverage,
		interpretation:
			"planetary composition candidates; no confirmed farming-site or yield claim".into(),
		query_plan: None,
	})
}

/// Every read of a page sees the same catalog.
async fn begin_read(db: &mut PgConnection) -> Result<Transaction<'_, Postgres>> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL TIME ZONE 'UTC'")
		.execute(&mut *tx)
		.await?;
	Ok(tx)
}

/// Retained systems within the radius.
struct Nearby {
	systems: i64,
	with_bodies: i64,
	/// How many of them each source covers, by detail tier.
	tiers: Vec<Value>,
	has_evicted_materials: bool,
}

async fn nearby(db: &mut PgConnection, request: &MaterialQuery) -> Result<Nearby> {
	let retained = sqlx::query("
SELECT count(*) AS systems,
       count(*) FILTER (WHERE EXISTS(
           SELECT 1 FROM edda_catalog.body_catalog b
           JOIN LATERAL (
             SELECT selected.body_id FROM edda_read.latest_body_observation selected
             WHERE selected.body_id=b.id LIMIT 1
           ) o ON true
           WHERE b.system_id=p.system_id)) AS systems_with_body_observations
FROM edda_catalog.system_positions p
WHERE public.cube(ARRAY[x_ly,y_ly,z_ly]) <@ public.cube_enlarge(public.cube(ARRAY[$1::float8,$2::float8,$3::float8]),$4::float8,3)
  AND public.cube(ARRAY[x_ly,y_ly,z_ly]) <-> public.cube(ARRAY[$1::float8,$2::float8,$3::float8]) <= $4::float8
").bind(request.center.x).bind(request.center.y).bind(request.center.z).bind(request.radius_ly).fetch_one(&mut *db).await?;
	let tier_rows = sqlx::query(
		"SELECT a.provider,c.tier,c.status,count(*) AS source_systems \
		FROM edda_catalog.source_system_coverage c \
		JOIN edda_catalog.source_artifact a USING(artifact_key) \
		JOIN edda_catalog.system_positions p ON p.system_id=c.system_id \
		WHERE public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) <@ \
		public.cube_enlarge(public.cube(ARRAY[$1::float8,$2::float8,$3::float8]),\
		$4::float8,3) \
		AND public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) <-> public.cube(ARRAY[$1::float8,\
		$2::float8,$3::float8]) <= $4::float8 \
		GROUP BY a.provider,c.tier,c.status \
		ORDER BY a.provider,c.tier,c.status",
	)
	.bind(request.center.x)
	.bind(request.center.y)
	.bind(request.center.z)
	.bind(request.radius_ly)
	.fetch_all(&mut *db)
	.await?;
	let has_evicted_materials = tier_rows.iter().any(|r| {
		r.get::<String, _>("tier") == "body_materials" && r.get::<String, _>("status") == "evicted"
	});
	let tiers = tier_rows
		.into_iter()
		.map(|r| {
			json!({
				"provider":r.get::<String, _>("provider"),
				"tier":r.get::<String, _>("tier"),
				"status":r.get::<String, _>("status"),
				"source_systems":r.get::<i64, _>("source_systems")
			})
		})
		.collect::<Vec<_>>();
	Ok(Nearby {
		systems: retained.get("systems"),
		with_bodies: retained.get("systems_with_body_observations"),
		tiers,
		has_evicted_materials,
	})
}

async fn source_artifacts(db: &mut PgConnection) -> Result<Vec<Value>> {
	// Report declared extraction scopes alongside actually retained rows. These
	// small samples never establish complete geographic/body coverage.
	let source_rows = sqlx::query("
SELECT a.artifact_key,a.provider,a.source_sha256,a.imported_at::text AS imported_at,a.coverage_status,
       a.manifest->'source_scan_complete' AS source_scan_complete,
       a.manifest->'systems_scanned' AS systems_scanned,
       a.manifest->'systems_selected' AS systems_selected,
       a.manifest->'coverage' AS declared_coverage,
       a.manifest->'regional_acquisition' AS regional_acquisition,
       (SELECT min(observed_at)::text FROM edda_catalog.body_observation o WHERE o.artifact_key=a.artifact_key) AS earliest_body_observed_at,
       (SELECT max(observed_at)::text FROM edda_catalog.body_observation o WHERE o.artifact_key=a.artifact_key) AS latest_body_observed_at
FROM edda_catalog.source_artifact a ORDER BY a.imported_at DESC,a.artifact_key LIMIT 50
").fetch_all(&mut *db).await?;
	Ok(source_rows
		.into_iter()
		.map(|row| {
			json!({
				"artifact_key":row.get::<String,_>("artifact_key"),
				"provider":row.get::<String,_>("provider"),
				"source_sha256":row.get::<String,_>("source_sha256"),
				"imported_at":row.get::<String,_>("imported_at"),
				"coverage_status":row.get::<String,_>("coverage_status"),
				"source_scan_complete":row.get::<Option<Value>,_>("source_scan_complete"),
				"systems_scanned":row.get::<Option<Value>,_>("systems_scanned"),
				"systems_selected":row.get::<Option<Value>,_>("systems_selected"),
				"declared_coverage":row.get::<Option<Value>,_>("declared_coverage"),
				"regional_acquisition":row.get::<Option<Value>,_>("regional_acquisition"),
				"earliest_body_observed_at":row.get::<Option<String>,_>("earliest_body_observed_at"),
				"latest_body_observed_at":row.get::<Option<String>,_>("latest_body_observed_at"),
			})
		})
		.collect())
}

async fn coverage(
	db: &mut PgConnection,
	request: &MaterialQuery,
	is_empty: bool,
) -> Result<MaterialCoverage> {
	let systems: i64 =
		sqlx::query_scalar("SELECT count(DISTINCT system_id) FROM edda_catalog.system_source")
			.fetch_one(&mut *db)
			.await?;
	let artifacts: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.source_artifact")
		.fetch_one(&mut *db)
		.await?;
	let nearby = nearby(db, request).await?;
	let empty_result_reason = if !is_empty {
		None
	} else if request.cursor.is_some() {
		Some("no_more_retained_matches")
	} else if nearby.systems == 0 {
		Some("no_retained_systems_in_radius")
	} else if nearby.with_bodies == 0 {
		Some("no_retained_body_observations_in_radius")
	} else if nearby.has_evicted_materials {
		Some("no_retained_match_with_evicted_material_detail")
	} else {
		Some("no_matching_retained_material_bodies")
	};
	Ok(MaterialCoverage {
		status: "partial".into(),
		catalog_systems_with_source_data: systems,
		catalog_source_artifacts: artifacts,
		source_tier_statuses: nearby.tiers,
		nearby_retained_systems: nearby.systems,
		nearby_systems_with_body_observations: nearby.with_bodies,
		source_artifacts: source_artifacts(db).await?,
		source_artifacts_truncated: artifacts > 50,
		empty_result_reason: empty_result_reason.map(str::to_owned),
		reason: "partial retained public catalog; retained rows and declared source extraction scopes do not establish complete geographic coverage; empty results do not establish absence".into(),
	})
}

fn bind_material_query<'q>(
	sql: impl sqlx::SqlSafeStr,
	request: &'q MaterialQuery,
	cursor: Option<&'q Cursor>,
) -> sqlx::query::Query<'q, Postgres, sqlx::postgres::PgArguments> {
	sqlx::query(sql)
		.bind(request.center.x)
		.bind(request.center.y)
		.bind(request.center.z)
		.bind(request.radius_ly)
		.bind(&request.material)
		.bind(i64::from(request.limit) + 1)
		.bind(request.filters.landable)
		.bind(request.filters.min_material_percent)
		.bind(request.filters.min_temperature_k)
		.bind(request.filters.max_temperature_k)
		.bind(request.filters.min_arrival_distance_ls)
		.bind(request.filters.max_arrival_distance_ls)
		.bind(cursor.map(Cursor::distance))
		.bind(cursor.map(Cursor::percent))
		.bind(cursor.map(|c| c.system_address.as_str()))
		.bind(cursor.map(|c| c.game_body_id))
}
