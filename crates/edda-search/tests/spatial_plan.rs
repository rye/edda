//! Bounded synthetic plan/cost sample. Never reads or changes a live catalog.
use anyhow::{Result, ensure};
use edda_domain::PositionLy;
use edda_search::{MaterialQuery, search_material_query};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{path::PathBuf, time::Instant};

const SYSTEMS: i64 = 50_008;
// Direct operator seeding keeps this measurement independent of importer
// throughput. Every public fact has its fixture source, identity/projection and
// source-relative coverage; this is not a claim about upstream artifact bytes.
const SEED: &str = r#"
CREATE TEMP TABLE plan_fixture(ordinal integer PRIMARY KEY,x float8 NOT NULL,y float8 NOT NULL,z float8 NOT NULL);
INSERT INTO plan_fixture
SELECT n,
 CASE WHEN n<=20000 THEN -1000+(((n-1)%31)-15)*2 WHEN n<=40000 THEN 10000+(((n-20001)%31)-15)*100 ELSE 100000+n*20 END,
 CASE WHEN n<=20000 THEN -1000+((((n-1)/31)%31)-15)*2 WHEN n<=40000 THEN 10000+((((n-20001)/31)%31)-15)*100 ELSE -100000+(n%101)*100 END,
 CASE WHEN n<=20000 THEN -1000+(((n-1)/961)-10)*2 WHEN n<=40000 THEN 10000+(((n-20001)/961)-10)*100 ELSE 100000+(n%97)*100 END
FROM generate_series(1,50000) n;
INSERT INTO plan_fixture VALUES
 (50001,-1000,-1000,-1000),(50002,-993,-1000,-1000),
 (50003,-994,-994,-994),(50004,-1000,-1000,-1000),
 (50005,10000,10000,10000),(50006,10150,10000,10000),
 (50007,10125,10125,10125),(50008,10000,10000,10000);
INSERT INTO edda_catalog.source_artifact(artifact_key,provider,source_sha256,output_sha256,manifest,coverage_status,normalizer_revision,source_snapshot_key)
VALUES(repeat('a',64),'synthetic_plan_fixture',repeat('b',64),repeat('c',64),
 edda_catalog.public_source_manifest('{"format_version":2,"source":"synthetic_plan_fixture","source_scan_complete":true,"systems_selected":50008,"coverage":{"status":"partial"}}'::jsonb),'partial',2,repeat('b',64)||':');
-- Deterministic shuffled insertion avoids a geography-correlated heap.
INSERT INTO edda_catalog.system_catalog(system_address,canonical_name)
SELECT 100000000000::numeric+ordinal,'Synthetic plan system '||ordinal FROM plan_fixture ORDER BY (ordinal::bigint*7919)%50009;
INSERT INTO edda_catalog.system_positions
SELECT s.id,f.x,f.y,f.z FROM plan_fixture f JOIN edda_catalog.system_catalog s ON s.system_address=100000000000::numeric+f.ordinal;
INSERT INTO edda_catalog.system_source SELECT repeat('a',64),id FROM edda_catalog.system_catalog;
INSERT INTO edda_catalog.system_identity_observation(artifact_key,system_id,observed_name,observed_at,x_ly,y_ly,z_ly)
SELECT repeat('a',64),s.id,s.canonical_name,'2026-01-01T00:00:00Z',p.x_ly,p.y_ly,p.z_ly FROM edda_catalog.system_catalog s JOIN edda_catalog.system_positions p ON p.system_id=s.id;
INSERT INTO edda_catalog.position_selection(system_id,artifact_key,policy_version)
SELECT id,repeat('a',64),'source-coordinate-v2' FROM edda_catalog.system_catalog;
INSERT INTO edda_catalog.system_name_alias SELECT id,lower(canonical_name),canonical_name,repeat('a',64) FROM edda_catalog.system_catalog;
INSERT INTO edda_catalog.system_provider_alias SELECT 'synthetic_plan_fixture','id64:'||system_address::text,id,repeat('a',64) FROM edda_catalog.system_catalog;
INSERT INTO edda_catalog.body_catalog(system_id,game_body_id,canonical_name)
SELECT s.id,b,'Synthetic plan body '||f.ordinal||':'||b FROM plan_fixture f
JOIN edda_catalog.system_catalog s ON s.system_address=100000000000::numeric+f.ordinal
CROSS JOIN LATERAL generate_series(1,CASE WHEN f.ordinal IN(50001,50005) THEN 2 WHEN f.ordinal>50000 THEN 1 ELSE 1+f.ordinal%7 END) b
WHERE f.ordinal%4=0 OR f.ordinal>50000;
INSERT INTO edda_catalog.body_observation(artifact_key,body_id,observed_name,landable,arrival_distance_ls,temperature_k,observed_at,source_parent_chain,materials_supplied,body_type,sub_type)
SELECT repeat('a',64),id,canonical_name,true,game_body_id*10,100+game_body_id,'2026-01-01T00:00:00Z','[]'::jsonb,true,'Planet','Rocky body' FROM edda_catalog.body_catalog;
INSERT INTO edda_catalog.body_identity_observation SELECT repeat('a',64),id,canonical_name,NULL,'2026-01-01T00:00:00Z' FROM edda_catalog.body_catalog;
INSERT INTO edda_catalog.body_name_alias SELECT id,canonical_name,repeat('a',64) FROM edda_catalog.body_catalog;
INSERT INTO edda_catalog.body_material_observation
SELECT repeat('a',64),b.id,m.material_key,
 CASE WHEN m.material_key='polonium' THEN CASE WHEN f.ordinal>50000 THEN CASE WHEN f.ordinal IN(50002,50006) THEN 99 ELSE 100 END ELSE 0.1+(b.game_body_id%4)*0.1 END
      WHEN f.ordinal>50000 THEN 0 WHEN m.material_key='carbon' THEN 40 ELSE 30 END
FROM edda_catalog.body_catalog b JOIN edda_catalog.system_catalog s ON s.id=b.system_id JOIN plan_fixture f ON s.system_address=100000000000::numeric+f.ordinal
CROSS JOIN (VALUES('polonium'),('carbon'),('iron')) m(material_key);
INSERT INTO edda_catalog.source_projection_activation
SELECT 'synthetic_plan_fixture',repeat('b',64)||':',s.id,t.family,2 FROM edda_catalog.system_catalog s
CROSS JOIN (VALUES('system'),('body')) t(family)
WHERE t.family='system' OR EXISTS(SELECT 1 FROM edda_catalog.body_catalog b WHERE b.system_id=s.id);
INSERT INTO edda_catalog.source_system_coverage(artifact_key,system_id,tier,status,fields,reasons,selection_policy,completed_at,retained_generation,earliest_observed_at,latest_observed_at)
SELECT repeat('a',64),s.id,t.tier,
 CASE WHEN t.tier='system_coordinates' THEN 'complete' WHEN EXISTS(SELECT 1 FROM edda_catalog.body_catalog b WHERE b.system_id=s.id) THEN 'partial' ELSE 'unhydrated' END,
 CASE WHEN t.tier='system_coordinates' THEN '["public_identity","coordinates"]'::jsonb ELSE '[]'::jsonb END,
 CASE WHEN t.tier='system_coordinates' THEN '[]'::jsonb ELSE '["synthetic_partial_body_sample"]'::jsonb END,
 'synthetic-plan-fixture-v1',clock_timestamp(),1,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z'
FROM edda_catalog.system_catalog s CROSS JOIN (VALUES('system_coordinates'),('body_details'),('body_materials')) t(tier);
UPDATE edda_catalog.catalog_state SET generation=1 WHERE singleton;
"#;

fn visit<'a>(node: &'a Value, nodes: &mut Vec<&'a Value>) {
    nodes.push(node);
    if let Some(children) = node["Plans"].as_array() {
        for child in children {
            visit(child, nodes);
        }
    }
}
fn number(node: &Value, key: &str) -> f64 {
    node[key].as_f64().unwrap_or(0.0)
}
fn plan_metrics(plan: &Value, returned: usize) -> Value {
    let mut nodes = vec![];
    visit(&plan[0]["Plan"], &mut nodes);
    let relation_visits = |relation: &str| {
        nodes
            .iter()
            .filter(|n| n["Relation Name"] == relation)
            .map(|n| {
                (number(n, "Actual Rows") + number(n, "Rows Removed by Filter"))
                    * number(n, "Actual Loops")
            })
            .sum::<f64>()
    };
    let position_index = nodes
        .iter()
        .find(|n| n["Index Name"] == "system_positions_gist");
    let buffers = number(&plan[0]["Plan"], "Shared Hit Blocks")
        + number(&plan[0]["Plan"], "Shared Read Blocks");
    json!({
        "planning_ms":plan[0]["Planning Time"],"execution_ms":plan[0]["Execution Time"],
        "position_index_used":position_index.is_some(),
        "position_index_condition":position_index.map(|n|n["Index Cond"].clone()),
        "position_heap_row_visits":relation_visits("system_positions"),
        "body_observation_row_visits":relation_visits("body_observation"),
        "material_observation_row_visits":relation_visits("body_material_observation"),
        "shared_hit_blocks":plan[0]["Plan"]["Shared Hit Blocks"],
        "shared_read_blocks":plan[0]["Plan"]["Shared Read Blocks"],
        "logical_buffer_accesses_per_returned_body":buffers/returned.max(1) as f64,
        "max_plan_node_reported_memory_kib":nodes.iter().map(|n|number(n,"Peak Memory Usage").max(if n["Sort Space Type"]=="Memory" {number(n,"Sort Space Used")} else {0.0})).fold(0.0,f64::max),
        "temporary_read_blocks":plan[0]["Plan"]["Temp Read Blocks"],"temporary_written_blocks":plan[0]["Plan"]["Temp Written Blocks"],
    })
}
async fn table_sizes(db: &mut PgConnection) -> Result<Vec<Value>> {
    let rows=sqlx::query("SELECT c.relname,pg_relation_size(c.oid)::bigint AS heap_bytes,pg_table_size(c.oid)::bigint AS table_bytes,pg_indexes_size(c.oid)::bigint AS index_bytes,pg_total_relation_size(c.oid)::bigint AS total_bytes FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_catalog' AND c.relkind='r' ORDER BY c.relname").fetch_all(db).await?;
    Ok(rows.into_iter().map(|r|json!({"relation":r.get::<String,_>("relname"),"main_heap_bytes":r.get::<i64,_>("heap_bytes"),"table_bytes_including_auxiliary":r.get::<i64,_>("table_bytes"),"index_bytes":r.get::<i64,_>("index_bytes"),"total_bytes":r.get::<i64,_>("total_bytes")})).collect())
}
fn save_evidence(value: &Value) -> Result<PathBuf> {
    use std::io::Write;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.edda/results");
    std::fs::create_dir_all(&root)?;
    let target = root.join("spatial-plan-sample.json");
    let temporary = root.join(format!(".spatial-plan-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    std::fs::rename(&temporary, &target)?;
    Ok(target)
}

#[tokio::test]
#[ignore = "explicit bounded disposable 50k-position dense/sparse spatial plan and storage sample"]
async fn selective_spheres_use_the_narrow_spatial_index_without_planner_forcing() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_catalog::migrate(&mut db).await?;
    sqlx::raw_sql("SET statement_timeout='20s';SET lock_timeout='2s';SET work_mem='16MB';")
        .execute(&mut db)
        .await?;
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(734781940)")
        .execute(&mut *tx)
        .await?;
    let seed_started = Instant::now();
    sqlx::raw_sql(SEED).execute(&mut *tx).await?;
    tx.commit().await?;
    let seed_elapsed_ms = seed_started.elapsed().as_secs_f64() * 1000.0;
    sqlx::raw_sql("ANALYZE;").execute(&mut db).await?;
    let settings:Value=sqlx::query_scalar("SELECT jsonb_build_object('enable_seqscan',current_setting('enable_seqscan'),'enable_indexscan',current_setting('enable_indexscan'),'enable_bitmapscan',current_setting('enable_bitmapscan'),'plan_cache_mode',current_setting('plan_cache_mode'),'work_mem',current_setting('work_mem'),'block_size',current_setting('block_size'),'server_version',current_setting('server_version'))").fetch_one(&mut db).await?;
    ensure!(
        settings["enable_seqscan"] == "on"
            && settings["enable_indexscan"] == "on"
            && settings["enable_bitmapscan"] == "on",
        "plan proof requires all ordinary scan choices enabled"
    );
    let counts:Value=sqlx::query_scalar("SELECT jsonb_build_object('systems',(SELECT count(*) FROM edda_catalog.system_catalog),'positions',(SELECT count(*) FROM edda_catalog.system_positions),'body_observations',(SELECT count(*) FROM edda_catalog.body_observation),'material_observations',(SELECT count(*) FROM edda_catalog.body_material_observation),'source_coverage_rows',(SELECT count(*) FROM edda_catalog.source_system_coverage))").fetch_one(&mut db).await?;
    ensure!(
        counts["systems"] == SYSTEMS
            && counts["positions"] == SYSTEMS
            && counts["source_coverage_rows"] == SYSTEMS * 3
    );
    let sizes = table_sizes(&mut db).await?;
    let total_bytes = sizes
        .iter()
        .map(|r| r["total_bytes"].as_i64().unwrap())
        .sum::<i64>();
    ensure!(
        total_bytes < 512 * 1024 * 1024,
        "bounded synthetic fixture exceeded 512MiB: {total_bytes} bytes"
    );
    let mut cases = vec![];
    for (name, center, radius, first_address, boundary_address) in [
        ("dense", -1000.0, 7.0, "100000050001", "100000050002"),
        ("sparse", 10000.0, 150.0, "100000050005", "100000050006"),
    ] {
        for selective_material in [false, true] {
            let mut query = MaterialQuery::new(
                PositionLy {
                    x: center,
                    y: center,
                    z: center,
                },
                radius,
                "polonium",
                100,
            );
            if selective_material {
                query.filters.min_material_percent = Some(99.0);
            }
            let mut elapsed = vec![];
            let mut response = Value::Null;
            for _ in 0..3 {
                let started = Instant::now();
                response = search_material_query(&mut db, &query, false).await?;
                elapsed.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            let explained = search_material_query(&mut db, &query, true).await?;
            ensure!(
                explained["results"] == response["results"]
                    && explained["coverage"]["status"] == "partial"
            );
            let returned = response["results"].as_array().unwrap();
            let metrics = plan_metrics(&explained["query_plan"], returned.len());
            ensure!(
                metrics["position_index_used"] == true,
                "natural {name} plan omitted narrow spatial GiST: {metrics}"
            );
            ensure!(
                metrics["position_index_condition"]
                    .as_str()
                    .is_some_and(|s| s.contains("cube") && s.contains("<@")),
                "spatial plan does not use the matching cube expression"
            );
            // An indexed position lookup alone is insufficient if projection
            // still scans every body. This fixture has at most seven per system.
            let nearby = response["coverage"]["nearby_retained_systems"]
                .as_f64()
                .unwrap();
            ensure!(
                metrics["body_observation_row_visits"].as_f64().unwrap() <= nearby * 7.0,
                "selective {name} search scanned unrelated body observations: {metrics}"
            );
            ensure!(
                metrics["position_heap_row_visits"].as_f64().unwrap() < (SYSTEMS as f64) / 20.0,
                "selective {name} sphere inspected an unexpected share of positions"
            );
            ensure!(
                returned[0]["system_address"] == first_address
                    && returned[0]["game_body_id"] == 1
                    && returned[1]["system_address"] == first_address
                    && returned[1]["game_body_id"] == 2,
                "tied body identity ordering drifted"
            );
            if selective_material {
                ensure!(
                    returned.len() == 4 && response["has_more"] == false,
                    "cube corner leaked into high-percentage exact sphere results"
                );
                ensure!(
                    returned[3]["system_address"] == boundary_address
                        && returned[3]["distance_ly"] == radius,
                    "exact boundary body was excluded"
                );
            }
            let mut sorted = elapsed.clone();
            sorted.sort_by(f64::total_cmp);
            cases.push(json!({"distribution":name,"min_material_percent":query.filters.min_material_percent,"radius_ly":radius,"returned_bodies":returned.len(),"has_more":response["has_more"],"nearby_systems":response["coverage"]["nearby_retained_systems"],"ordinary_full_search_elapsed_ms":elapsed,"ordinary_full_search_median_ms":sorted[1],"plan_metrics":metrics,"plan":explained["query_plan"]}));
        }
    }
    let report = json!({"format_version":1,"fixture":"deterministic_shuffled_synthetic_dense_sparse_v1","scope":"disposable test database only; no upstream or galaxy-scale claim","fixture_relation_budget_bytes":512*1024*1024,"counts":counts,"seed_elapsed_ms":seed_elapsed_ms,"settings":settings,"catalog_heap_and_index_total_bytes":total_bytes,"catalog_bytes_per_system_including_representative_detail_and_provenance":total_bytes as f64/SYSTEMS as f64,"relations":sizes,"cases":cases,"measurement_limits":["warm/cache-influenced samples; no cold-cache or load-concurrency claim","full-search timing includes coverage/provenance reads; EXPLAIN execution timing covers the fixed material SQL only","logical buffer accesses count repeated accesses, not distinct disk bytes","relation row visits derive from rounded EXPLAIN per-loop averages","node memory is reported plan-node memory, not aggregate PostgreSQL/application peak RSS","direct fixture seeding is not importer throughput or WAL attribution","coverage totals and per-source observation-age aggregates still read retained catalogue data; larger-history cost remains unmeasured"]});
    let path = save_evidence(&report)?;
    println!(
        "Spatial sample: systems={SYSTEMS}, catalog_heap_indexes={total_bytes} bytes; evidence={}",
        path.display()
    );
    for case in report["cases"].as_array().unwrap() {
        println!(
            "{} min_percent={} returned={} median_ms={} metrics={}",
            case["distribution"],
            case["min_material_percent"],
            case["returned_bodies"],
            case["ordinary_full_search_median_ms"],
            case["plan_metrics"]
        );
    }
    Ok(())
}
