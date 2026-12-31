//! Asks the cache controller for more detail about an area, over HTTP.
//!
//! The material catalog of Eddington does not hold the bodies and materials of every system. The
//! cache controller (`edd-cache`) decides which systems get such details and which keep them. A
//! program that would like details for an area sends the controller a demand. This crate has the
//! messages for that and the clients that send them. It has no access to a database.
//!
//! # Terms
//!
//! - A **demand** asks for details about the systems in a sphere. It lasts for a limited time
//!   that the controller's policy sets.
//! - The **tier** ([`DetailTier`]) says how much detail is wanted.
//! - The **receipt** ([`DemandReceipt`]) is the controller's answer to a demand.
//! - The **idempotency key** is a text that the sender chooses for one request. If the same
//!   request arrives again with the same key, the controller does not take it on twice.
//! - The **interest** ([`CoarseInterest`](edd_domain::CoarseInterest)) says roughly where a
//!   commander is. The controller protects and fills the area around that place.
//!
//! # Asking for details
//!
//! 1. Make a [`DemandRequest`]. A search for materials returns a [`HydrationSuggestion`], and
//!    [`request_for`] turns it into a request.
//! 2. Send it with [`DemandClient::submit`]. The call always gives a receipt. If the controller
//!    cannot be reached, the receipt has the status [`ReceiptStatus::Unavailable`], so that a
//!    search result stays useful without the controller.
//! 3. Keep the [`demand_id`](DemandReceipt::demand_id) and ask [`DemandClient::status`] how far
//!    the work is. The controller checks its demands every few seconds, so asking more often does
//!    not help. Asking does not make the demand last longer.
//! 4. When the [`phase`](DemandStatus::phase) is [`DemandPhase::Processed`], the work is done.
//!    Repeat the search then. The new details do not come back through this crate.
//! 5. Stop asking when the [`state`](DemandStatus::state) is [`DemandState::Expired`]. The work may
//!    never be done, because somebody has to provide the data for it first.
//!
//! A demand that has ended is not renewed. Send a new request with a new key if the details are
//! still wanted.
//!
//! ```
//! use edd_cache_client::request_for;
//! use edd_domain::{DetailTier, HydrationSuggestion, PositionLy};
//!
//! let suggestion = || HydrationSuggestion {
//!     center: PositionLy { x: 0.0, y: 0.0, z: 0.0 },
//!     radius_ly: 25.0,
//!     tier: DetailTier::BodyMaterials,
//!     query_fingerprint: "0123456789abcdef".repeat(4),
//! };
//!
//! // Within one minute the same suggestion gets the same key.
//! let first = request_for(suggestion(), "example-client", 1_200)?;
//! let again = request_for(suggestion(), "example-client", 1_259)?;
//! let later = request_for(suggestion(), "example-client", 1_260)?;
//! assert_eq!(first.idempotency_key, again.idempotency_key);
//! assert_ne!(first.idempotency_key, later.idempotency_key);
//!
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! Sending it and asking for the progress:
//!
//! ```no_run
//! use edd_cache_client::{DemandClient, DemandPhase, DemandRequest};
//!
//! # async fn example(request: DemandRequest, token: String) -> anyhow::Result<()> {
//! let client = DemandClient::new("https://controller.example.test", token, false)?;
//! let receipt = client.submit(&request).await;
//! if let Some(id) = &receipt.demand_id {
//!     let progress = client.status(id).await;
//!     if progress.phase == Some(DemandPhase::Processed) {
//!         println!("the work is done, repeat the search");
//!     }
//! } else {
//!     println!("the demand was not taken on: {}", receipt.reason);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Reading the interest
//!
//! The controller itself uses [`InterestClient`] to read a commander's interest from the API
//! server (`edd-ingest-api`). It has its own token. Unlike the demand client it returns errors.
use anyhow::{Context, Result, ensure};
use edd_domain::{DetailTier, HydrationSuggestion, PositionLy};
use serde::{Deserialize, Serialize};
use std::time::Duration;
mod state;
mod status;
mod token;
pub use state::{Availability, DemandPhase, DemandState, ReceiptStatus};
pub use status::DemandStatus;
use token::Token;

/// Asks for details about the systems in a sphere.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemandRequest {
	/// The middle of the area.
	pub center: PositionLy,
	/// The radius of the area in light-years, from 0 to 1000. The controller's policy can set a
	/// lower limit.
	pub radius_ly: f64,
	/// How much detail is wanted.
	pub tier: DetailTier,
	/// Identifies the search that the request comes from: a SHA-256 digest in 64 hex digits.
	pub query_fingerprint: String,
	/// Marks repeated sending of the same request.
	///
	/// It has 16 to 128 ASCII letters, digits and characters of `-_.:`. Use a new key for a new
	/// request. If a key is used again with other values, the controller refuses the request.
	pub idempotency_key: String,
}
impl DemandRequest {
	/// Checks the area, the fingerprint and the idempotency key against their bounds.
	///
	/// # Errors
	/// Returns an error if the demand scope, idempotency key, or fingerprint is invalid.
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
/// What the controller did with a [`DemandRequest`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DemandReceipt {
	/// Whether the demand was taken on.
	pub status: ReceiptStatus,
	/// The demand to ask [`DemandClient::status`] about: a UUID.
	///
	/// It is set if the demand was accepted or an earlier demand covers it.
	pub demand_id: Option<String>,
	/// When the demand ends, by the clock of the controller's database.
	///
	/// It is set together with [`demand_id`](Self::demand_id). It is meant for people to read. A
	/// program can read the time from [`DemandStatus::expires_at`], which has a fixed format.
	pub expires_at: Option<String>,
	/// A short code for programs that explains the status.
	///
	/// These call for different reactions:
	///
	/// - `principal_rate_cap`: too many requests in a minute. Try again after a minute.
	/// - `scope_cooldown`: a demand for the same request ended a short time ago. Wait before you
	///   repeat it. The policy says how long, at most an hour.
	/// - `intent_expired`: the key belongs to a demand that has ended. Use a new key.
	/// - `idempotency_conflict`: the key belongs to a different request. This is a mistake of the
	///   sender, because each new request needs a new key.
	///
	/// Other codes are for example `bounded_intent_admitted`, `contained_scope`, `radius_cap` and
	/// `demand_store_unavailable`. There can be new ones, so go by the [`status`](Self::status) if
	/// you do not know a code.
	pub reason: String,
	/// How far the work for the demand is, or `None` if no demand covers the request.
	pub phase: Option<DemandPhase>,
	/// The number of systems that the demand covers, at most 64.
	///
	/// If the controller knows no system in the area yet, it is the number for which it reserves
	/// room.
	pub admitted_systems: u32,
}
impl DemandReceipt {
	/// Checks that the fields fit the status of the receipt and stay within their bounds.
	///
	/// # Errors
	/// Returns an error if the receipt status and fields are inconsistent or exceed their
	/// bounds.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			!self.reason.is_empty()
				&& self.reason.len() <= 128
				&& self
					.reason
					.bytes()
					.all(|v| v.is_ascii_alphanumeric() || b"_.-".contains(&v)),
			"invalid bounded receipt reason"
		);
		ensure!(self.admitted_systems <= 64, "invalid receipt scope");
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
			!matches!(
				self.status,
				ReceiptStatus::Accepted | ReceiptStatus::Coalesced
			) || (self.demand_id.is_some() && self.expires_at.is_some()),
			"accepted receipt lacks identity/expiry"
		);
		Ok(())
	}
	/// The receipt for a request that the controller did not decide about.
	///
	/// [`DemandClient::submit`] returns it by itself. This function is for a program that gives up
	/// waiting earlier.
	#[must_use]
	pub fn unavailable() -> Self {
		Self::refused(Refusal::Unavailable, "demand_store_unavailable")
	}
	/// A receipt for a demand that was not taken on. `reason` is a short code.
	///
	/// The controller makes receipts with it, and so does a program that does not ask the
	/// controller at all.
	#[must_use]
	pub fn refused(refusal: Refusal, reason: &str) -> Self {
		Self {
			status: refusal.status(),
			demand_id: None,
			expires_at: None,
			reason: reason.into(),
			phase: None,
			admitted_systems: 0,
		}
	}
}

/// Why a demand was not taken on, for [`DemandReceipt::refused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
	/// The policy has no room for it, or it contradicts an earlier demand.
	Budget,
	/// The caller asked too often, or repeated a request too soon after its demand ended.
	RateLimited,
	/// There is no decision: the controller did not answer or could not decide, or was not asked.
	Unavailable,
}
impl Refusal {
	fn status(self) -> ReceiptStatus {
		match self {
			Self::Budget => ReceiptStatus::RejectedBudget,
			Self::RateLimited => ReceiptStatus::RateLimited,
			Self::Unavailable => ReceiptStatus::Unavailable,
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
/// Sends demands to the cache controller and reads their progress.
///
/// Each call has 2 seconds, is not repeated and does not follow redirects. A clone uses the same
/// connections.
#[derive(Clone, Debug)]
pub struct DemandClient {
	client: reqwest::Client,
	endpoint: reqwest::Url,
	token: Token,
}
impl DemandClient {
	/// Creates a client for the controller at a base URL.
	///
	/// The URL must use HTTPS and have no user name, password, query or fragment. With
	/// `allow_loopback_http` it can also use HTTP to this computer, which is meant for tests. The
	/// token has 24 to 4096 bytes. The controller uses it to tell who is asking.
	///
	/// # Errors
	/// Returns an error for an invalid service URL or bearer token, or if client construction
	/// fails.
	pub fn new(base: &str, token: String, allow_loopback_http: bool) -> Result<Self> {
		Self::with_routing(base, token, allow_loopback_http, false)
	}
	/// Creates a client like [`new`](Self::new) that ignores the proxy settings of the environment.
	///
	/// The token then goes straight to the given address.
	///
	/// # Errors
	/// Returns an error for an invalid service URL or bearer token, or if direct client
	/// construction fails.
	pub fn new_direct(base: &str, token: String, allow_loopback_http: bool) -> Result<Self> {
		Self::with_routing(base, token, allow_loopback_http, true)
	}
	fn with_routing(
		base: &str,
		token: String,
		allow_loopback_http: bool,
		direct: bool,
	) -> Result<Self> {
		let token = Token::new(token, "invalid demand credential")?;
		Ok(Self {
			client: routed_client(direct)?,
			endpoint: endpoint(base, "/internal/v1/hydration-demands", allow_loopback_http)?,
			token,
		})
	}
	/// Sends a demand and returns the controller's receipt.
	///
	/// If anything goes wrong, the receipt has the status [`ReceiptStatus::Unavailable`]. This
	/// includes an invalid request, a refused token, a timeout and an answer that cannot be read. The
	/// controller may have taken the demand on in spite of a lost answer. It is safe to send the same
	/// request again with the same key.
	pub async fn submit(&self, request: &DemandRequest) -> DemandReceipt {
		async {
			request.validate()?;
			let response = self
				.client
				.post(self.endpoint.clone())
				.bearer_auth(self.token.expose_secret())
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

	/// Reads the progress of a demand that this client's token has made.
	///
	/// The call does not change the demand or make it last longer. If anything goes wrong, the
	/// result has the status [`Availability::Unavailable`].
	pub async fn status(&self, demand_id: &str) -> DemandStatus {
		async {
			let id = uuid::Uuid::parse_str(demand_id)?;
			let mut endpoint = self.endpoint.clone();
			endpoint
				.path_segments_mut()
				.map_err(|()| anyhow::anyhow!("invalid status endpoint"))?
				.push(&id.to_string());
			let response = self
				.client
				.get(endpoint)
				.bearer_auth(self.token.expose_secret())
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
/// Reads from the API server roughly where a commander is, for the cache controller.
#[derive(Debug)]
pub struct InterestClient {
	client: reqwest::Client,
	endpoint: reqwest::Url,
	token: Token,
}
impl InterestClient {
	/// Creates a client for the interest service at a base URL.
	///
	/// The rules for the URL and the token are those of [`DemandClient::new`]. The token is a
	/// different one, which only gives access to the interest.
	///
	/// # Errors
	/// Returns an error for an invalid service URL, a malformed bearer token, or a client
	/// setup failure.
	pub fn new(base: &str, token: String, allow_loopback_http: bool) -> Result<Self> {
		let token = Token::new(token, "invalid interest credential")?;
		Ok(Self {
			client: client()?,
			endpoint: endpoint(base, "/internal/v1/commander-interest", allow_loopback_http)?,
			token,
		})
	}
	/// Fetches the current interest of the commander that the token belongs to.
	///
	/// # Errors
	/// Returns an error if the request fails, the response is unsuccessful or oversized, or
	/// the reported interest is invalid.
	pub async fn read(&self) -> Result<edd_domain::CoarseInterest> {
		let response = self
			.client
			.get(self.endpoint.clone())
			.bearer_auth(self.token.expose_secret())
			.send()
			.await
			.map_err(reqwest::Error::without_url)
			.context("interest service unavailable")?;
		let value: edd_domain::CoarseInterest =
			serde_json::from_value(bounded_json(response).await?)?;
		value.validate()?;
		Ok(value)
	}
}

/// Checks that a namespace for [`request_for`] has 1 to 128 allowed characters.
///
/// Allowed are ASCII letters, digits and the characters `-_.:`. A namespace gives no rights: the
/// controller knows the caller by the token.
///
/// # Errors
/// Returns an error if the namespace has an invalid length or contains disallowed
/// characters.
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
/// Turns a suggestion into a demand request.
///
/// The idempotency key is made from the namespace, the fingerprint of the suggestion and the
/// minute of `now_unix`, which is a time in seconds since 1970. Repeated searches within one
/// minute thus lead to one demand. The namespace keeps the keys of several senders apart that
/// use the same token.
///
/// # Errors
/// Returns an error if the namespace or generated demand request is invalid.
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
