use anyhow::{Result, ensure};
use edda_domain::{SystemAddress, SystemObservation};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
pub(crate) type CoverageDraft = (&'static str, &'static str, Value, Value);

pub async fn catalog_generation(db: &mut PgConnection) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT generation FROM edda_catalog.catalog_state WHERE singleton")
            .fetch_one(db)
            .await?,
    )
}

pub(crate) fn classify(system: &SystemObservation) -> Result<Vec<CoverageDraft>> {
    let mut drafts = vec![(
        "system_coordinates",
        if system.position_ly.is_some() {
            "complete"
        } else {
            "unhydrated"
        },
        json!(["public_identity", "coordinates"]),
        if system.position_ly.is_some() {
            json!([])
        } else {
            json!(["source_coordinates_unknown"])
        },
    )];
    let Some(bodies) = &system.bodies else {
        for tier in ["body_details", "body_materials"] {
            drafts.push((
                tier,
                "unhydrated",
                json!([]),
                json!(["source_body_list_unknown"]),
            ))
        }
        return Ok(drafts);
    };
    let tree = edda_domain::validate_body_tree(bodies)?;
    let mut details = vec![];
    let mut materials = vec![];
    if tree.unresolved_parents > 0 {
        details.push("unresolved_parent_identity")
    }
    if tree.unknown_parent_lists > 0 {
        details.push("source_parent_chain_unknown")
    }
    if bodies.iter().any(|b| {
        b.body_type.is_none()
            || b.sub_type.is_none()
            || b.landable.is_none()
            || b.arrival_distance_ls.is_none()
            || b.surface_temperature_k.is_none()
    }) {
        details.push("source_attributes_unknown")
    }
    if bodies.iter().any(|b| b.material_percent.is_none()) {
        materials.push("source_material_fields_unknown")
    }
    if bodies
        .iter()
        .filter_map(|b| b.material_percent.as_ref())
        .flat_map(|m| m.keys())
        .any(|key| edda_domain::MaterialKey::new(key).is_ok_and(|k| k.raw_grade().is_none()))
    {
        materials.push("unresolved_material_keys")
    }
    drafts.push((
        "body_details",
        if details.is_empty() {
            "complete"
        } else {
            "partial"
        },
        json!([
            "body_identity",
            "name",
            "body_type",
            "sub_type",
            "landability",
            "arrival_distance_ls",
            "temperature_k",
            "parent_chain"
        ]),
        json!(details),
    ));
    drafts.push((
        "body_materials",
        if materials.is_empty() {
            "complete"
        } else {
            "partial"
        },
        json!(["raw_material_composition"]),
        json!(materials),
    ));
    Ok(drafts)
}

pub(crate) async fn record(
    db: &mut PgConnection,
    artifact: &str,
    system: i64,
    generation: i64,
    position_observed_at: Option<&str>,
    drafts: Vec<CoverageDraft>,
    source_quarantined: bool,
) -> Result<()> {
    for (tier, status, fields, reasons) in drafts {
        sqlx::query("INSERT INTO edda_catalog.source_system_coverage(artifact_key,system_id,tier,status,fields,reasons,selection_policy,completed_at,retained_generation,earliest_observed_at,latest_observed_at,unknown_observation_times) SELECT $1,$2,$3,$4,$5,$6,'exact-source-system-fields-v1',clock_timestamp(),$7,CASE WHEN $3='system_coordinates' THEN ($8::text)::timestamptz ELSE min(o.observed_at) END,CASE WHEN $3='system_coordinates' THEN ($8::text)::timestamptz ELSE max(o.observed_at) END,CASE WHEN $3='system_coordinates' THEN CASE WHEN $8::text IS NULL THEN 1 ELSE 0 END ELSE count(*) FILTER(WHERE o.observed_at IS NULL) END FROM edda_catalog.body_catalog b JOIN edda_catalog.body_observation o ON o.body_id=b.id WHERE b.system_id=$2 AND o.artifact_key=$1 ON CONFLICT(artifact_key,system_id,tier) DO UPDATE SET status=EXCLUDED.status,fields=EXCLUDED.fields,reasons=EXCLUDED.reasons,selection_policy=EXCLUDED.selection_policy,completed_at=EXCLUDED.completed_at,retained_generation=EXCLUDED.retained_generation,earliest_observed_at=EXCLUDED.earliest_observed_at,latest_observed_at=EXCLUDED.latest_observed_at,unknown_observation_times=EXCLUDED.unknown_observation_times")
            .bind(artifact).bind(system).bind(tier).bind(status).bind(sqlx::types::Json(fields)).bind(sqlx::types::Json(reasons)).bind(generation).bind(position_observed_at).execute(&mut *db).await?;
        if source_quarantined {
            sqlx::query("UPDATE edda_catalog.source_system_coverage SET unknown_observation_times=greatest(1,unknown_observation_times) WHERE artifact_key=$1 AND system_id=$2 AND tier=$3").bind(artifact).bind(system).bind(tier).execute(&mut *db).await?;
        }
    }
    Ok(())
}

/// Source-relative point scopes only. Complete rows cannot certify a region.
pub async fn coverage_for_system(
    db: &mut PgConnection,
    address: SystemAddress,
    limit: u32,
) -> Result<Value> {
    ensure!((1..=100).contains(&limit), "coverage limit must be 1..100");
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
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
    let generation = catalog_generation(&mut tx).await?;
    let rows=sqlx::query("SELECT c.*,c.completed_at::text AS completion_time,c.earliest_observed_at::text AS first_observation,c.latest_observed_at::text AS last_observation,a.provider,a.source_sha256,a.normalizer_revision,CASE WHEN p.active_revision IS NULL THEN 'legacy' WHEN p.active_revision=a.normalizer_revision THEN 'active' ELSE 'superseded' END AS projection_status FROM edda_catalog.source_system_coverage c JOIN edda_catalog.system_catalog s ON s.id=c.system_id JOIN edda_catalog.source_artifact a USING(artifact_key) LEFT JOIN edda_catalog.source_projection_activation p ON p.provider=a.provider AND p.source_snapshot_key=a.source_snapshot_key AND p.system_id=c.system_id AND p.family=CASE WHEN c.tier='system_coordinates' THEN 'system' ELSE 'body' END WHERE s.system_address=($1::text)::numeric ORDER BY a.provider,c.artifact_key,c.tier LIMIT $2")
        .bind(address.to_string()).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
    let truncated = rows.len() > limit as usize;
    let entries=rows.into_iter().take(limit as usize).map(|r|json!({
        "artifact_key":r.get::<String,_>("artifact_key"),"provider":r.get::<String,_>("provider"),"snapshot":r.get::<String,_>("source_sha256"),
        "scope":{"kind":"explicit_system","system_address":address},"tier":r.get::<String,_>("tier"),"status":r.get::<String,_>("status"),
        "fields":r.get::<Value,_>("fields"),"reasons":r.get::<Value,_>("reasons"),"selection_policy":r.get::<String,_>("selection_policy"),
        "normalizer_revision":r.get::<i32,_>("normalizer_revision"),"projection_status":r.get::<String,_>("projection_status"),
        "retained_generation":r.get::<i64,_>("retained_generation"),
        "completed_at":r.get::<Option<String>,_>("completion_time"),
        "earliest_observed_at":r.get::<Option<String>,_>("first_observation"),"latest_observed_at":r.get::<Option<String>,_>("last_observation"),"unknown_observation_times":r.get::<i64,_>("unknown_observation_times")
    })).collect::<Vec<_>>();
    tx.commit().await?;
    Ok(
        json!({"system_address":address,"catalog_generation":generation,"status":if entries.is_empty(){"unhydrated"}else{"partial"},"source_tiers":entries,"has_more":truncated,
        "interpretation":"complete applies only to declared fields from this source's explicit system scope; no regional completeness or game-wide absence claim"}),
    )
}
