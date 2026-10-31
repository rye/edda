//! Explicit startup snapshot of at most one previous token per existing audience.
//! Absolute expiry survives restart; a monotonic deadline prevents extension by
//! a backwards wall-clock adjustment during this process.
use super::{Credential, Credentials, Expiry, Previous};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    fs::{self, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_GRACE: Duration = Duration::from_secs(86400);
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    collector: Option<Entry>,
    reader: Option<Entry>,
    interest: Option<Entry>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    token_file: PathBuf,
    valid_until_unix: u64,
}
fn private_file(path: &Path, maximum: u64) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && metadata.len() <= maximum,
        "credential overlap input must be a bounded regular private file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        ensure!(
            metadata.nlink() == 1 && metadata.permissions().mode() & 0o077 == 0,
            "credential overlap input must be private and not hard-linked"
        );
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    let opened = file.metadata()?;
    ensure!(
        opened.is_file() && opened.len() == metadata.len(),
        "credential overlap input changed during open"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            opened.dev() == metadata.dev() && opened.ino() == metadata.ino() && opened.nlink() == 1,
            "credential overlap input identity changed during open"
        );
    }
    let mut bytes = Vec::new();
    (&mut file).take(maximum + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    ensure!(
        bytes.len() as u64 <= maximum
            && bytes.len() as u64 == metadata.len()
            && after.len() == metadata.len()
            && after.modified().ok() == metadata.modified().ok(),
        "credential overlap input changed during bounded read"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let entry = fs::symlink_metadata(path)?;
        ensure!(
            after.ctime() == metadata.ctime()
                && after.ctime_nsec() == metadata.ctime_nsec()
                && entry.dev() == metadata.dev()
                && entry.ino() == metadata.ino(),
            "credential overlap input changed during read"
        );
    }
    Ok(bytes)
}
pub(super) fn load(credentials: &mut Credentials, path: &Path) -> Result<()> {
    let raw = private_file(path, 16384).context("read credential overlap document")?;
    let document: Document = serde_json::from_slice(&raw)
        .map_err(|_| anyhow::anyhow!("invalid credential overlap document"))?;
    let monotonic = Instant::now();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("credential overlap requires a usable server clock")?;
    install(credentials, document, now, monotonic)
}
fn install(
    credentials: &mut Credentials,
    document: Document,
    now: Duration,
    monotonic: Instant,
) -> Result<()> {
    ensure!(
        document.version == 1,
        "unsupported credential overlap version"
    );
    ensure!(
        !credentials.legacy_shared,
        "credential overlap requires independent audiences"
    );
    ensure!(
        document.collector.is_some() || document.reader.is_some() || document.interest.is_some(),
        "credential overlap requires at least one previous audience"
    );
    let mut seen = vec![credentials.collector.digest, credentials.reader.digest];
    if let Some(interest) = credentials.interest {
        seen.push(interest.digest);
    }
    // Prepare every entry before modifying the live credential snapshot.
    let mut prepared = Vec::new();
    for (audience, entry) in [
        ("collector", document.collector),
        ("reader", document.reader),
        ("interest", document.interest),
    ] {
        let Some(entry) = entry else { continue };
        ensure!(
            entry.token_file.is_absolute(),
            "previous credential paths must be absolute"
        );
        let Some(remaining) = Duration::from_secs(entry.valid_until_unix)
            .checked_sub(now)
            .filter(|remaining| !remaining.is_zero())
        else {
            continue; // Expired entries stay retired after restart, even if their files were removed.
        };
        ensure!(
            remaining <= MAX_GRACE,
            "previous credential expiry exceeds the 24-hour overlap bound"
        );
        if audience == "interest" {
            ensure!(
                credentials.interest.is_some(),
                "previous interest credential cannot enable a disabled audience"
            );
        }
        let bytes =
            private_file(&entry.token_file, 4096).context("read previous audience credential")?;
        let secret = std::str::from_utf8(&bytes)
            .map_err(|_| anyhow::anyhow!("previous credential is not UTF-8"))?
            .trim();
        ensure!(
            (24..=4096).contains(&secret.len())
                && secret.bytes().all(|byte| byte > 32 && byte < 127),
            "previous credential must contain 24–4096 visible ASCII bytes"
        );
        let digest = Credential::new(secret).digest;
        ensure!(
            !seen.contains(&digest),
            "previous credentials must be distinct from all current and previous audience credentials"
        );
        seen.push(digest);
        prepared.push((
            audience,
            Previous {
                digest,
                expiry: Expiry {
                    until_unix: entry.valid_until_unix,
                    deadline: monotonic
                        .checked_add(remaining)
                        .context("credential expiry is outside monotonic clock bounds")?,
                },
            },
        ));
    }
    for (audience, previous) in prepared {
        match audience {
            "collector" => credentials.collector.previous = Some(previous),
            "reader" => credentials.reader.previous = Some(previous),
            "interest" => credentials.interest.as_mut().unwrap().previous = Some(previous),
            _ => unreachable!(),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue};
    const CURRENT: &str = "synthetic-current-collector-token";
    const READER: &str = "synthetic-current-private-reader-token";
    const OLD: &str = "synthetic-previous-collector-token";
    struct Files(PathBuf);
    impl Files {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("edda-rotation-test-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn token(&self, name: &str, value: &str) -> PathBuf {
            use std::io::Write;
            let path = self.0.join(name);
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options
                .open(&path)
                .unwrap()
                .write_all(value.as_bytes())
                .unwrap();
            path
        }
    }
    impl Drop for Files {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn headers(secret: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {secret}")).unwrap(),
        );
        headers
    }
    fn current() -> Credentials {
        Credentials::new(CURRENT, READER, None, false).unwrap()
    }
    fn document(path: PathBuf, until: u64) -> Document {
        Document {
            version: 1,
            collector: Some(Entry {
                token_file: path,
                valid_until_unix: until,
            }),
            reader: None,
            interest: None,
        }
    }
    #[test]
    fn overlap_expires_on_either_clock_without_affecting_current_or_other_audiences() {
        let files = Files::new();
        let token = files.token("old", OLD);
        let mut credentials = current();
        let start = Instant::now();
        install(
            &mut credentials,
            document(token, 70),
            Duration::from_millis(60500),
            start,
        )
        .unwrap();
        let cloned = credentials.clone();
        assert!(
            cloned
                .collector
                .authorization_at(&headers(OLD), 65, start + Duration::from_secs(5))
                .is_some()
        );
        assert!(
            cloned
                .reader
                .authorization_at(&headers(OLD), 65, start)
                .is_none()
        );
        assert!(
            cloned
                .collector
                .authorization_at(&headers(OLD), 70, start)
                .is_none()
        );
        // Full precision matters: 60.5 -> 70 is 9.5 seconds, not ten.
        assert!(
            cloned
                .collector
                .authorization_at(&headers(OLD), 60, start + Duration::from_millis(9500))
                .is_none()
        );
        assert!(
            cloned
                .collector
                .authorization_at(&headers(CURRENT), 100, start + Duration::from_secs(100))
                .is_some()
        );
        let mut duplicate = headers(OLD);
        duplicate.append("authorization", HeaderValue::from_static("Bearer extra"));
        assert!(
            cloned
                .collector
                .authorization_at(&duplicate, 65, start)
                .is_none()
        );
    }
    #[test]
    fn retired_entries_never_extend_on_restart_and_rejections_are_atomic() {
        let files = Files::new();
        let token = files.token("old", OLD);
        let start = Instant::now();
        let mut credentials = current();
        install(
            &mut credentials,
            document(files.0.join("deleted-retired-token"), 70),
            Duration::from_secs(71),
            start,
        )
        .unwrap();
        assert!(credentials.collector.previous.is_none());
        assert!(
            install(
                &mut credentials,
                document(token.clone(), 86462),
                Duration::from_secs(60),
                start
            )
            .is_err()
        );
        let alias = files.token("alias", CURRENT);
        let mut mixed = document(token, 70);
        mixed.reader = Some(Entry {
            token_file: alias,
            valid_until_unix: 70,
        });
        assert!(install(&mut credentials, mixed, Duration::from_secs(60), start).is_err());
        assert!(credentials.collector.previous.is_none() && credentials.reader.previous.is_none());
        let mut disabled = Document {
            version: 1,
            collector: None,
            reader: None,
            interest: Some(Entry {
                token_file: files.0.join("unused"),
                valid_until_unix: 70,
            }),
        };
        assert!(install(&mut credentials, disabled, Duration::from_secs(60), start).is_err());
        disabled = document(files.0.join("unused"), 70);
        disabled.version = 2;
        assert!(install(&mut credentials, disabled, Duration::from_secs(60), start).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn overlap_files_refuse_links_public_permissions_and_oversized_inputs() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let files = Files::new();
        let token = files.token("token", OLD);
        assert!(private_file(&token, 4096).is_ok());
        let link = files.0.join("link");
        symlink(&token, &link).unwrap();
        assert!(private_file(&link, 4096).is_err());
        let hardlink = files.0.join("hardlink");
        fs::hard_link(&token, &hardlink).unwrap();
        assert!(private_file(&token, 4096).is_err());
        fs::remove_file(hardlink).unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(private_file(&token, 4096).is_err());
        let oversized = files.token("large", &"x".repeat(4097));
        assert!(private_file(&oversized, 4096).is_err());
        let invalid = files.token(
            "invalid-document",
            "{\"version\":1,\"password-should-not-be-printed\":true}",
        );
        let error = load(&mut current(), &invalid).err().unwrap().to_string();
        assert!(!error.contains("password-should-not-be-printed"));
    }
}
