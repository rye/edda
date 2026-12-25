use anyhow::{Result, ensure};
use std::fmt;

/// A bearer token that debug output does not show.
#[derive(Clone)]
pub(crate) struct Token(String);

impl Token {
	pub(crate) fn new(token: String, refusal: &'static str) -> Result<Self> {
		ensure!(
			(24..=4096).contains(&token.len()) && !token.chars().any(char::is_control),
			refusal
		);
		Ok(Self(token))
	}
	pub(crate) fn expose_secret(&self) -> &str {
		&self.0
	}
}

impl fmt::Debug for Token {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("[redacted]")
	}
}

#[cfg(test)]
mod tests {
	use crate::{DemandClient, InterestClient};

	#[test]
	fn debug_output_of_the_clients_hides_their_token() {
		const TOKEN: &str = "synthetic-cache-client-token-0001";
		let demand = DemandClient::new("https://example.test", TOKEN.into(), false).unwrap();
		let interest = InterestClient::new("https://example.test", TOKEN.into(), false).unwrap();
		for text in [format!("{demand:?}"), format!("{interest:?}")] {
			assert!(text.contains("token: [redacted]"));
			assert!(!text.contains(TOKEN));
		}
	}
}
