//! Signed webhook requests to public HTTPS callbacks only.
use super::invalid;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use reqwest::{
	Url,
	dns::{Addrs, Name, Resolve, Resolving},
};
use sha2::Sha256;
use std::{
	net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
	pin::Pin,
	sync::Arc,
	time::Duration,
};

const MAX_REPLY_BYTES: usize = 65536;

/// The receiving end of one subscription. Its secrets are never logged.
#[derive(Clone)]
pub(super) struct Target {
	pub(super) id: String,
	pub(super) url: String,
	pub(super) secret: String,
	/// The previous secret while a rotation is in progress.
	pub(super) old_secret: Option<String>,
}

pub(super) struct Message {
	pub(super) target: Target,
	pub(super) event_id: String,
	pub(super) body: Vec<u8>,
}

pub(super) struct Reply {
	pub(super) status: u16,
	pub(super) body: Vec<u8>,
}

pub(super) type Sending = Pin<Box<dyn Future<Output = Result<Reply>> + Send>>;
pub(super) type Sender = Box<dyn Fn(Message) -> Sending + Send + Sync>;

#[derive(Debug, thiserror::Error)]
#[error("callback address is not public")]
pub(super) struct UnsafeAddress;

pub(super) fn signing_key(secret: &str) -> Result<Vec<u8>> {
	let encoded = secret
		.strip_prefix("whsec_")
		.ok_or_else(|| invalid("Expected a whsec_ signing secret"))?;
	let key = STANDARD
		.decode(encoded)
		.map_err(|_withheld| invalid("Invalid signing secret"))?;
	ensure!(
		(24..=64).contains(&key.len()),
		invalid("Signing key must contain 24–64 bytes")
	);
	Ok(key)
}

/// Standard Webhooks signatures, one for each secret that is still valid.
pub(super) fn signatures(
	target: &Target,
	event_id: &str,
	stamp: &str,
	body: &[u8],
) -> Result<String> {
	let mut all = Vec::new();
	for secret in std::iter::once(&target.secret).chain(&target.old_secret) {
		let mut mac = Hmac::<Sha256>::new_from_slice(&signing_key(secret)?)?;
		mac.update(format!("{event_id}.{stamp}.").as_bytes());
		mac.update(body);
		all.push(format!(
			"v1,{}",
			STANDARD.encode(mac.finalize().into_bytes())
		));
	}
	Ok(all.join(" "))
}

pub(super) fn callback(url: &str) -> Result<Url> {
	let refused = || invalid("Callback must be a public HTTPS URL on port 443");
	ensure!(
		url.len() <= 4096 && url.bytes().all(|byte| byte.is_ascii_graphic()),
		refused()
	);
	let target = Url::parse(url).map_err(|_withheld| refused())?;
	// `port` is None for the scheme's default.
	ensure!(
		target.scheme() == "https"
			&& target.port().is_none()
			&& target.username().is_empty()
			&& target.password().is_none()
			&& target.fragment().is_none(),
		refused()
	);
	// The resolver below never sees a literal address.
	let host = target.host_str().ok_or_else(refused)?;
	if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
		ensure!(public(ip), refused());
	}
	Ok(target)
}

pub(super) fn public(ip: IpAddr) -> bool {
	match ip {
		IpAddr::V4(ip) => public_v4(ip),
		IpAddr::V6(ip) => public_v6(ip),
	}
}

fn public_v4(ip: Ipv4Addr) -> bool {
	let [a, b, c, _] = ip.octets();
	!(ip.is_private()
		|| ip.is_loopback()
		|| ip.is_link_local()
		|| ip.is_documentation()
		|| a == 0
		|| a >= 224
		|| (a == 100 && (64..128).contains(&b))
		|| (a == 192 && b == 0 && c == 0)
		|| (a == 192 && b == 88 && c == 99)
		|| (a == 198 && (18..20).contains(&b)))
}

fn public_v6(ip: Ipv6Addr) -> bool {
	if let Some(ip) = ip.to_ipv4_mapped() {
		return public_v4(ip);
	}
	let segments = ip.segments();
	// NAT64 networks resolve IPv4-only hosts into this prefix.
	if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
		let [.., a, b, c, d] = ip.octets();
		return public_v4(Ipv4Addr::new(a, b, c, d));
	}
	(0x2000..0x4000).contains(&segments[0])
		&& !(segments[0] == 0x2001 && (segments[1] < 0x200 || segments[1] == 0xdb8))
		&& segments[0] != 0x2002
		&& !(segments[0] == 0x3fff && segments[1] < 0x1000)
}

/// Refuse a name when any of its answers is not public.
pub(super) fn all_public(addresses: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, UnsafeAddress> {
	if addresses.is_empty() || addresses.iter().any(|address| !public(address.ip())) {
		return Err(UnsafeAddress);
	}
	Ok(addresses)
}

struct PublicResolver;

impl Resolve for PublicResolver {
	fn resolve(&self, name: Name) -> Resolving {
		Box::pin(async move {
			let found = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
			// reqwest connects only to these addresses, so a second lookup
			// cannot replace a checked answer.
			let addresses: Addrs = Box::new(all_public(found)?.into_iter());
			Ok(addresses)
		})
	}
}

/// Post without a proxy or redirects.
pub(super) fn sender() -> Result<Sender> {
	let http = reqwest::Client::builder()
		.no_proxy()
		.redirect(reqwest::redirect::Policy::none())
		.dns_resolver(Arc::new(PublicResolver))
		.timeout(Duration::from_secs(10))
		.build()?;
	Ok(Box::new(move |message| {
		let http = http.clone();
		Box::pin(post(http, message))
	}))
}

async fn post(http: reqwest::Client, message: Message) -> Result<Reply> {
	let Message {
		target,
		event_id,
		body,
	} = message;
	let stamp = super::unix_now().trunc().to_string();
	let signature = signatures(&target, &event_id, &stamp, &body)?;
	let mut response = http
		.post(callback(&target.url)?)
		.header("Content-Type", "application/json")
		.header("webhook-id", event_id)
		.header("webhook-timestamp", stamp)
		.header("webhook-signature", signature)
		.header("X-MCP-Subscription-Id", target.id)
		.body(body)
		.send()
		.await
		// The URL can hold a private callback token.
		.map_err(reqwest::Error::without_url)
		.context("callback request failed")?;
	let status = response.status().as_u16();
	let mut body = Vec::new();
	while let Some(chunk) = response
		.chunk()
		.await
		.map_err(reqwest::Error::without_url)?
	{
		ensure!(
			body.len() + chunk.len() <= MAX_REPLY_BYTES,
			"callback response exceeds limit"
		);
		body.extend_from_slice(&chunk);
	}
	Ok(Reply { status, body })
}
