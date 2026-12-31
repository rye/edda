//! The WebAuthn side of one sign-in domain.
use crate::{
	config::{Config, sign_in_origin},
	failure::Failure,
};
use anyhow::{Context, Result};
use axum::http::{HeaderMap, HeaderValue, Method, header};
use serde_json::Value;
use url::Url;
use uuid::Uuid;
use webauthn_rs::prelude::{
	AuthenticationResult, CredentialID, DiscoverableAuthentication, Passkey, PasskeyAuthentication,
	PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential, Webauthn,
	WebauthnBuilder,
};
use webauthn_rs_proto::ResidentKeyRequirement;

pub(crate) struct RelyingParty {
	domain: String,
	origin: Url,
	webauthn: Webauthn,
}

/// The sign-in domain, and the earlier ones that people are moving from.
pub(crate) struct Sites {
	pub(crate) main: RelyingParty,
	pub(crate) earlier: Vec<RelyingParty>,
	/// Every domain whose passkeys count.
	pub(crate) domains: Vec<String>,
}

impl Sites {
	pub(crate) fn new(config: &Config) -> Result<Self> {
		let main = RelyingParty::new(&config.domain, config.sign_in_origin()?)?;
		let earlier = config
			.earlier
			.iter()
			.map(|site| {
				let origin = sign_in_origin(&site.domain, &site.origin)?;
				RelyingParty::new(&site.domain, origin)
			})
			.collect::<Result<Vec<_>>>()?;
		let mut sites = Self {
			main,
			earlier,
			domains: Vec::new(),
		};
		sites.domains = sites.all().map(|site| site.domain.clone()).collect();
		Ok(sites)
	}

	fn all(&self) -> impl Iterator<Item = &RelyingParty> {
		std::iter::once(&self.main).chain(&self.earlier)
	}

	/// The site that a request comes from, if it says so. A request that can change
	/// something or open a socket has to. Any other site is refused.
	pub(crate) fn asking(
		&self,
		method: &Method,
		headers: &HeaderMap,
	) -> Result<Option<&RelyingParty>, Failure> {
		let cross_site = headers
			.get_all("sec-fetch-site")
			.iter()
			.any(|site| site != "same-origin" && site != "same-site" && site != "none");
		if cross_site {
			return Err(Failure::WrongOrigin);
		}
		let mut origins = headers.get_all(header::ORIGIN).iter();
		let reads = (method == Method::GET || method == Method::HEAD)
			&& !headers.contains_key(header::UPGRADE);
		match (origins.next(), origins.next()) {
			(None, _) if reads => Ok(None),
			(Some(origin), None) => self
				.all()
				.find(|site| site.has_origin(origin))
				.map(Some)
				.ok_or(Failure::WrongOrigin),
			_ => Err(Failure::WrongOrigin),
		}
	}

	/// The site that a request to change something comes from.
	pub(crate) fn changing(&self, headers: &HeaderMap) -> Result<&RelyingParty, Failure> {
		self.asking(&Method::POST, headers)?
			.ok_or(Failure::WrongOrigin)
	}

	/// The site of a session, which can't outlive the settings.
	pub(crate) fn of(&self, domain: &str) -> Result<&RelyingParty, Failure> {
		self.all()
			.find(|site| site.domain == domain)
			.ok_or(Failure::SignedOut)
	}
}

/// Options for the browser, and what is needed to check its answer.
type Started<T> = Result<(Value, T), Failure>;

impl RelyingParty {
	pub(crate) fn new(domain: &str, origin: Url) -> Result<Self> {
		let webauthn = WebauthnBuilder::new(domain, &origin)
			.and_then(|builder| builder.rp_name("Eddington").build())
			.context("invalid sign-in domain")?;
		Ok(Self {
			domain: domain.to_owned(),
			origin,
			webauthn,
		})
	}

	pub(crate) fn domain(&self) -> &str {
		&self.domain
	}

	fn has_origin(&self, origin: &HeaderValue) -> bool {
		origin.as_bytes() == self.origin.origin().ascii_serialization().as_bytes()
	}

	pub(crate) fn origin(&self) -> &Url {
		&self.origin
	}

	pub(crate) fn start_registration(
		&self,
		account: Uuid,
		email: &str,
		name: &str,
		known: Vec<CredentialID>,
	) -> Started<PasskeyRegistration> {
		let (mut options, state) = self
			.webauthn
			.start_passkey_registration(account, email, name, Some(known))
			.map_err(internal)?;
		// Sign-in asks for no name, so the authenticator has to remember the account.
		if let Some(selection) = &mut options.public_key.authenticator_selection {
			selection.resident_key = Some(ResidentKeyRequirement::Required);
			selection.require_resident_key = true;
		}
		Ok((options_json(&options.public_key)?, state))
	}

	pub(crate) fn finish_registration(
		&self,
		credential: &RegisterPublicKeyCredential,
		state: &PasskeyRegistration,
	) -> Result<Passkey, Failure> {
		self.webauthn
			.finish_passkey_registration(credential, state)
			.map_err(refused)
	}

	pub(crate) fn start_sign_in(&self) -> Started<DiscoverableAuthentication> {
		let (options, state) = self
			.webauthn
			.start_discoverable_authentication()
			.map_err(internal)?;
		Ok((options_json(&options.public_key)?, state))
	}

	/// The account and passkey that an answer claims to be from. Nothing is proved yet.
	pub(crate) fn identify<'a>(
		&self,
		credential: &'a PublicKeyCredential,
	) -> Result<(Uuid, &'a [u8]), Failure> {
		self.webauthn
			.identify_discoverable_authentication(credential)
			.map_err(refused)
	}

	pub(crate) fn finish_sign_in(
		&self,
		credential: &PublicKeyCredential,
		state: DiscoverableAuthentication,
		passkey: &Passkey,
	) -> Result<AuthenticationResult, Failure> {
		self.webauthn
			.finish_discoverable_authentication_v2(credential, state, passkey)
			.map_err(refused)
	}

	pub(crate) fn start_check(&self, passkeys: &[Passkey]) -> Started<PasskeyAuthentication> {
		let (options, state) = self
			.webauthn
			.start_passkey_authentication(passkeys)
			.map_err(internal)?;
		Ok((options_json(&options.public_key)?, state))
	}

	pub(crate) fn finish_check(
		&self,
		credential: &PublicKeyCredential,
		state: &PasskeyAuthentication,
	) -> Result<AuthenticationResult, Failure> {
		self.webauthn
			.finish_passkey_authentication(credential, state)
			.map_err(refused)
	}
}

fn options_json(options: &impl serde::Serialize) -> Result<Value, Failure> {
	serde_json::to_value(options).map_err(internal)
}

fn refused(error: impl std::fmt::Display) -> Failure {
	eprintln!("warning: a passkey was refused: {error}");
	Failure::Refused
}

fn internal(error: impl std::fmt::Display) -> Failure {
	eprintln!("warning: a request about a passkey failed: {error}");
	Failure::Unavailable
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn cookies_count_only_for_requests_from_the_sign_in_page() {
		let config = toml::from_str(
			"database = 'a'\nuser = 'b'\ndomain = 'example.com'\n\
			origin = 'https://app.example.com'\n\
			earlier = [{ domain = 'old.test', origin = 'https://old.test' }]",
		)
		.unwrap();
		let sites = Sites::new(&config).unwrap();
		let permits = |method: Method, fields: &[(&'static str, &str)]| {
			let mut headers = HeaderMap::new();
			for (name, value) in fields {
				headers.append(*name, value.parse().unwrap());
			}
			sites
				.asking(&method, &headers)
				.map(|site| site.map(|site| site.domain().to_owned()))
		};
		let own = ("origin", "https://app.example.com");
		let same = ("sec-fetch-site", "same-origin");
		for fields in [&[][..], &[same]] {
			assert_eq!(permits(Method::GET, fields), Ok(None));
		}
		for (origin, domain) in [
			(own, "example.com"),
			(("origin", "https://old.test"), "old.test"),
		] {
			for (method, fields) in [
				(Method::POST, &[origin][..]),
				(Method::GET, &[origin, ("upgrade", "websocket")]),
			] {
				assert_eq!(permits(method, fields), Ok(Some(domain.to_owned())));
			}
		}
		for (method, fields) in [
			(Method::POST, &[][..]),
			(Method::DELETE, &[("sec-fetch-site", "same-origin")]),
			(Method::GET, &[("upgrade", "websocket")]),
			(Method::GET, &[("origin", "https://evil.test")]),
			(Method::GET, &[("sec-fetch-site", "cross-site")]),
			(Method::POST, &[own, ("sec-fetch-site", "cross-site")]),
			(Method::POST, &[own, own]),
			(Method::POST, &[("origin", "https://other.example.com")]),
			(Method::POST, &[("origin", "http://app.example.com")]),
			(Method::POST, &[("origin", "null")]),
		] {
			let refused = permits(method.clone(), fields);
			assert_eq!(refused, Err(Failure::WrongOrigin), "{method} {fields:?}");
		}
	}
}
