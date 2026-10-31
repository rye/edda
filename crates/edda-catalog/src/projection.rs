use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

pub(crate) fn revision(manifest: &Value) -> Result<i32> {
    let n = manifest
        .get("normalizer_revision")
        .unwrap_or(&manifest["format_version"])
        .as_i64()
        .ok_or_else(|| anyhow::anyhow!("invalid normalizer revision"))?;
    ensure!(
        (1..=65535).contains(&n),
        "normalizer revision must be 1..65535"
    );
    Ok(n as i32)
}
pub(crate) fn families(manifest: &Value) -> Result<Value> {
    let value = manifest
        .get("projection_families")
        .cloned()
        .unwrap_or_else(|| json!(["system", "body"]));
    let values = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("invalid projection families"))?;
    ensure!(
        !values.is_empty()
            && values.len() <= 2
            && values.iter().all(|v| v == "system" || v == "body"),
        "unsupported projection families"
    );
    let mut names = values.iter().filter_map(Value::as_str).collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    Ok(json!(names))
}
pub(crate) fn snapshot_key(source: &str, manifest: &Value) -> Result<String> {
    let companion = manifest
        .get("public_system_sha256")
        .and_then(Value::as_str)
        .unwrap_or("");
    ensure!(
        companion.is_empty()
            || (companion.len() == 64 && companion.bytes().all(|b| b.is_ascii_hexdigit())),
        "invalid paired public coordinate digest"
    );
    Ok(format!(
        "{}:{}",
        source.to_ascii_lowercase(),
        companion.to_ascii_lowercase()
    ))
}
pub(crate) async fn activate(
    db: &mut PgConnection,
    artifact: &str,
    system: i64,
    body: bool,
) -> Result<()> {
    let row=sqlx::query("SELECT provider,source_snapshot_key,coalesce(manifest->'projection_families','[\"system\",\"body\"]'::jsonb) AS families FROM edda_catalog.source_artifact WHERE artifact_key=$1").bind(artifact).fetch_one(&mut *db).await?;
    let provider: String = row.get("provider");
    let snapshot: String = row.get("source_snapshot_key");
    let families: Value = row.get("families");
    for family in ["system", "body"] {
        if family == "body" && !body {
            continue;
        }
        if !families.as_array().unwrap().iter().any(|v| v == family) {
            continue;
        }
        sqlx::query("INSERT INTO edda_catalog.source_projection_activation(provider,source_snapshot_key,system_id,family,active_revision) SELECT $1,$2,$3,$4,max(a.normalizer_revision) FROM edda_catalog.system_source s JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE EXISTS(SELECT 1 FROM edda_catalog.source_system_coverage c WHERE c.artifact_key=s.artifact_key AND c.system_id=s.system_id AND c.tier=CASE WHEN $4='system' THEN 'system_coordinates' ELSE 'body_details' END) AND s.system_id=$3 AND a.provider=$1 AND a.source_snapshot_key=$2 AND (coalesce(a.manifest->'projection_families','[\"system\",\"body\"]'::jsonb) ? $4) ON CONFLICT(provider,source_snapshot_key,system_id,family) DO UPDATE SET active_revision=greatest(edda_catalog.source_projection_activation.active_revision,EXCLUDED.active_revision)")
            .bind(&provider).bind(&snapshot).bind(system).bind(family).execute(&mut *db).await?;
    }
    Ok(())
}
