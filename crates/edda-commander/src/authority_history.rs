//! Bounded read-only proof of immutable authority transitions. The caller owns
//! the operator metadata scope,943 transaction fence and locked archive audit.
use crate::{ApiAuthority, GenerationPolicy};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use std::collections::BTreeSet;
use std::time::Instant;
use uuid::Uuid;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edge {
    ordinal: u32,
    operation_id: Uuid,
    kind: String,
    previous: ApiAuthority,
    next: ApiAuthority,
    previous_generation: Uuid,
    next_generation: Uuid,
    through: u64,
    prefix_sha256: String,
    previous_state_sha256: String,
    target_state_sha256: String,
    previous_parser: u32,
    previous_reducer: u32,
    target_parser: u32,
    target_reducer: u32,
    receipt: Value,
    receipt_sha256: String,
    recorded_at: String,
}
fn absorb(hash: &mut Sha256, value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
    Ok(())
}
pub(crate) async fn audit(
    db: &mut PgConnection,
    authority: &ApiAuthority,
    policy: &GenerationPolicy,
    permitted_tip: Option<&ApiAuthority>,
    started: Instant,
    max_seconds: u32,
) -> Result<(u32, String)> {
    let anchor:Value=sqlx::query_scalar("SELECT pg_catalog.to_jsonb(a) FROM edda_commander.authority_anchor a WHERE singleton AND pg_catalog.octet_length(authority::pg_catalog.text)<=4096").fetch_one(&mut *db).await?;
    ensure!(
        anchor["singleton"] == true && anchor.as_object().is_some_and(|o| o.len() == 3),
        "invalid authority history anchor"
    );
    let mut tip: ApiAuthority = serde_json::from_value(anchor["authority"].clone())?;
    ensure!(
        tip.profile_id == authority.profile_id
            && !tip.authority_id.is_nil()
            && !tip.generation_id.is_nil(),
        "authority anchor identity differs"
    );
    let summary=sqlx::query("SELECT pg_catalog.count(*) AS n,pg_catalog.count(*) FILTER(WHERE pg_catalog.octet_length(receipt::pg_catalog.text)>24576 OR pg_catalog.octet_length(previous::pg_catalog.text)>4096 OR pg_catalog.octet_length(next::pg_catalog.text)>4096) AS invalid FROM edda_commander.authority_transition").fetch_one(&mut *db).await?;
    let count = u32::try_from(summary.get::<i64, _>("n"))?;
    ensure!(
        count < policy.metadata_limit && count <= 127 && summary.get::<i64, _>("invalid") == 0,
        "authority history exceeds finite metadata budget"
    );
    let rows=sqlx::query("SELECT pg_catalog.to_jsonb(t) AS body,pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(receipt::pg_catalog.text,'UTF8')),'hex') AS actual_digest FROM edda_commander.authority_transition t ORDER BY ordinal LIMIT 128").fetch_all(&mut *db).await?;
    ensure!(
        rows.len() == count as usize,
        "authority history inventory differs"
    );
    let mut hash = Sha256::new();
    hash.update(b"edda-authority-transitions-v1\0");
    absorb(&mut hash, &anchor)?;
    let mut generations = BTreeSet::from([tip.generation_id]);
    let mut previous_through = 0;
    for (index, row) in rows.iter().enumerate() {
        crate::backup::budget(started, max_seconds)?;
        let body: Value = row.get("body");
        let edge: Edge = serde_json::from_value(body.clone())?;
        ensure!(
            edge.ordinal == index as u32 + 1
                && !edge.operation_id.is_nil()
                && edge.previous == tip
                && edge.previous_generation == edge.previous.generation_id
                && edge.next_generation == edge.next.generation_id
                && edge.previous.profile_id == authority.profile_id
                && edge.next.profile_id == authority.profile_id
                && edge.previous.authority_id != edge.next.authority_id
                && edge.previous_generation != edge.next_generation
                && generations.insert(edge.next_generation)
                && edge.through >= previous_through
                && edge.receipt_sha256 == row.get::<String, _>("actual_digest")
                && !edge.recorded_at.is_empty()
                && edge.recorded_at.len() <= 128,
            "authority edge identity/order/digest differs"
        );
        crate::require_supported_versions(edge.previous_parser, edge.previous_reducer)?;
        crate::require_supported_versions(edge.target_parser, edge.target_reducer)?;
        ensure!(
            matches!(edge.kind.as_str(), "physical" | "parser_upgrade"),
            "unknown authority transition kind"
        );
        let valid: bool = if edge.kind == "physical" {
            sqlx::query_scalar("SELECT edda_commander.valid_rebind_intent($1)")
                .bind(&edge.receipt["intent"])
                .fetch_one(&mut *db)
                .await?
        } else {
            sqlx::query_scalar("SELECT edda_commander.valid_upgrade_intent($1)")
                .bind(&edge.receipt["intent"])
                .fetch_one(&mut *db)
                .await?
        };
        ensure!(
            valid
                && edge.receipt["state"] == "verified"
                && edge.receipt["singleton"] == true
                && edge.receipt.as_object().is_some_and(|o| o.len() == 6)
                && ["prepared_at", "applied_at", "verified_at"]
                    .iter()
                    .all(|k| edge.receipt[*k]
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && s.len() <= 128)),
            "invalid verified transition receipt"
        );
        let intent = &edge.receipt["intent"];
        ensure!(
            intent["operation_id"]
                .as_str()
                .and_then(|s| s.parse::<Uuid>().ok())
                == Some(edge.operation_id)
                && intent["previous"] == serde_json::to_value(&edge.previous)?
                && intent["next"] == serde_json::to_value(&edge.next)?
                && intent["through"]
                    .as_str()
                    .and_then(|s| s.parse::<u64>().ok())
                    == Some(edge.through)
                && intent["prefix_sha256"] == edge.prefix_sha256,
            "retained receipt is not the exact authority edge"
        );
        if edge.kind == "physical" {
            ensure!(
                intent["state_sha256"] == edge.previous_state_sha256
                    && edge.previous_state_sha256 == edge.target_state_sha256
                    && edge.previous_parser == edge.target_parser
                    && edge.previous_reducer == edge.target_reducer,
                "physical transition changed parser/checkpoint semantics"
            );
        } else {
            ensure!(
                intent["previous_state_sha256"] == edge.previous_state_sha256
                    && intent["target_state_sha256"] == edge.target_state_sha256
                    && intent["previous_parser"] == edge.previous_parser
                    && intent["previous_reducer"] == edge.previous_reducer
                    && intent["target_parser"] == edge.target_parser
                    && intent["target_reducer"] == edge.target_reducer
                    && matches!(
                        edge.target_parser,
                        crate::CORRECTED_PARSER_VERSION | crate::EXPANDED_PARSER_VERSION
                    )
                    && edge.target_parser >= edge.previous_parser
                    && edge.target_reducer == crate::REDUCER_VERSION
                    && edge.previous.filesystem == edge.next.filesystem,
                "parser transition version/physical proof differs"
            );
        }
        let expected: String = if edge.through == 0 {
            "0".repeat(64)
        } else {
            sqlx::query_scalar("SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=$1::pg_catalog.text::pg_catalog.numeric").bind(edge.through.to_string()).fetch_one(&mut *db).await?
        };
        ensure!(
            expected == edge.prefix_sha256,
            "authority edge raw prefix differs"
        );
        for (id, parser, reducer, source) in [
            (
                edge.previous_generation,
                edge.previous_parser,
                edge.previous_reducer,
                true,
            ),
            (
                edge.next_generation,
                edge.target_parser,
                edge.target_reducer,
                false,
            ),
        ] {
            crate::backup::budget(started, max_seconds)?;
            let proof=sqlx::query("SELECT g.state,g.parser_version,g.reducer_version,c.processed_through::pg_catalog.text,c.prefix_sha256,c.state_sha256,c.state_bytes_length FROM edda_commander.generation g JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE g.id=$1::pg_catalog.text::pg_catalog.uuid").bind(id.to_string()).fetch_one(&mut *db).await?;
            let through = proof.get::<String, _>("processed_through").parse::<u64>()?;
            ensure!(
                proof.get::<i32, _>("parser_version") == i32::try_from(parser)?
                    && proof.get::<i32, _>("reducer_version") == i32::try_from(reducer)?
                    && (2..=1048576).contains(&proof.get::<i32, _>("state_bytes_length"))
                    && if source {
                        proof.get::<String, _>("state") == "retired"
                            && through == edge.through
                            && proof.get::<String, _>("prefix_sha256") == edge.prefix_sha256
                            && proof.get::<String, _>("state_sha256") == edge.previous_state_sha256
                    } else {
                        matches!(
                            proof.get::<String, _>("state").as_str(),
                            "retired" | "active"
                        ) && through >= edge.through
                            && (through > edge.through
                                || (proof.get::<String, _>("prefix_sha256") == edge.prefix_sha256
                                    && proof.get::<String, _>("state_sha256")
                                        == edge.target_state_sha256))
                    },
                "historical checkpoint identity/hash/prefix differs"
            );
        }
        absorb(&mut hash, &body)?;
        previous_through = edge.through;
        tip = edge.next;
    }
    ensure!(
        &tip == permitted_tip.unwrap_or(authority),
        "authority history tip differs from current transition"
    );
    // Each retained operational receipt is also bound to its immutable edge;
    // superseded receipts do not become a second permanent payload pin.
    for (table, kind) in [
        ("physical_rebind", "physical"),
        ("parser_upgrade", "parser_upgrade"),
    ] {
        crate::backup::budget(started, max_seconds)?;
        let receipt:Option<Value>=sqlx::query_scalar(&format!("SELECT pg_catalog.to_jsonb(r) FROM edda_commander.{table} r WHERE singleton AND state='verified'")).fetch_optional(&mut *db).await?;
        if let Some(receipt) = receipt {
            let saved:Value=sqlx::query_scalar("SELECT receipt FROM edda_commander.authority_transition WHERE operation_id=($1->'intent'->>'operation_id')::pg_catalog.uuid AND kind=$2").bind(&receipt).bind(kind).fetch_one(&mut *db).await?;
            ensure!(
                saved == receipt,
                "operational receipt differs from immutable authority history"
            );
        }
    }
    crate::backup::budget(started, max_seconds)?;
    Ok((count, format!("{:x}", hash.finalize())))
}
