use crate::config::Args;
use anyhow::{Context, Result, ensure};
use axum::http::HeaderMap;
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path};
mod overlap;
#[derive(Clone, Copy)]
struct Expiry {
    until_unix: u64,
    deadline: std::time::Instant,
}
impl Expiry {
    fn live(self, unix: u64, monotonic: std::time::Instant) -> bool {
        unix < self.until_unix && monotonic < self.deadline
    }
}
#[derive(Clone, Copy)]
struct Previous {
    digest: [u8; 32],
    expiry: Expiry,
}
#[derive(Clone, Copy)]
pub(crate) struct Credential {
    digest: [u8; 32],
    previous: Option<Previous>,
}
#[derive(Clone, Copy)]
pub(crate) struct Authorization(Option<Expiry>);
impl Authorization {
    pub(crate) fn valid(self) -> bool {
        self.0
            .is_none_or(|expiry| expiry.live(crate::now(), std::time::Instant::now()))
    }
    pub(crate) fn deadline(self) -> Option<std::time::Instant> {
        self.0.map(|expiry| expiry.deadline)
    }
}
fn equal(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right)
        .fold(0u8, |different, (a, b)| different | (a ^ b))
        == 0
}
impl Credential {
    pub(crate) fn new(secret: &str) -> Self {
        Self {
            digest: Sha256::digest(secret.as_bytes()).into(),
            previous: None,
        }
    }
    pub(crate) fn authorizes(&self, headers: &HeaderMap) -> bool {
        self.authorization(headers).is_some()
    }
    pub(crate) fn authorization(&self, headers: &HeaderMap) -> Option<Authorization> {
        self.authorization_at(headers, crate::now(), std::time::Instant::now())
    }
    fn authorization_at(
        &self,
        headers: &HeaderMap,
        unix: u64,
        monotonic: std::time::Instant,
    ) -> Option<Authorization> {
        if headers.get_all("authorization").iter().count() != 1 {
            return None;
        }
        let secret = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))?;
        if secret.is_empty() || secret.len() > 4096 {
            return None;
        }
        let other = Self::new(secret);
        let current = equal(&self.digest, &other.digest);
        let previous = self.previous.filter(|previous| {
            equal(&previous.digest, &other.digest) && previous.expiry.live(unix, monotonic)
        });
        if current {
            Some(Authorization(None))
        } else {
            previous.map(|previous| Authorization(Some(previous.expiry)))
        }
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
        let mut credentials = Self::new(
            &collector,
            &reader,
            interest.as_deref(),
            args.allow_shared_credentials_for_development,
        )?;
        if let Some(path) = &args.credential_overlap_file {
            overlap::load(&mut credentials, path)?;
        }
        Ok(credentials)
    }
}
