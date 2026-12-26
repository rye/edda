//! The WebAuthn side of one sign-in domain.
use crate::failure::Failure;
use anyhow::{Context, Result};
use axum::http::{HeaderMap, Method, header};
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

	/// Whether a request may use the session cookie. A request that can change
	/// something or open a socket has to name this origin. Others must not name another.
	pub(crate) fn permits(&self, method: &Method, headers: &HeaderMap) -> bool {
		let cross_site = headers
			.get_all("sec-fetch-site")
			.iter()
			.any(|site| site != "same-origin" && site != "same-site" && site != "none");
		let mut origins = headers.get_all(header::ORIGIN).iter();
		let named = match (origins.next(), origins.next()) {
			(None, _) => None,
			(Some(origin), None) => {
				Some(origin.as_bytes() == self.origin.origin().ascii_serialization().as_bytes())
			}
			_ => Some(false),
		};
		let reads = (method == Method::GET || method == Method::HEAD)
			&& !headers.contains_key(header::UPGRADE);
		!cross_site && named.unwrap_or(reads)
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
	eprintln!("account_passkey_refused reason={error}");
	Failure::Refused
}

fn internal(error: impl std::fmt::Display) -> Failure {
	eprintln!("account_passkey_error reason={error}");
	Failure::Unavailable
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn cookies_count_only_for_requests_from_the_sign_in_page() {
		let party = RelyingParty::new(
			"example.com",
			Url::parse("https://app.example.com").unwrap(),
		)
		.unwrap();
		let permits = |method: Method, fields: &[(&'static str, &str)]| {
			let mut headers = HeaderMap::new();
			for (name, value) in fields {
				headers.append(*name, value.parse().unwrap());
			}
			party.permits(&method, &headers)
		};
		let own = ("origin", "https://app.example.com");
		assert!(permits(Method::GET, &[]));
		assert!(permits(Method::GET, &[("sec-fetch-site", "same-origin")]));
		assert!(permits(Method::POST, &[own]));
		assert!(permits(Method::GET, &[own, ("upgrade", "websocket")]));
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
			assert!(!permits(method.clone(), fields), "{method} {fields:?}");
		}
	}
}
