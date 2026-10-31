use crate::config::Args;
use anyhow::{Context, Result, ensure};
use axum::http::HeaderMap;
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path};
#[derive(Clone, Copy)]
pub(crate) struct Credential([u8; 32]);
impl Credential {
    pub(crate) fn new(secret: &str) -> Self {
        Self(Sha256::digest(secret.as_bytes()).into())
    }
    pub(crate) fn authorizes(&self, headers: &HeaderMap) -> bool {
        if headers.get_all("authorization").iter().count() != 1 {
            return false;
        }
        let Some(secret) = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        else {
            return false;
        };
        if secret.is_empty() || secret.len() > 4096 {
            return false;
        }
        let other = Self::new(secret);
        self.0
            .iter()
            .zip(other.0)
            .fold(0u8, |different, (a, b)| different | (a ^ b))
            == 0
    }
}
#[derive(Clone)]
pub(crate) struct Credentials {
    pub(crate) collector: Credential,
    pub(crate) reader: Credential,
    pub(crate) interest: Option<Credential>,
    pub(crate) legacy_shared: bool,
}
impl Credentials {
    pub(crate) fn new(
        collector: &str,
        reader: &str,
        interest: Option<&str>,
        allow_shared: bool,
    ) -> Result<Self> {
        for (audience, secret) in [
            ("collector", Some(collector)),
            ("reader", Some(reader)),
            ("interest", interest),
        ] {
            if let Some(secret) = secret {
                ensure!(
                    (24..=4096).contains(&secret.len())
                        && secret.bytes().all(|b| b > 32 && b < 127),
                    "{audience} credential must contain 24–4096 visible ASCII bytes without whitespace"
                );
            }
        }
        let legacy_shared = collector == reader;
        ensure!(
            !legacy_shared || allow_shared,
            "collector and private-reader credentials must be independent"
        );
        ensure!(
            interest.is_none_or(|secret| secret != collector && secret != reader),
            "interest credential must be independent of collector and private-reader credentials"
        );
        Ok(Self {
            collector: Credential::new(collector),
            reader: Credential::new(reader),
            interest: interest.map(Credential::new),
            legacy_shared,
        })
    }
    pub(crate) fn load(args: &Args) -> Result<Self> {
        fn secret(path: &Path) -> Result<String> {
            use std::io::Read;
            let mut raw = String::new();
            File::open(path)
                .context("open audience credential file")?
                .take(4097)
                .read_to_string(&mut raw)?;
            ensure!(
                raw.len() <= 4096,
                "audience credential file exceeds 4096 bytes"
            );
            Ok(raw.trim().to_owned())
        }
        ensure!(
            !args.allow_shared_credentials_for_development || args.bind.ip().is_loopback(),
            "development credential sharing requires a loopback bind"
        );
        let collector = secret(&args.token_file)?;
        let reader = if let Some(path) = &args.reader_token_file {
            secret(path)?
        } else {
            ensure!(
                args.allow_shared_credentials_for_development,
                "independent private-reader credential file is required"
            );
            collector.clone()
        };
        let interest = args
            .interest_token_file
            .as_ref()
            .map(|path| secret(path))
            .transpose()?;
        Self::new(
            &collector,
            &reader,
            interest.as_deref(),
            args.allow_shared_credentials_for_development,
        )
    }
}
