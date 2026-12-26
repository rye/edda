//! Random tokens. Only their hashes are stored.
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use url::Url;

const BYTES: usize = 32;

/// A new token, as text for a cookie or a link. It has no `Debug`, so that it
/// can't reach a log by accident.
pub(crate) struct Token(String);

/// What the database keeps of a [`Token`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TokenHash([u8; BYTES]);

impl Token {
	pub(crate) fn new() -> anyhow::Result<Self> {
		let mut bytes = [0; BYTES];
		getrandom::fill(&mut bytes)
			.map_err(|error| anyhow::anyhow!("cannot create a token: {error}"))?;
		Ok(Self(BASE64_URL_SAFE_NO_PAD.encode(bytes)))
	}

	pub(crate) fn expose(&self) -> &str {
		&self.0
	}

	pub(crate) fn hash(&self) -> TokenHash {
		TokenHash::digest(&self.0)
	}
}

impl TokenHash {
	/// None for text that can't be a token.
	pub(crate) fn of(text: &str) -> Option<Self> {
		let bytes = BASE64_URL_SAFE_NO_PAD.decode(text).ok()?;
		(bytes.len() == BYTES).then(|| Self::digest(text))
	}

	fn digest(text: &str) -> Self {
		Self(Sha256::digest(text).into())
	}

	pub(crate) fn as_bytes(&self) -> &[u8] {
		&self.0
	}
}

/// A link to a page of the dashboard. The token is in the fragment, which
/// browsers send to no server and leave out of `Referer`.
pub(crate) fn link_url(origin: &Url, page: &str, token: &Token) -> String {
	let mut url = origin.clone();
	url.set_path(page);
	url.set_fragment(Some(token.expose()));
	url.into()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tokens_are_unique_and_hash_like_their_text() {
		let (one, two) = (Token::new().unwrap(), Token::new().unwrap());
		assert_ne!(one.expose(), two.expose());
		assert_eq!(TokenHash::of(one.expose()), Some(one.hash()));
		assert_eq!(one.expose().len(), 43);
		for bad in ["", "short", &"a".repeat(44), &format!("{}=", one.expose())] {
			assert_eq!(TokenHash::of(bad), None);
		}
	}
}
