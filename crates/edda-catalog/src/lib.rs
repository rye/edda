//! Catalog-owned migration and sample loading; independent of journal transport.
use anyhow::{Context, Result, ensure};
use edda_domain::RegionalSystem;
use edda_prepared_source::{JsonlReader, MAX_RECORD_BYTES, read_manifest};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::{fs::File, path::Path};
mod coverage;
pub use coverage::{catalog_generation, coverage_for_system};
mod identity;
mod measurements;
mod projection;
pub use measurements::resource_counts;
mod leased_import;
pub use leased_import::{ImportLease, load_leased_extract};
pub mod retention;
pub use identity::{resume_position_selection, select_position};
pub mod cache_data;
pub mod import;
pub mod read;
pub mod reader_scope;
use import::{DetailTier, ExtractSelection};

const MIGRATION: &str = include_str!("../../../migrations/0001_sample_catalog.sql");
const INTEGRITY_MIGRATION: &str = include_str!("../../../migrations/0003_catalog_integrity.sql");
const COVERAGE_MIGRATION: &str =
    include_str!("../../../migrations/0004_catalog_coverage_retention.sql");
const IDENTITY_MIGRATION: &str = include_str!("../../../migrations/0005_catalog_identity.sql");
const LOOKUP_MIGRATION: &str = include_str!("../../../migrations/0006_catalog_lookup_indexes.sql");
const PROJECTION_MIGRATION: &str =
    include_str!("../../../migrations/0007_source_projection_revision.sql");
const MANIFEST_PRIVACY_MIGRATION: &str =
    include_str!("../../../migrations/0011_public_manifest_privacy.sql");
const MUTATION_PORT_MIGRATION: &str =
    include_str!("../../../migrations/0012_catalog_mutation_ports.sql");
const LEASED_IMPORT_MIGRATION: &str =
    include_str!("../../../migrations/0017_catalog_leased_import.sql");
const EQUIVALENT_BODY_MIGRATION: &str =
    include_str!("../../../migrations/0025_equivalent_body_projection.sql");

/// Operator-only role setup; never called by request handlers.
pub async fn configure_material_reader(db: &mut PgConnection) -> Result<()> {
    sqlx::raw_sql(include_str!("configure_reader.sql"))
        .execute(db)
        .await?;
    Ok(())
}
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='30s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
        .execute(&mut *tx)
        .await?;
    sqlx::raw_sql("CREATE SCHEMA IF NOT EXISTS edda_catalog; CREATE TABLE IF NOT EXISTS edda_catalog.schema_migration(version integer PRIMARY KEY,sha256 text NOT NULL);").execute(&mut *tx).await?;
    for (version, migration) in [
        (1, MIGRATION),
        (3, INTEGRITY_MIGRATION),
        (4, COVERAGE_MIGRATION),
        (5, IDENTITY_MIGRATION),
        (6, LOOKUP_MIGRATION),
        (7, PROJECTION_MIGRATION),
        (11, MANIFEST_PRIVACY_MIGRATION),
        (12, MUTATION_PORT_MIGRATION),
        (17, LEASED_IMPORT_MIGRATION),
        (25, EQUIVALENT_BODY_MIGRATION),
    ] {
        let hash = format!("{:x}", Sha256::digest(migration.as_bytes()));
        let existing: Option<String> =
            sqlx::query_scalar("SELECT sha256 FROM edda_catalog.schema_migration WHERE version=$1")
                .bind(version)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(existing) = existing {
            ensure!(
                existing == hash,
                "applied migration differs from source; refusing schema drift"
            );
        } else {
            sqlx::raw_sql(migration).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO edda_catalog.schema_migration VALUES($1,$2)")
                .bind(version)
                .bind(hash)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Bounded operator inventory, including previously installed component versions.
/// A schema version being present is not full-spec acceptance or deployment.
pub async fn migration_versions(db: &mut PgConnection) -> Result<Vec<i32>> {
    let versions: Vec<i32> = sqlx::query_scalar(
        "SELECT version FROM edda_catalog.schema_migration ORDER BY version LIMIT 65",
    )
    .fetch_all(db)
    .await?;
    ensure!(
        versions.len() <= 64 && versions.iter().all(|v| *v > 0),
        "invalid bounded migration inventory"
    );
    Ok(versions)
}

pub async fn load_extract(db: &mut PgConnection, directory: &Path) -> Result<Value> {
    load_extract_inner(db, directory, false, None, None).await
}
pub async fn reconcile_extract(db: &mut PgConnection, directory: &Path) -> Result<Value> {
    load_extract_inner(db, directory, true, None, None).await
}
pub async fn load_scoped_extract(
    db: &mut PgConnection,
    directory: &Path,
    selection: &ExtractSelection,
) -> Result<Value> {
    selection.validate()?;
    load_extract_inner(db, directory, false, Some(selection), None).await
}
#[derive(Debug, Clone, Copy)]
pub enum BroadChunkKind {
    Identities,
    Details,
}
/// Explicit operator broad-scan port. A bounded derived prefix is never passed
/// off as a completed upstream source, and identity-only merges cannot replace
/// an existing body projection. Runtime leased-worker semantics are unchanged.
pub async fn load_broad_chunk(
    db: &mut PgConnection,
    directory: &Path,
    kind: BroadChunkKind,
    artifact_sha256: &str,
) -> Result<Value> {
    let file = directory.join("systems.jsonl");
    ensure!(
        file.symlink_metadata()?.is_file() && file.metadata()?.len() <= 4 * 1024 * 1024,
        "broad chunk requires a regular bounded stream"
    );
    let meta = directory.join("manifest.json");
    ensure!(
        meta.symlink_metadata()?.is_file() && meta.metadata()?.len() <= 1048576,
        "broad chunk requires bounded regular metadata"
    );
    let manifest = read_manifest(directory)?.into_value();
    ensure!(
        manifest["source_sha256"].as_str() == Some(artifact_sha256),
        "broad chunk differs from frozen artifact"
    );
    let expected = match kind {
        BroadChunkKind::Identities => "system",
        BroadChunkKind::Details => "body",
    };
    ensure!(
        manifest["projection_families"] == json!([expected]),
        "broad chunk has the wrong projection family"
    );
    load_extract_inner(db, directory, false, None, Some(kind)).await
}
async fn load_extract_inner(
    db: &mut PgConnection,
    directory: &Path,
    force_reconcile: bool,
    selection: Option<&ExtractSelection>,
    broad: Option<BroadChunkKind>,
) -> Result<Value> {
    let metadata = read_manifest(directory)?;
    if let Some(selection) = selection {
        ensure!(
            metadata.sha256() == selection.manifest_sha256,
            "prepared source manifest changed"
        );
    }
    let m = metadata.into_value();
    let quarantine = if broad.is_none() {
        edda_prepared_source::manifest_quarantine(&m)?
    } else {
        None
    };
    if let Some(summary) = &quarantine {
        edda_prepared_source::verify_quarantine(directory, summary, &|| Ok(()))?;
    }
    ensure!(
        (m["format_version"] == 1
            || m["format_version"] == 2
            || (quarantine.is_some() && broad.is_none()))
            && (quarantine.is_some() || m["source_scan_complete"] == broad.is_none()),
        "unsupported or unfinished extract"
    );
    ensure!(
        m["coverage"]["status"] == "partial",
        "prototype accepts explicitly partial extracts only"
    );
    let provider = m["source"].as_str().context("missing provider")?;
    ensure!(
        matches!(provider, "edsm" | "spansh"),
        "unsupported provider"
    );
    let source = m["source_sha256"]
        .as_str()
        .context("missing source digest")?;
    let output = m["output_sha256"]
        .as_str()
        .context("missing output digest")?;
    for digest in [source, output] {
        ensure!(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid artifact digest"
        );
    }
    let revision = projection::revision(&m)?;
    let families = projection::families(&m)?;
    let snapshot = projection::snapshot_key(source, &m)?;
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    sqlx::query("SET LOCAL TIME ZONE 'UTC'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await?;
    // Serialize prototype writers to keep identity/coordinate checks deterministic.
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
        .execute(&mut *tx)
        .await?;
    if quarantine.is_some() {
        ensure!(
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM edda_catalog.schema_migration WHERE version=34)"
            )
            .fetch_one(&mut *tx)
            .await?,
            "partial disposition format3 requires migration34"
        );
    }
    // Preserve pre-revision artifact references while separating future parser runs.
    let prior: Option<String> = sqlx::query_scalar("SELECT artifact_key FROM edda_catalog.source_artifact WHERE provider=$1 AND source_sha256=$2 AND output_sha256=$3 AND normalizer_revision=$4 AND source_snapshot_key=$5 AND (SELECT jsonb_agg(v ORDER BY v) FROM (SELECT DISTINCT v FROM jsonb_array_elements(coalesce(manifest->'projection_families','[\"system\",\"body\"]'::jsonb)) v) family_set)=$6 ORDER BY artifact_key LIMIT 1")
        .bind(provider).bind(source).bind(output).bind(revision).bind(&snapshot).bind(&families).fetch_optional(&mut *tx).await?;
    let existing = prior.is_some();
    let key = prior.unwrap_or_else(|| {
        format!(
            "{:x}",
            Sha256::digest(format!(
                "{provider}:{snapshot}:{output}:{revision}:{families}"
            ))
        )
    });
    let next_generation = catalog_generation(&mut tx).await? + 1;
    if !existing {
        sqlx::query("INSERT INTO edda_catalog.source_artifact(artifact_key,provider,source_sha256,output_sha256,manifest,coverage_status,normalizer_revision,source_snapshot_key) VALUES($1,$2,$3,$4,edda_catalog.public_source_manifest($5),'partial',$6,$7)").bind(&key).bind(provider).bind(source).bind(output).bind(sqlx::types::Json(m.clone())).bind(revision).bind(&snapshot).execute(&mut *tx).await?;
    }
    let mut reader = JsonlReader::new(
        File::open(directory.join("systems.jsonl"))?,
        MAX_RECORD_BYTES,
        None,
    )?;
    let mut systems = 0u64;
    let mut bodies = 0u64;
    let mut changed_systems = 0u64;
    let mut rehydrated_systems = 0u64;
    let mut audited_systems = 0u64;
    let mut seen_systems = std::collections::BTreeSet::new();
    let mut scanned_bytes = 0u64;
    let mut discarded_systems = 0u64;
    let tier = if matches!(broad, Some(BroadChunkKind::Identities)) {
        DetailTier::SystemCoordinates
    } else {
        selection.map_or(DetailTier::BodyMaterials, |s| s.tier)
    };
    while let Some(line) = reader.read_record()? {
        scanned_bytes += line.len() as u64;
        if broad.is_some() {
            ensure!(
                scanned_bytes <= 4 * 1024 * 1024,
                "broad chunk exceeds finite byte budget"
            );
        }
        if let Some(selection) = selection {
            ensure!(
                scanned_bytes <= selection.max_bytes,
                "prepared source exceeds frozen byte budget"
            );
        }
        let row: RegionalSystem = serde_json::from_slice(&line)?;
        // Preserve the prepared normalized DTO's numeric representation for
        // the same database-canonical pre-tier proof used by the closed port.
        let original_normalized_record: Value = serde_json::from_slice(&line)?;
        let mut s = row.system;
        let system_record = serde_json::to_value(&s)?;
        ensure!(
            s.provider == provider,
            "record provider differs from artifact"
        );
        s.position_ly = s.position_ly.map(|p| p.validate()).transpose()?;
        systems += 1;
        bodies += s.bodies.as_ref().map_or(0, Vec::len) as u64;
        if broad.is_some() {
            ensure!(
                systems <= 64 && bodies <= 1024,
                "broad chunk exceeds finite record/body budget"
            );
        }
        if let Some(selection) = selection {
            ensure!(
                systems <= 64 && bodies <= selection.max_bodies,
                "prepared source exceeds frozen record budget"
            );
            if !s
                .system_address
                .is_some_and(|id| selection.systems.contains(&id))
            {
                discarded_systems += 1;
                continue;
            }
        }
        let Some(address) = identity::address(&mut tx, &s).await? else {
            identity::quarantine(
                &mut tx,
                &key,
                "system",
                None,
                s.provider_id.as_deref(),
                system_record,
                "unresolved_provider_system_identity",
            )
            .await?;
            continue;
        };
        s.system_address = Some(address);
        ensure!(
            seen_systems.insert(address),
            "duplicate canonical system in one artifact requires explicit reconciliation"
        );
        ensure!(
            !s.name.is_empty() && s.name.len() <= 512,
            "invalid public system name"
        );
        if existing && !force_reconcile {
            let retained=sqlx::query("SELECT count(*) AS tiers,coalesce(bool_or(c.status='evicted'),false) AS evicted,coalesce(bool_or(c.selection_policy='legacy-exact-source-system-v1'),false) AS legacy FROM edda_catalog.source_system_coverage c JOIN edda_catalog.system_catalog s ON s.id=c.system_id WHERE c.artifact_key=$1 AND s.system_address=($2::text)::numeric AND c.tier=$3")
                .bind(&key).bind(address.to_string()).bind(tier.as_str()).fetch_one(&mut *tx).await?;
            let evicted = retained.get::<bool, _>("evicted");
            let legacy = retained.get::<bool, _>("legacy");
            if retained.get::<i64, _>("tiers") > 0 && !evicted && !legacy {
                continue;
            }
            if evicted {
                rehydrated_systems += 1
            } else {
                audited_systems += 1
            }
        }
        changed_systems += 1;
        let system_id:i64=sqlx::query_scalar("INSERT INTO edda_catalog.system_catalog(system_address,canonical_name) VALUES(($1::text)::numeric,$2) ON CONFLICT(system_address) DO UPDATE SET system_address=EXCLUDED.system_address RETURNING id").bind(address.to_string()).bind(&s.name).fetch_one(&mut *tx).await?;
        sqlx::query("INSERT INTO edda_catalog.system_name_alias(system_id,normalized_name,observed_name,artifact_key) VALUES($1,lower($2),$2,$3) ON CONFLICT DO NOTHING")
            .bind(system_id).bind(&s.name).bind(&key).execute(&mut *tx).await?;
        identity::record_system(&mut tx, &key, system_id, &s).await?;
        identity::resolve_quarantine(&mut tx, &key, &system_record, system_id, None).await?;
        if tier == DetailTier::SystemCoordinates {
            s.bodies = None;
        }
        let original_bodies = s.bodies.take();
        let mut known_bodies = Vec::new();
        let mut body_records = std::collections::BTreeMap::new();
        let mut complete_body_records = std::collections::BTreeMap::new();
        let mut missing_body_ids = 0;
        if let Some(bodies) = original_bodies {
            for (ordinal, mut body) in bodies.into_iter().enumerate() {
                // Prove the complete original normalization before admission
                // strips composition. It cannot be reconstructed from retained
                // rows after tier selection or eviction.
                let complete_record = original_normalized_record["system"]["bodies"]
                    .get(ordinal)
                    .context("original normalized body missing")?
                    .clone();
                if tier == DetailTier::BodyDetails {
                    body.material_percent = None;
                }
                let record = serde_json::to_value(&body)?;
                body.game_body_id =
                    identity::game_body_id(&mut tx, provider, system_id, &body).await?;
                if let Some(game_id) = body.game_body_id {
                    body_records.insert(game_id, record);
                    complete_body_records.insert(game_id, complete_record);
                    known_bodies.push(body);
                } else {
                    identity::quarantine(
                        &mut tx,
                        &key,
                        "body",
                        Some(system_id),
                        body.provider_id.as_deref(),
                        record,
                        "unresolved_provider_body_identity",
                    )
                    .await?;
                    missing_body_ids += 1;
                }
            }
            s.bodies = Some(known_bodies);
        }
        let mut coverage_drafts = coverage::classify(&s)?;
        if quarantine.is_some() {
            for draft in &mut coverage_drafts {
                if draft.1 == "complete" {
                    draft.1 = "partial";
                }
                draft
                    .3
                    .as_array_mut()
                    .unwrap()
                    .push(json!("source_records_quarantined"));
            }
        }
        if broad.is_some() {
            for draft in &mut coverage_drafts {
                if draft.1 == "complete" {
                    draft.1 = "partial";
                }
                draft
                    .3
                    .as_array_mut()
                    .unwrap()
                    .push(json!("bounded_source_chunk"));
            }
        }
        coverage_drafts.retain(|d| match tier {
            DetailTier::SystemCoordinates => d.0 == "system_coordinates",
            DetailTier::BodyDetails => d.0 != "body_materials",
            DetailTier::BodyMaterials => true,
        });
        coverage_drafts.retain(|d| {
            families.as_array().unwrap().iter().any(|f| {
                f == if d.0 == "system_coordinates" {
                    "system"
                } else {
                    "body"
                }
            })
        });
        if missing_body_ids > 0 {
            for draft in coverage_drafts
                .iter_mut()
                .filter(|d| d.0 != "system_coordinates")
            {
                draft.1 = "partial";
                draft
                    .3
                    .as_array_mut()
                    .unwrap()
                    .push(json!("unresolved_body_identity"));
            }
        }
        sqlx::query("INSERT INTO edda_catalog.system_source VALUES($1,$2) ON CONFLICT DO NOTHING")
            .bind(&key)
            .bind(system_id)
            .execute(&mut *tx)
            .await?;
        for b in s.bodies.unwrap_or_default() {
            let game_id =
                i64::try_from(b.game_body_id.context("prototype requires game body ID")?.0)
                    .context("game body ID outside supported range")?;
            let body_id: Option<i64> = sqlx::query_scalar(
                "INSERT INTO edda_catalog.body_catalog AS existing(system_id,game_body_id,body_address,canonical_name)
                 VALUES($1,$2,($3::text)::numeric,$4)
                 ON CONFLICT(system_id,game_body_id) DO UPDATE
                 SET body_address=COALESCE(existing.body_address,EXCLUDED.body_address)
                 WHERE existing.body_address IS NULL
                    OR EXCLUDED.body_address IS NULL
                    OR existing.body_address=EXCLUDED.body_address
                 RETURNING id",
            )
            .bind(system_id)
            .bind(game_id)
            .bind(b.body_address.map(|id| id.to_string()))
            .bind(&b.name)
            .fetch_optional(&mut *tx)
            .await?;
            let body_id = body_id.context(
                "body address conflict requires explicit reconciliation; no observation attached",
            )?;
            sqlx::query("INSERT INTO edda_catalog.body_name_alias(body_id,observed_name,artifact_key) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
                .bind(body_id).bind(&b.name).bind(&key).execute(&mut *tx).await?;
            ensure!(
                !b.name.is_empty() && b.name.len() <= 512,
                "invalid public body name"
            );
            identity::record_body(&mut tx, &key, system_id, body_id, provider, &b).await?;
            identity::resolve_quarantine(
                &mut tx,
                &key,
                body_records.get(&b.game_body_id.unwrap()).unwrap(),
                system_id,
                Some(body_id),
            )
            .await?;
            let parents = b
                .parents
                .as_ref()
                .map(serde_json::to_value)
                .transpose()?
                .map(sqlx::types::Json);
            sqlx::query("INSERT INTO edda_catalog.body_observation(artifact_key,body_id,observed_name,landable,arrival_distance_ls,temperature_k,observed_at,source_parent_chain,materials_supplied,body_type,sub_type,materials_retained,normalized_body_sha256) VALUES($1,$2,$3,$4,$5,$6,($7::text)::timestamptz,$8,$9,$10,$11,$12,encode(sha256(convert_to('normalized-body-v1:'||edda_retention.import_body_shape($13::jsonb,'body_materials')::text,'UTF8')),'hex')) ON CONFLICT(artifact_key,body_id) DO UPDATE SET normalized_body_sha256=COALESCE(edda_catalog.body_observation.normalized_body_sha256,EXCLUDED.normalized_body_sha256),materials_retained=edda_catalog.body_observation.materials_retained OR EXCLUDED.materials_retained,materials_supplied=CASE WHEN EXCLUDED.materials_retained THEN EXCLUDED.materials_supplied ELSE edda_catalog.body_observation.materials_supplied END,body_type=COALESCE(edda_catalog.body_observation.body_type,EXCLUDED.body_type),sub_type=COALESCE(edda_catalog.body_observation.sub_type,EXCLUDED.sub_type) WHERE edda_catalog.body_observation.normalized_body_sha256 IS NULL OR NOT edda_catalog.body_observation.materials_retained OR edda_catalog.body_observation.body_type IS NULL OR edda_catalog.body_observation.sub_type IS NULL").bind(&key).bind(body_id).bind(&b.name).bind(b.landable).bind(b.arrival_distance_ls.map(|v|v.get())).bind(b.surface_temperature_k.map(|v|v.get())).bind(&b.observed_at).bind(parents).bind(b.material_percent.is_some()).bind(&b.body_type).bind(&b.sub_type).bind(tier==DetailTier::BodyMaterials).bind(complete_body_records.get(&b.game_body_id.unwrap()).unwrap()).execute(&mut *tx).await?;
            for (material, percent) in b.material_percent.unwrap_or_default() {
                let canonical = edda_domain::MaterialKey::new(&material)?;
                if canonical.raw_grade().is_none() {
                    sqlx::query("INSERT INTO edda_catalog.unresolved_material_observation(artifact_key,body_id,provider_material_key,percent) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
                        .bind(&key).bind(body_id).bind(&material).bind(percent.get()).execute(&mut *tx).await?;
                    continue;
                }
                sqlx::query(
                    "INSERT INTO edda_catalog.body_material_observation VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",
                )
                .bind(&key)
                .bind(body_id)
                .bind(material)
                .bind(percent.get())
                .execute(&mut *tx)
                .await?;
            }
        }
        sqlx::query("INSERT INTO edda_catalog.body_parent_observation(artifact_key,system_id,child_body_id,depth,parent_kind,parent_game_body_id,parent_body_id) SELECT o.artifact_key,b.system_id,b.id,p.ordinality::integer-1,e.key,e.value::numeric,parent.id FROM edda_catalog.body_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id CROSS JOIN LATERAL jsonb_array_elements(o.source_parent_chain) WITH ORDINALITY p(value,ordinality) CROSS JOIN LATERAL jsonb_each_text(p.value) e(key,value) LEFT JOIN edda_catalog.body_catalog parent ON parent.system_id=b.system_id AND parent.game_body_id::numeric=e.value::numeric WHERE o.artifact_key=$1 AND b.system_id=$2 ON CONFLICT DO NOTHING")
            .bind(&key).bind(system_id).execute(&mut *tx).await?;
        coverage::record(
            &mut tx,
            &key,
            system_id,
            next_generation,
            if s.position_ly.is_some() {
                s.observed_at.as_deref()
            } else {
                None
            },
            coverage_drafts,
            quarantine.is_some(),
        )
        .await?;
        projection::activate(
            &mut tx,
            &key,
            system_id,
            tier != DetailTier::SystemCoordinates,
        )
        .await?;
        identity::project_system(&mut tx, system_id, next_generation).await?;
        identity::validate_selected_tree(&mut tx, system_id).await?;
    }
    ensure!(
        reader.finish()?.sha256 == output,
        "extract checksum mismatch; transaction rolled back"
    );
    ensure!(
        m["systems_selected"].as_u64() == Some(systems)
            && m["bodies_selected"].as_u64() == Some(bodies),
        "extract count mismatch"
    );
    if let Some(selection) = selection {
        ensure!(
            seen_systems == selection.systems,
            "prepared source does not contain the entire frozen scope"
        );
    }
    if changed_systems > 0 || !existing {
        sqlx::query("UPDATE edda_catalog.catalog_state SET generation=$1 WHERE singleton")
            .bind(next_generation)
            .execute(&mut *tx)
            .await?;
    }
    let pending=sqlx::query("SELECT count(*) FILTER(WHERE entity_kind='system' AND resolved_system_id IS NULL) AS systems,count(*) FILTER(WHERE entity_kind='body' AND resolved_body_id IS NULL) AS bodies FROM edda_catalog.unresolved_public_entity WHERE artifact_key=$1").bind(&key).fetch_one(&mut *tx).await?;
    let unresolved_systems = pending.get::<i64, _>("systems");
    let unresolved_bodies = pending.get::<i64, _>("bodies");
    tx.commit().await?;
    Ok(
        json!({"artifact_key":key,"already_loaded":existing,"rehydrated_systems":rehydrated_systems,"audited_systems":audited_systems,"systems":systems,"bodies":bodies,"scanned_bytes":scanned_bytes,"discarded_systems":discarded_systems,"merged_systems":changed_systems,"coverage":"partial","unresolved_systems":unresolved_systems,"unresolved_bodies":unresolved_bodies}),
    )
}
