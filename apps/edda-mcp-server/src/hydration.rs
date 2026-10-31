//! Optional post-query intent. Its short deadline never discards a usable result.
use edda_cache_client::{DemandClient, DemandReceipt, DemandStatus, request_for};
use serde_json::Value;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct Hydration {
    pub client: DemandClient,
    pub namespace: String,
}
impl Hydration {
    async fn submit(&self, value: &Value) -> DemandReceipt {
        let request = (|| {
            let suggestion = serde_json::from_value(value["hydration_suggestion"].clone())?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            request_for(suggestion, &self.namespace, now)
        })();
        match request {
            Ok(request) => {
                tokio::time::timeout(Duration::from_secs(1), self.client.submit(&request))
                    .await
                    .unwrap_or_else(|_| DemandReceipt::unavailable())
            }
            Err(_) => DemandReceipt::rejected("unavailable", "invalid_hydration_suggestion"),
        }
    }
}
pub async fn finish(mut value: Value, enabled: bool, service: Option<&Hydration>) -> Value {
    let receipt = if !enabled {
        DemandReceipt::rejected("unavailable", "not_requested")
    } else if value["query_executed"] == false {
        DemandReceipt::rejected("unavailable", "center_unresolved")
    } else if let Some(service) = service {
        service.submit(&value).await
    } else {
        DemandReceipt::rejected("unavailable", "controller_not_configured")
    };
    // The result/coverage was fixed before admission; intent is not data availability.
    value["hydration"] = serde_json::to_value(receipt).expect("wire receipt serialization");
    value
}

pub async fn status(
    mut coverage: Value,
    demand_id: Option<&str>,
    service: Option<&Hydration>,
    deadline: tokio::time::Instant,
) -> Value {
    if let Some(id) = demand_id {
        let status = match service {
            Some(service) => {
                let now = tokio::time::Instant::now();
                let deadline = deadline.min(now + Duration::from_secs(1));
                if deadline <= now {
                    DemandStatus::unavailable("demand_store_unavailable")
                } else {
                    tokio::time::timeout_at(deadline, service.client.status(id))
                        .await
                        .unwrap_or_else(|_| DemandStatus::unavailable("demand_store_unavailable"))
                }
            }
            None => DemandStatus::unavailable("controller_not_configured"),
        };
        // A receipt can span multiple systems; it never upgrades this system's coverage.
        coverage["demand_status"] = serde_json::to_value(status).expect("status serialization");
    }
    coverage
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn expired_or_spent_status_budget_preserves_coverage_without_an_outer_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Hydration {
            client: DemandClient::new(
                &format!("http://{}", listener.local_addr().unwrap()),
                "synthetic-status-deadline-credential".into(),
                true,
            )
            .unwrap(),
            namespace: "synthetic".into(),
        };
        let coverage = json!({"catalog_generation":7,"status":"partial","source_tiers":[{"tier":"body_materials","status":"evicted"}]});
        let id = uuid::Uuid::new_v4().to_string();
        let expired = status(
            coverage.clone(),
            Some(&id),
            Some(&service),
            tokio::time::Instant::now() - Duration::from_secs(1),
        )
        .await;
        assert_eq!(expired["demand_status"]["status"], "unavailable");
        let mut unchanged = expired;
        unchanged.as_object_mut().unwrap().remove("demand_status");
        assert_eq!(unchanged, coverage);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err(),
            "expired budget still started HTTP work"
        );
        let spent = status(
            coverage.clone(),
            Some(&id),
            Some(&service),
            tokio::time::Instant::now() + Duration::from_millis(50),
        )
        .await;
        assert_eq!(spent["demand_status"]["status"], "unavailable");
        let mut unchanged = spent;
        unchanged.as_object_mut().unwrap().remove("demand_status");
        assert_eq!(unchanged, coverage);
    }
}
