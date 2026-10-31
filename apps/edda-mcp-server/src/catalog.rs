//! Bounded catalog read port. No migrations, importer or source-provider calls.
use anyhow::{Context, Result, ensure};
use edda_domain::PositionLy;
use serde_json::{Value, json};
use sqlx::{
    Connection, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) use crate::catalog_args::*;
#[derive(Clone)]
pub struct Catalog {
    pool: PgPool,
}
impl Catalog {
    /// Fixed bounded dependency probe; never imports, scans or admits demand.
    pub async fn ready(&self) -> Result<()> {
        tokio::time::timeout(Duration::from_millis(750), async {
            let mut db = self
                .pool
                .acquire()
                .await
                .context("catalog reader unavailable")?;
            let mut tx = db.begin().await?;
            sqlx::query("SET TRANSACTION READ ONLY")
                .execute(&mut *tx)
                .await?;
            sqlx::query("SET LOCAL statement_timeout='250ms'")
                .execute(&mut *tx)
                .await?;
            sqlx::query("SET LOCAL lock_timeout='100ms'")
                .execute(&mut *tx)
                .await?;
            let generation: Option<i64> = sqlx::query_scalar(
                "SELECT generation FROM edda_catalog.catalog_state WHERE singleton",
            )
            .fetch_optional(&mut *tx)
            .await?;
            ensure!(
                generation.is_some_and(|generation| generation >= 0),
                "catalog readiness state unavailable"
            );
            tx.commit().await?;
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("catalog readiness deadline exceeded")?
    }
    pub async fn resolve_center(
        &self,
        selector: &edda_search::PublicCenterSelector,
    ) -> Result<edda_search::PublicCenterResolution> {
        selector.validate()?;
        let lookup_selector = match selector {
            edda_search::PublicCenterSelector::SystemAddress { system_address } => {
                edda_catalog::read::SystemSelector::Address {
                    system_address: *system_address,
                }
            }
            edda_search::PublicCenterSelector::SystemName { name } => {
                edda_catalog::read::SystemSelector::Name { name: name.clone() }
            }
        };
        let mut db = self
            .pool
            .acquire()
            .await
            .context("catalog reader unavailable")?;
        let lookup = edda_catalog::read::resolve_system(
            &mut db,
            &lookup_selector,
            edda_search::MAX_CENTER_ALTERNATIVES,
        )
        .await
        .context("public center lookup failed")?;
        edda_search::resolve_public_center(selector, &lookup)
    }
    pub async fn system(&self, args: &LookupArgs) -> Result<Value> {
        let selector = args.selector()?;
        let mut db = self
            .pool
            .acquire()
            .await
            .context("catalog reader unavailable")?;
        edda_catalog::read::read_system(&mut db, &selector, args.limit).await
    }
    pub async fn body(&self, args: &BodyArgs) -> Result<Value> {
        let selector = edda_catalog::read::SystemSelector::Address {
            system_address: args.system_address.parse()?,
        };
        let mut db = self
            .pool
            .acquire()
            .await
            .context("catalog reader unavailable")?;
        edda_catalog::read::read_body(
            &mut db,
            &selector,
            edda_domain::GameBodyId(args.game_body_id),
        )
        .await
    }
    pub async fn coverage(&self, args: &CoverageArgs) -> Result<Value> {
        let address = args.system_address.parse()?;
        let mut db = self
            .pool
            .acquire()
            .await
            .context("catalog reader unavailable")?;
        edda_catalog::coverage_for_system(&mut db, address, args.limit).await
    }
    pub fn new(database: &str, user: &str) -> Result<Self> {
        ensure!(
            !database.is_empty() && !["postgres", "template0", "template1"].contains(&database),
            "use a dedicated Edda catalog database"
        );
        ensure!(!user.is_empty(), "catalog reader user is required");
        let options = PgConnectOptions::new()
            .database(database)
            .username(user)
            .application_name("edda-mcp-catalog")
            .options([
                ("default_transaction_read_only", "on"),
                ("statement_timeout", "5000"),
                ("search_path", "pg_catalog,public"),
            ]);
        let pool = PgPoolOptions::new().max_connections(2)
            .acquire_timeout(Duration::from_secs(3))
            .after_connect(|connection, _| Box::pin(async move {
                // READ ONLY does not constrain later SET ROLE capabilities.
                // Audit every reachable identity under pinned metadata scope.
                edda_catalog::reader_scope::verify_public_reader(connection).await
                    .map_err(|_|sqlx::Error::Protocol("catalog requires a restricted read-only role; unsafe reachable capabilities refused".into()))?;
                Ok(())
            })).connect_lazy_with(options);
        Ok(Self { pool })
    }

    pub async fn search(
        &self,
        args: &SearchArgs,
        center: PositionLy,
        metadata: Value,
    ) -> Result<Value> {
        self.search_at_generation(args, center, metadata, None)
            .await
    }
    pub async fn search_at_generation(
        &self,
        args: &SearchArgs,
        center: PositionLy,
        metadata: Value,
        center_generation: Option<i64>,
    ) -> Result<Value> {
        let mut db = self
            .pool
            .acquire()
            .await
            .context("catalog reader unavailable; check database and restricted query role")?;
        let mut query =
            edda_search::MaterialQuery::new(center, args.radius_ly, &args.material, args.limit);
        query.filters = args.filters();
        query.cursor = args.cursor.clone();
        query.resolved_center_generation = center_generation;
        let page = edda_search::search_material_page(&mut db, &query, false)
            .await
            .map_err(|error| {
                if let Some(error) = error.downcast_ref::<edda_search::QueryError>() {
                    anyhow::anyhow!(*error)
                } else {
                    anyhow::anyhow!("catalog search failed")
                }
            })?;
        let mut result = serde_json::to_value(page)?;
        result["center_context"] = metadata;
        result["query_executed"] = json!(true);
        Ok(result)
    }
}

pub fn confirmed_center(value: &Value) -> Result<(PositionLy, Value)> {
    let location = value
        .get("confirmed_location")
        .filter(|v| v.is_object())
        .context(
            "center_unavailable: no confirmed commander location; no target or default substituted",
        )?;
    let p = location
        .get("star_pos_ly")
        .and_then(Value::as_array)
        .filter(|p| p.len() == 3)
        .context("center_unavailable: confirmed coordinates missing")?;
    let center = PositionLy {
        x: p[0].as_f64().context("invalid x")?,
        y: p[1].as_f64().context("invalid y")?,
        z: p[2].as_f64().context("invalid z")?,
    }
    .validate()?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let observed = location.get("observed_at").and_then(Value::as_str);
    let source = observed
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .and_then(|d| u64::try_from(d.timestamp()).ok());
    let receipt = location.get("received_at_unix").and_then(Value::as_u64);
    let age = |at: Option<u64>| match at {
        Some(at) if at <= now => (Some(now - at), "known"),
        Some(_) => (None, "future_timestamp"),
        None => (None, "unknown"),
    };
    let (source_age, source_status) = age(source);
    let (receipt_age, receipt_status) = age(receipt);
    Ok((
        center,
        json!({"kind":"commander_api", "system_name":location.get("system_name"), "system_address":location.get("system_address"), "observed_at":observed, "source_age_seconds":source_age, "source_age_status":source_status, "received_at_unix":receipt, "receipt_age_seconds":receipt_age, "receipt_age_status":receipt_status, "location_sequence":location.get("sequence"), "transport_gap":value.get("transport_gap"), "policy":"last confirmed position accepted regardless of age; no live collector update required"}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_confirmed_location_never_uses_target() {
        assert!(
            confirmed_center(&json!({"confirmed_location":null,"target":{"star_pos_ly":[0,0,0]}}))
                .is_err()
        );
    }
    #[test]
    fn source_age_is_preserved_separately_from_receipt() {
        let (_, metadata) = confirmed_center(&json!({"confirmed_location":{"star_pos_ly":[1,-2,3],"observed_at":"2001-01-01T00:00:00Z","received_at_unix":1,"sequence":40}})).unwrap();
        assert_eq!(metadata["observed_at"], "2001-01-01T00:00:00Z");
        assert_eq!(metadata["source_age_status"], "known");
        assert_ne!(
            metadata["source_age_seconds"],
            metadata["receipt_age_seconds"]
        );
    }
}
