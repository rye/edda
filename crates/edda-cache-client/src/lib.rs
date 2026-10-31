//! Narrow authenticated cache admission client and wire DTOs. No SQL or source adapters.
use anyhow::{Context, Result, ensure};
use edda_domain::{DetailTier, HydrationSuggestion, PositionLy};
use serde::{Deserialize, Serialize};
use std::time::Duration;
mod status;
pub use status::DemandStatus;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemandRequest {
    pub center: PositionLy,
    pub radius_ly: f64,
    pub tier: DetailTier,
    pub query_fingerprint: String,
    pub idempotency_key: String,
}
impl DemandRequest {
    pub fn validate(&self) -> Result<()> {
        self.center.validate()?;
        ensure!(
            self.radius_ly.is_finite() && (0.0..=1000.0).contains(&self.radius_ly),
            "invalid demand radius"
        );
        ensure!(
            self.query_fingerprint.len() == 64
                && self
                    .query_fingerprint
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit()),
            "invalid query fingerprint"
        );
        ensure!(
            (16..=128).contains(&self.idempotency_key.len())
                && self
                    .idempotency_key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
            "invalid idempotency key"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DemandReceipt {
    pub status: String,
    pub demand_id: Option<String>,
    pub expires_at: Option<String>,
    pub reason: String,
    pub phase: Option<String>,
    pub admitted_systems: u32,
}
impl DemandReceipt {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [
                "accepted",
                "coalesced",
                "rate_limited",
                "rejected_budget",
                "unavailable"
            ]
            .contains(&self.status.as_str()),
            "unknown demand receipt status"
        );
        ensure!(
            !self.reason.is_empty()
                && self.reason.len() <= 128
                && self
                    .reason
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b"_.-".contains(&v)),
            "invalid bounded receipt reason"
        );
        ensure!(
            self.admitted_systems <= 64
                && self.phase.as_deref().is_none_or(|p| [
                    "queued",
                    "waiting_for_source",
                    "processed",
                    "retained",
                    "budget_deferred"
                ]
                .contains(&p)),
            "invalid receipt phase/scope"
        );
        if let Some(id) = &self.demand_id {
            uuid::Uuid::parse_str(id)?;
        }
        if let Some(t) = &self.expires_at {
            ensure!(
                !t.is_empty() && t.len() <= 64 && !t.chars().any(char::is_control),
                "invalid bounded receipt expiry"
            );
        }
        ensure!(
            !matches!(self.status.as_str(), "accepted" | "coalesced")
                || (self.demand_id.is_some() && self.expires_at.is_some()),
            "accepted receipt lacks identity/expiry"
        );
        Ok(())
    }
    pub fn unavailable() -> Self {
        Self {
            status: "unavailable".into(),
            demand_id: None,
            expires_at: None,
            reason: "demand_store_unavailable".into(),
            phase: None,
            admitted_systems: 0,
        }
    }
    pub fn rejected(status: &str, reason: &str) -> Self {
        Self {
            status: status.into(),
            demand_id: None,
            expires_at: None,
            reason: reason.into(),
            phase: None,
            admitted_systems: 0,
        }
    }
}

fn endpoint(base: &str, path: &str, allow_loopback_http: bool) -> Result<reqwest::Url> {
    let value = reqwest::Url::parse(base)?;
    ensure!(
        value.username().is_empty()
            && value.password().is_none()
            && value.query().is_none()
            && value.fragment().is_none(),
        "service URL must exclude credentials/query/fragment"
    );
    let loopback = value.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|v| v.is_loopback())
    });
    ensure!(
        value.scheme() == "https" || (allow_loopback_http && loopback && value.scheme() == "http"),
        "service requires HTTPS; explicit local testing permits loopback HTTP"
    );
    Ok(value.join(path)?)
}
fn client() -> Result<reqwest::Client> {
    routed_client(false)
}
fn routed_client(direct: bool) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none());
    if direct {
        builder = builder.no_proxy();
    }
    Ok(builder.build()?)
}
async fn bounded_json(mut response: reqwest::Response) -> Result<serde_json::Value> {
    ensure!(response.status().is_success(), "service request rejected");
    let mut bytes = vec![];
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= 16384,
            "service response exceeds limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
#[derive(Clone)]
pub struct DemandClient {
    client: reqwest::Client,
    endpoint: reqwest::Url,
    token: String,
}
impl DemandClient {
    pub fn new(base: &str, token: String, allow_loopback_http: bool) -> Result<Self> {
        Self::with_routing(base, token, allow_loopback_http, false)
    }
    /// Fixed-endpoint service mode: ambient proxy configuration cannot reroute credentials.
    pub fn new_direct(base: &str, token: String, allow_loopback_http: bool) -> Result<Self> {
        Self::with_routing(base, token, allow_loopback_http, true)
    }
    fn with_routing(
        base: &str,
        token: String,
        allow_loopback_http: bool,
        direct: bool,
    ) -> Result<Self> {
        ensure!(
            (24..=4096).contains(&token.len()) && !token.chars().any(char::is_control),
            "invalid demand credential"
        );
        Ok(Self {
            client: routed_client(direct)?,
            endpoint: endpoint(base, "/internal/v1/hydration-demands", allow_loopback_http)?,
            token,
        })
    }
    /// A degraded admission service never discards an otherwise usable search.
    pub async fn submit(&self, request: &DemandRequest) -> DemandReceipt {
        async {
            request.validate()?;
            let response = self
                .client
                .post(self.endpoint.clone())
                .bearer_auth(&self.token)
                .json(request)
                .send()
                .await?;
            let receipt: DemandReceipt = serde_json::from_value(bounded_json(response).await?)
                .context("invalid demand receipt")?;
            receipt.validate()?;
            Ok(receipt)
        }
        .await
        .unwrap_or_else(|_: anyhow::Error| DemandReceipt::unavailable())
    }

    /// Read only the authenticated principal's receipt. Never admits/renews work.
    pub async fn status(&self, demand_id: &str) -> DemandStatus {
        async {
            let id = uuid::Uuid::parse_str(demand_id)?;
            let mut endpoint = self.endpoint.clone();
            endpoint
                .path_segments_mut()
                .map_err(|_| anyhow::anyhow!("invalid status endpoint"))?
                .push(&id.to_string());
            let response = self
                .client
                .get(endpoint)
                .bearer_auth(&self.token)
                .send()
                .await?;
            let status: DemandStatus = serde_json::from_value(bounded_json(response).await?)?;
            status.validate()?;
            ensure!(
                status
                    .demand_id
                    .as_deref()
                    .is_none_or(|value| uuid::Uuid::parse_str(value).ok() == Some(id)),
                "status belongs to a different receipt"
            );
            Ok(status)
        }
        .await
        .unwrap_or_else(|_: anyhow::Error| DemandStatus::unavailable("demand_store_unavailable"))
    }
}
pub struct InterestClient {
    client: reqwest::Client,
    endpoint: reqwest::Url,
    token: String,
}
impl InterestClient {
    pub fn new(base: &str, token: String, allow_loopback_http: bool) -> Result<Self> {
        ensure!(
            (24..=4096).contains(&token.len()) && !token.chars().any(char::is_control),
            "invalid interest credential"
        );
        Ok(Self {
            client: client()?,
            endpoint: endpoint(base, "/internal/v1/commander-interest", allow_loopback_http)?,
            token,
        })
    }
    pub async fn read(&self) -> Result<edda_domain::CoarseInterest> {
        let response = self
            .client
            .get(self.endpoint.clone())
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("interest service unavailable"))?;
        let value: edda_domain::CoarseInterest =
            serde_json::from_value(bounded_json(response).await?)?;
        value.validate()?;
        Ok(value)
    }
}

/// A minute-bounded retry key, namespaced by authenticated application configuration.
/// The namespace never grants scope: the controller maps its independent credential.
pub fn validate_namespace(namespace: &str) -> Result<()> {
    ensure!(
        !namespace.is_empty()
            && namespace.len() <= 128
            && namespace
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
        "invalid configured demand namespace"
    );
    Ok(())
}
pub fn request_for(
    suggestion: HydrationSuggestion,
    namespace: &str,
    now_unix: u64,
) -> Result<DemandRequest> {
    use sha2::{Digest, Sha256};
    validate_namespace(namespace)?;
    let key = serde_json::to_vec(&(
        "mcp-demand-v1",
        namespace,
        &suggestion.query_fingerprint,
        now_unix / 60,
    ))?;
    let request = DemandRequest {
        center: suggestion.center,
        radius_ly: suggestion.radius_ly,
        tier: suggestion.tier,
        query_fingerprint: suggestion.query_fingerprint,
        idempotency_key: format!("mcp-v1:{:x}", Sha256::digest(key)),
    };
    request.validate()?;
    Ok(request)
}
