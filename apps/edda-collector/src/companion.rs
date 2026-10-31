//! Bounded companion snapshots share the durable spool, never journal identities.
use super::*;
use edda_journal_protocol::{COMPANION_FILES, CompanionSnapshot, valid_companion_name};

impl Store {
    pub fn capture_companions(
        &mut self,
        directory: &Path,
        extra: &[String],
        cap: usize,
    ) -> Result<usize> {
        self.ensure_unblocked()?;
        let before = self.state.clone();
        let result = self.capture_companions_pending(directory, extra, cap);
        if self.state.companion_pending != before.companion_pending
            && let Err(e) = self.persist()
        {
            self.state = before;
            return Err(e);
        }
        result
    }

    fn capture_companions_pending(
        &mut self,
        directory: &Path,
        extra: &[String],
        cap: usize,
    ) -> Result<usize> {
        ensure!(
            (2 * MAX_RECORD_BYTES..=MAX_SPOOL_BYTES).contains(&cap),
            "invalid spool cap"
        );
        ensure!(
            extra.len() <= 16 && extra.iter().all(|n| valid_companion_name(n)),
            "invalid additional companion filenames"
        );
        let names: std::collections::BTreeSet<&str> = COMPANION_FILES
            .iter()
            .copied()
            .chain(extra.iter().map(String::as_str))
            .collect();
        let mut captured = 0;
        for name in names {
            if self.state.companion_pending.contains_key(name) {
                continue;
            }
            let path = directory.join(name);
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            ensure!(
                meta.is_file() && meta.len() <= MAX_RECORD_BYTES as u64,
                "companion {name} must be a regular file of at most 1 MiB"
            );
            let mut file = crate::capture::open_journal(&path)?;
            let mut bytes = Vec::new();
            (&mut file)
                .take(MAX_RECORD_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() <= MAX_RECORD_BYTES,
                "companion {name} grew beyond 1 MiB"
            );
            // The game rewrites these files in place. Retry partial or concurrently
            // changed snapshots on the next poll; never acknowledge them as captured.
            if file.metadata()?.len() != meta.len()
                || file.metadata()?.modified().ok() != meta.modified().ok()
            {
                continue;
            }
            let Ok(content) = String::from_utf8(bytes) else {
                eprintln!("companion {name} is not UTF-8; retrying next poll");
                continue;
            };
            let sha256 = digest(content.as_bytes());
            if self.state.companion_hashes.get(name) == Some(&sha256) {
                continue;
            }
            ensure!(
                self.state.companion_hashes.contains_key(name)
                    || self.state.companion_hashes.len() + self.state.companion_pending.len() < 64,
                "companion identity capacity reached"
            );
            let snapshot = CompanionSnapshot {
                schema_version: 1,
                collector_id: self.state.collector_id.clone(),
                name: name.into(),
                captured_at_unix: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_secs(),
                content,
                sha256,
            };
            if !snapshot.valid() {
                eprintln!("companion {name} is incomplete/invalid JSON; retrying next poll");
                continue;
            }
            self.state.companion_pending.insert(name.into(), snapshot);
            if !state_fits(&self.state, cap)? {
                self.state.companion_pending.remove(name);
                ensure!(
                    !self.state.pending.is_empty() || !self.state.companion_pending.is_empty(),
                    "spool too small for companion {name}"
                );
                break;
            }
            captured += 1;
        }
        Ok(captured)
    }

    pub fn acknowledge_companion(&mut self, name: &str, sha256: &str) -> Result<()> {
        self.ensure_unblocked()?;
        let snapshot = self
            .state
            .companion_pending
            .get(name)
            .context("unknown companion receipt")?;
        ensure!(snapshot.sha256 == sha256, "mismatched companion receipt");
        let before = self.state.clone();
        self.state
            .companion_hashes
            .insert(name.into(), sha256.into());
        self.state.companion_pending.remove(name);
        if let Err(e) = self.persist() {
            self.state = before;
            return Err(e);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sampled_bytes_survive_restart_retry_partial_rewrites_and_matching_receipts() {
        let root = std::env::temp_dir().join(format!("edda-companion-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let source = root.join("game");
        fs::create_dir(&source).unwrap();
        let state = root.join("state");
        let original =
            "{\r\n  \"event\": \"Market\", \"Items\": [{\"id\":18446744073709551615}]\r\n}";
        fs::write(source.join("Market.json"), original).unwrap();
        fs::write(source.join("Status.json"), "{").unwrap();
        let mut store = Store::open(&state).unwrap();
        store.enroll("gaspra").unwrap();
        assert_eq!(
            store
                .capture_companions(&source, &[], 2 * MAX_RECORD_BYTES)
                .unwrap(),
            1
        );
        let pending = store.state.companion_pending["Market.json"].clone();
        assert_eq!(pending.content, original);
        assert_eq!(store.state.next_sequence, 1);
        assert!(store.acknowledge_companion("Market.json", "wrong").is_err());
        drop(store);
        fs::write(
            source.join("Market.json"),
            "{\"event\":\"Market\",\"Items\":[]}",
        )
        .unwrap();
        let mut store = Store::open(&state).unwrap();
        assert_eq!(
            store
                .capture_companions(&source, &[], 2 * MAX_RECORD_BYTES)
                .unwrap(),
            0
        );
        assert_eq!(store.state.companion_pending["Market.json"], pending);
        store
            .acknowledge_companion("Market.json", &pending.sha256)
            .unwrap();
        drop(store);
        let mut store = Store::open(&state).unwrap();
        assert_eq!(
            store
                .capture_companions(&source, &[], 2 * MAX_RECORD_BYTES)
                .unwrap(),
            1
        );
        let next = store.state.companion_pending["Market.json"].clone();
        assert_ne!(next.sha256, pending.sha256);
        store
            .acknowledge_companion("Market.json", &next.sha256)
            .unwrap();
        assert_eq!(
            store
                .capture_companions(&source, &[], 2 * MAX_RECORD_BYTES)
                .unwrap(),
            0
        );
        assert!(
            store
                .capture_companions(&source, &["../secret.json".into()], 2 * MAX_RECORD_BYTES)
                .is_err()
        );
        store.set_paused(true).unwrap();
        assert!(
            store
                .capture_companions(&source, &[], 2 * MAX_RECORD_BYTES)
                .is_err()
        );
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }
}
