//! Operator-only frozen selection. No source parsing, public mutation or HTTP.
use crate::read_policy;
use anyhow::{Context, Result, ensure};
use edda_domain::{CoarseInterest, PositionLy, SystemAddress, SystemObservation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Connection, PgConnection, Row};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanSphere {
    pub center: PositionLy,
    pub radius_ly: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenScanSelection {
    pub schema_version: u32,
    pub policy_version: String,
    pub policy_revision: i64,
    pub interest_revision: i64,
    pub interest: CoarseInterest,
    pub protected_radius_ly: f64,
    pub pins: Vec<SystemAddress>,
    pub demands: Vec<ScanSphere>,
}
impl FrozenScanSelection {
    pub fn validate(&self) -> Result<()> {
        self.interest.validate()?;
        ensure!(
            self.schema_version == 1
                && self.policy_revision > 0
                && self.interest_revision > 0
                && self.interest.confirmed_position.is_some(),
            "scan selection requires known frozen interest/revisions"
        );
        ensure!(
            !self.policy_version.is_empty()
                && self.policy_version.len() <= 128
                && self
                    .policy_version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
            "invalid scan policy version"
        );
        ensure!(
            self.pins.len() <= 4096
                && self.demands.len() <= 256
                && self.protected_radius_ly.is_finite()
                && (0.0..=1000.0).contains(&self.protected_radius_ly),
            "scan selection exceeds finite bounds"
        );
        for region in &self.demands {
            region.center.validate()?;
            ensure!(
                region.radius_ly.is_finite() && (0.0..=1000.0).contains(&region.radius_ly),
                "invalid frozen demand sphere"
            );
        }
        ensure!(
            serde_json::to_vec(self)?.len() <= 262144,
            "frozen scan selection exceeds private snapshot bound"
        );
        Ok(())
    }
    pub fn admits(&self, system: &SystemObservation) -> bool {
        if system
            .system_address
            .is_some_and(|id| self.pins.contains(&id))
        {
            return true;
        }
        let Some(point) = system.position_ly else {
            return false;
        };
        self.interest
            .confirmed_position
            .is_some_and(|center| point.distance_ly(center) <= self.protected_radius_ly)
            || self
                .demands
                .iter()
                .any(|sphere| point.distance_ly(sphere.center) <= sphere.radius_ly)
    }
}
pub async fn freeze_scan_selection(db: &mut PgConnection) -> Result<FrozenScanSelection> {
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await?;
    let (policy, policy_revision) = read_policy(&mut tx).await?;
    let row=sqlx::query("SELECT projection,revision,pending_generation IS NOT NULL AS pending FROM edda_cache.interest WHERE commander_id=$1").bind(policy.commander_id.as_str()).fetch_optional(&mut *tx).await?.context("confirmed interest unavailable for broad scan")?;
    ensure!(
        !row.get::<bool, _>("pending"),
        "interest generation reconciliation required before freezing scan"
    );
    let pins:Vec<String>=sqlx::query_scalar("SELECT s.system_address::text FROM edda_cache.pin p JOIN edda_catalog.system_catalog s ON s.id=p.system_id ORDER BY s.system_address LIMIT 4097").fetch_all(&mut *tx).await?;
    ensure!(
        pins.len() <= policy.max_pins as usize,
        "scan pin snapshot exceeds configured bound"
    );
    let demands:Vec<Value>=sqlx::query_scalar("SELECT request FROM edda_cache.demand WHERE state='active' AND expires_at>clock_timestamp() ORDER BY id LIMIT 257").fetch_all(&mut *tx).await?;
    ensure!(
        demands.len() <= 256,
        "scan demand snapshot exceeds configured bound"
    );
    let snapshot = FrozenScanSelection {
        schema_version: 1,
        policy_version: policy.version,
        policy_revision,
        interest_revision: row.get("revision"),
        interest: serde_json::from_value(row.get("projection"))?,
        protected_radius_ly: policy.protected_radius_ly,
        pins: pins.iter().map(|s| s.parse()).collect::<Result<_>>()?,
        demands: demands
            .into_iter()
            .map(|v| {
                Ok(ScanSphere {
                    center: serde_json::from_value(v["center"].clone())?,
                    radius_ly: v["radius_ly"]
                        .as_f64()
                        .context("invalid frozen demand radius")?,
                })
            })
            .collect::<Result<_>>()?,
    };
    snapshot.validate()?;
    tx.commit().await?;
    Ok(snapshot)
}
