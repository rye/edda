//! Bounded consistent public lookups. No source calls, private reads or writes.
use crate::catalog_generation;
use anyhow::{Context, Result, ensure};
use edda_domain::{GameBodyId, SystemAddress};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Postgres, Row, Transaction};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SystemSelector {
    Address {
        system_address: SystemAddress,
    },
    Name {
        name: String,
    },
    Provider {
        provider: String,
        external_key: String,
    },
}
impl SystemSelector {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Address { .. } => {}
            Self::Name { name } => ensure!(
                !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control),
                "invalid system name"
            ),
            Self::Provider {
                provider,
                external_key,
            } => ensure!(
                matches!(provider.as_str(), "edsm" | "spansh")
                    && !external_key.is_empty()
                    && external_key.len() <= 260
                    && !external_key.chars().any(char::is_control),
                "invalid provider selector"
            ),
        }
        Ok(())
    }
}
async fn transaction(db: &mut PgConnection) -> Result<Transaction<'_, Postgres>> {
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
    Ok(tx)
}
async fn resolve_in(db: &mut PgConnection, selector: &SystemSelector, limit: u32) -> Result<Value> {
    selector.validate()?;
    ensure!((1..=100).contains(&limit), "lookup limit must be 1..100");
    let (mode, _address, name, provider, key) = match selector {
        SystemSelector::Address { system_address } => {
            (0, Some(system_address.to_string()), None, None, None)
        }
        SystemSelector::Name { name } => (1, None, Some(name.as_str()), None, None),
        SystemSelector::Provider {
            provider,
            external_key,
        } => (
            2,
            None,
            None,
            Some(provider.as_str()),
            Some(external_key.as_str()),
        ),
    };
    let rows=match selector {
        SystemSelector::Address{system_address}=>sqlx::query("SELECT s.id,s.system_address::text AS system_address,s.canonical_name,p.x_ly,p.y_ly,p.z_ly FROM edda_catalog.system_catalog s LEFT JOIN edda_catalog.system_positions p ON p.system_id=s.id WHERE s.system_address=($1::text)::numeric ORDER BY s.system_address LIMIT $2").bind(system_address.to_string()).bind(i64::from(limit)+1).fetch_all(&mut *db).await?,
        SystemSelector::Name{name}=>sqlx::query("SELECT s.id,s.system_address::text AS system_address,s.canonical_name,p.x_ly,p.y_ly,p.z_ly FROM edda_catalog.system_catalog s LEFT JOIN edda_catalog.system_positions p ON p.system_id=s.id WHERE s.id IN (SELECT id FROM edda_catalog.system_catalog WHERE lower(canonical_name)=lower($1) UNION SELECT system_id FROM edda_catalog.system_name_alias WHERE normalized_name=lower($1)) ORDER BY s.system_address LIMIT $2").bind(name).bind(i64::from(limit)+1).fetch_all(&mut *db).await?,
        SystemSelector::Provider{provider,external_key}=>sqlx::query("SELECT s.id,s.system_address::text AS system_address,s.canonical_name,p.x_ly,p.y_ly,p.z_ly FROM edda_catalog.system_catalog s LEFT JOIN edda_catalog.system_positions p ON p.system_id=s.id JOIN edda_catalog.system_provider_alias a ON a.system_id=s.id WHERE a.provider=$1 AND a.external_key=$2 ORDER BY s.system_address LIMIT $3").bind(provider).bind(external_key).bind(i64::from(limit)+1).fetch_all(&mut *db).await?,
    };
    let has_more = rows.len() > limit as usize;
    let status = if rows.is_empty() {
        "not_found"
    } else if rows.len() == 1 {
        "resolved"
    } else {
        "ambiguous"
    };
    let alternatives=rows.into_iter().take(limit as usize).map(|r|json!({"system_id":r.get::<i64,_>("id"),"system_address":r.get::<String,_>("system_address"),"name":r.get::<String,_>("canonical_name"),"position_ly":r.get::<Option<f64>,_>("x_ly").map(|x|json!({"x":x,"y":r.get::<f64,_>("y_ly"),"z":r.get::<f64,_>("z_ly")}))})).collect::<Vec<_>>();
    let mut result = json!({"status":status,"selector":selector,"alternatives":alternatives,"has_more":has_more,"identity_policy":"exact public address/provider key or exact case-insensitive name; names can be ambiguous"});
    if status == "not_found" && mode != 0 {
        let pending=sqlx::query("SELECT artifact_key,provider,provider_id,reported_name,reason FROM edda_read.unresolved_public_summary WHERE entity_kind='system' AND NOT resolved AND (($1=1 AND lower(reported_name)=lower($2)) OR ($1=2 AND provider=$3 AND 'id:'||provider_id=$4)) ORDER BY artifact_key LIMIT $5")
            .bind(mode).bind(name).bind(provider).bind(key).bind(i64::from(limit)+1).fetch_all(&mut *db).await?;
        if !pending.is_empty() {
            result["status"] = json!("unresolved");
            result["unresolved_have_more"] = json!(pending.len() > limit as usize);
            result["unresolved_sources"]=json!(pending.into_iter().take(limit as usize).map(|r|json!({"artifact_key":r.get::<String,_>("artifact_key"),"provider":r.get::<String,_>("provider"),"provider_id":r.get::<Option<String>,_>("provider_id"),"reported_name":r.get::<Option<String>,_>("reported_name"),"reason":r.get::<String,_>("reason")})).collect::<Vec<_>>());
        }
    }
    Ok(result)
}
pub async fn resolve_system(
    db: &mut PgConnection,
    selector: &SystemSelector,
    limit: u32,
) -> Result<Value> {
    let mut tx = transaction(db).await?;
    let mut value = resolve_in(&mut tx, selector, limit).await?;
    value["catalog_generation"] = json!(catalog_generation(&mut tx).await?);
    tx.commit().await?;
    Ok(value)
}
async fn point_coverage(db: &mut PgConnection, system: i64) -> Result<Value> {
    let rows=sqlx::query("SELECT c.artifact_key,c.tier,c.status,c.fields,c.reasons,c.retained_generation,c.completed_at::text AS completed_at,c.earliest_observed_at::text AS earliest_observed_at,c.latest_observed_at::text AS latest_observed_at,c.unknown_observation_times,a.provider,a.source_sha256,a.normalizer_revision,CASE WHEN p.active_revision IS NULL THEN 'legacy' WHEN p.active_revision=a.normalizer_revision THEN 'active' ELSE 'superseded' END AS projection_status FROM edda_catalog.source_system_coverage c JOIN edda_catalog.source_artifact a USING(artifact_key) LEFT JOIN edda_catalog.source_projection_activation p ON p.provider=a.provider AND p.source_snapshot_key=a.source_snapshot_key AND p.system_id=c.system_id AND p.family=CASE WHEN c.tier='system_coordinates' THEN 'system' ELSE 'body' END WHERE c.system_id=$1 ORDER BY c.artifact_key,c.tier LIMIT 101").bind(system).fetch_all(db).await?;
    let has_more = rows.len() > 100;
    let scopes=rows.into_iter().take(100).map(|r|json!({"artifact_key":r.get::<String,_>("artifact_key"),"provider":r.get::<String,_>("provider"),"snapshot":r.get::<String,_>("source_sha256"),"normalizer_revision":r.get::<i32,_>("normalizer_revision"),"projection_status":r.get::<String,_>("projection_status"),"tier":r.get::<String,_>("tier"),"status":r.get::<String,_>("status"),"fields":r.get::<Value,_>("fields"),"reasons":r.get::<Value,_>("reasons"),"retained_generation":r.get::<i64,_>("retained_generation"),"completed_at":r.get::<Option<String>,_>("completed_at"),"earliest_observed_at":r.get::<Option<String>,_>("earliest_observed_at"),"latest_observed_at":r.get::<Option<String>,_>("latest_observed_at"),"unknown_observation_times":r.get::<i64,_>("unknown_observation_times")})).collect::<Vec<_>>();
    Ok(
        json!({"status":if scopes.is_empty(){"unhydrated"}else{"partial"},"source_tiers":scopes,"has_more":has_more,"scope":"explicit public system only; no complete regional/game coverage claim"}),
    )
}
pub async fn read_system(
    db: &mut PgConnection,
    selector: &SystemSelector,
    limit: u32,
) -> Result<Value> {
    let mut tx = transaction(db).await?;
    let mut result = resolve_in(&mut tx, selector, limit).await?;
    result["catalog_generation"] = json!(catalog_generation(&mut tx).await?);
    if result["status"] == "resolved" {
        let id = result["alternatives"][0]["system_id"].as_i64().unwrap();
        let name=sqlx::query("SELECT o.artifact_key,o.observed_at::text AS observed_at,o.evidence_basis,a.provider FROM edda_read.active_system_identity_observation o JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE o.system_id=$1 ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key DESC LIMIT 1").bind(id).fetch_optional(&mut *tx).await?;
        result["name_evidence"]=name.map(|r|json!({"artifact_key":r.get::<String,_>("artifact_key"),"provider":r.get::<String,_>("provider"),"observed_at":r.get::<Option<String>,_>("observed_at"),"evidence_basis":r.get::<String,_>("evidence_basis")})).unwrap_or(Value::Null);
        let selected=sqlx::query("SELECT s.artifact_key,s.policy_version,s.forced,o.evidence_basis,o.observed_at::text AS observed_at,a.provider,a.source_sha256,(SELECT count(DISTINCT (x_ly,y_ly,z_ly))>1 FROM edda_read.active_system_identity_observation WHERE system_id=$1 AND x_ly IS NOT NULL) AS conflicting_coordinates FROM edda_catalog.position_selection s JOIN edda_read.active_system_identity_observation o ON o.system_id=s.system_id AND o.artifact_key=s.artifact_key JOIN edda_catalog.source_artifact a ON a.artifact_key=s.artifact_key WHERE s.system_id=$1").bind(id).fetch_optional(&mut *tx).await?;
        result["position_evidence"]=selected.map(|r|json!({"artifact_key":r.get::<String,_>("artifact_key"),"provider":r.get::<String,_>("provider"),"source_sha256":r.get::<String,_>("source_sha256"),"observed_at":r.get::<Option<String>,_>("observed_at"),"policy_version":r.get::<String,_>("policy_version"),"evidence_basis":r.get::<String,_>("evidence_basis"),"operator_override":r.get::<bool,_>("forced"),"conflicting_source_coordinates":r.get::<bool,_>("conflicting_coordinates")})).unwrap_or(Value::Null);
        let rows=sqlx::query("SELECT b.game_body_id,b.body_address::text AS body_address,b.canonical_name,o.artifact_key,o.observed_at::text AS observed_at FROM edda_catalog.body_catalog b LEFT JOIN edda_read.latest_body_observation o ON o.body_id=b.id WHERE b.system_id=$1 ORDER BY b.game_body_id LIMIT $2").bind(id).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        result["bodies_have_more"] = json!(rows.len() > limit as usize);
        result["bodies"]=json!(rows.into_iter().take(limit as usize).map(|r|json!({"game_body_id":r.get::<i64,_>("game_body_id"),"body_address":r.get::<Option<String>,_>("body_address"),"name":r.get::<String,_>("canonical_name"),"detail_status":if r.get::<Option<String>,_>("artifact_key").is_some(){"retained"}else{"unavailable"},"observed_at":r.get::<Option<String>,_>("observed_at")})).collect::<Vec<_>>());
        result["coverage"] = point_coverage(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(result)
}
pub async fn read_body(
    db: &mut PgConnection,
    selector: &SystemSelector,
    body: GameBodyId,
) -> Result<Value> {
    let game = i64::try_from(body.0).context("game body ID outside catalog range")?;
    let mut tx = transaction(db).await?;
    let mut result = resolve_in(&mut tx, selector, 100).await?;
    result["catalog_generation"] = json!(catalog_generation(&mut tx).await?);
    if result["status"] == "resolved" {
        let system = result["alternatives"][0]["system_id"].as_i64().unwrap();
        let row=sqlx::query("SELECT b.id,b.canonical_name,b.body_address::text AS body_address,o.artifact_key,o.observed_name,o.landable,o.body_type,o.sub_type,o.arrival_distance_ls,o.temperature_k,o.observed_at::text AS observed_at,o.source_parent_chain,o.materials_supplied,o.materials_retained,o.provider,o.source_sha256,o.normalizer_revision,coalesce(to_jsonb(o)->>'reconciliation_version','whole-observation-v2') AS reconciliation_version FROM edda_catalog.body_catalog b LEFT JOIN edda_read.latest_body_observation o ON o.body_id=b.id WHERE b.system_id=$1 AND b.game_body_id=$2").bind(system).bind(game).fetch_optional(&mut *tx).await?;
        result["body"] = if let Some(r) = row {
            let id = r.get::<i64, _>("id");
            let artifact = r.get::<Option<String>, _>("artifact_key");
            let name=sqlx::query("SELECT o.artifact_key,o.observed_at::text AS observed_at,a.provider FROM edda_read.active_body_identity_observation o JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE o.body_id=$1 ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key DESC LIMIT 1").bind(id).fetch_optional(&mut *tx).await?;
            let mut data = json!({"game_body_id":body,"body_address":r.get::<Option<String>,_>("body_address"),"name":r.get::<String,_>("canonical_name"),"detail_status":if artifact.is_some(){"retained"}else{"unavailable"}});
            let conflicts=sqlx::query("SELECT (SELECT count(*) FROM edda_catalog.body_observation WHERE body_id=$1) AS observations,(SELECT count(DISTINCT (landable,body_type,sub_type,arrival_distance_ls,temperature_k,source_parent_chain))>1 FROM edda_catalog.body_observation WHERE body_id=$1) AS attributes_differ,EXISTS(SELECT material_key FROM edda_catalog.body_material_observation WHERE body_id=$1 GROUP BY material_key HAVING count(DISTINCT percent)>1) AS materials_differ").bind(id).fetch_one(&mut *tx).await?;
            data["conflicts"] = json!({"retained_observations":conflicts.get::<i64,_>("observations"),"attributes_differ":conflicts.get::<bool,_>("attributes_differ"),"material_values_differ":conflicts.get::<bool,_>("materials_differ")});
            data["name_evidence"]=name.map(|r|json!({"artifact_key":r.get::<String,_>("artifact_key"),"provider":r.get::<String,_>("provider"),"observed_at":r.get::<Option<String>,_>("observed_at")})).unwrap_or(Value::Null);
            if let Some(artifact) = artifact {
                let known = r.get::<Option<bool>, _>("materials_supplied") == Some(true)
                    && r.get::<Option<bool>, _>("materials_retained") == Some(true);
                let evicted:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_catalog.source_system_coverage WHERE artifact_key=$1 AND system_id=$2 AND tier='body_materials' AND status='evicted')").bind(&artifact).bind(system).fetch_one(&mut *tx).await?;
                let unresolved=sqlx::query("SELECT provider_material_key,percent FROM edda_catalog.unresolved_material_observation WHERE artifact_key=$1 AND body_id=$2 ORDER BY provider_material_key LIMIT 101").bind(&artifact).bind(id).fetch_all(&mut *tx).await?;
                data["material_status"] = json!(if r.get::<Option<bool>, _>("materials_retained")
                    == Some(false)
                {
                    if evicted { "evicted" } else { "unhydrated" }
                } else if !known {
                    "unknown"
                } else if !unresolved.is_empty() {
                    "partial"
                } else {
                    "complete"
                });
                data["unresolved_materials_have_more"] = json!(unresolved.len() > 100);
                data["unresolved_materials"]=json!(unresolved.into_iter().take(100).map(|r|json!({"provider_key":r.get::<String,_>("provider_material_key"),"percent":r.get::<f64,_>("percent")})).collect::<Vec<_>>());
                let materials=sqlx::query("SELECT m.material_key,m.percent,d.grade FROM edda_catalog.body_material_observation m JOIN edda_catalog.material_definition d USING(material_key) WHERE m.artifact_key=$1 AND m.body_id=$2 ORDER BY m.material_key LIMIT 101").bind(&artifact).bind(id).fetch_all(&mut *tx).await?;
                ensure!(materials.len() <= 100, "material result exceeds bound");
                data["materials"] = if known {
                    json!(materials.into_iter().map(|r|json!({"key":r.get::<String,_>("material_key"),"percent":r.get::<f64,_>("percent"),"grade":r.get::<Option<i16>,_>("grade")})).collect::<Vec<_>>())
                } else {
                    Value::Null
                };
                data["attributes"] = json!({"landable":r.get::<Option<bool>,_>("landable"),"body_type":r.get::<Option<String>,_>("body_type"),"sub_type":r.get::<Option<String>,_>("sub_type"),"arrival_distance_ls":r.get::<Option<f64>,_>("arrival_distance_ls"),"temperature_k":r.get::<Option<f64>,_>("temperature_k"),"parent_chain":r.get::<Option<Value>,_>("source_parent_chain")});
                data["evidence"] = json!({"artifact_key":artifact,"provider":r.get::<Option<String>,_>("provider"),"source_sha256":r.get::<Option<String>,_>("source_sha256"),"observed_at":r.get::<Option<String>,_>("observed_at"),"normalizer_revision":r.get::<Option<i32>,_>("normalizer_revision"),"reconciliation_version":r.get::<String,_>("reconciliation_version")});
            } else {
                data["material_status"] = json!("unavailable");
                data["materials"] = Value::Null;
                data["attributes"] = Value::Null;
            }
            data
        } else {
            json!({"game_body_id":body,"detail_status":"not_found","interpretation":"no retained public body identity; not evidence of game-wide absence"})
        };
        result["coverage"] = point_coverage(&mut tx, system).await?;
    }
    tx.commit().await?;
    Ok(result)
}
