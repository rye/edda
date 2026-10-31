use crate::CheckpointBounds;
use anyhow::{Result, ensure};
use edda_domain::{CollectorId, CommanderId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommanderProfile {
    pub profile_id: uuid::Uuid,
    pub commander_id: CommanderId,
    pub collector_id: CollectorId,
    pub stream_id: String,
    pub max_history_records: u32,
    pub max_raw_bytes: u64,
    pub max_archive_bytes: u64,
    pub max_artifacts: u32,
    pub checkpoint: CheckpointBounds,
}
impl CommanderProfile {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.profile_id.is_nil()
                && !self.stream_id.is_empty()
                && self.stream_id.len() <= 128
                && self
                    .stream_id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c)),
            "invalid fixed commander profile/stream identity"
        );
        ensure!(
            (1..=5000000).contains(&self.max_history_records)
                && (1..=1099511627776).contains(&self.max_raw_bytes)
                && (1..=1099511627776).contains(&self.max_archive_bytes)
                && (1..=1000000).contains(&self.max_artifacts),
            "commander history requires finite explicit budgets"
        );
        self.checkpoint.validate()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommanderRoles {
    pub owner: String,
    pub ingest: String,
    pub reader: String,
    pub interest: String,
}
impl Default for CommanderRoles {
    fn default() -> Self {
        Self {
            owner: "edda_cmd_owner".into(),
            ingest: "edda_cmd_ingest".into(),
            reader: "edda_cmd_reader".into(),
            interest: "edda_cmd_interest".into(),
        }
    }
}
impl CommanderRoles {
    pub fn with_prefix(prefix: &str) -> Self {
        Self {
            owner: format!("{prefix}_cmd_owner"),
            ingest: format!("{prefix}_cmd_ingest"),
            reader: format!("{prefix}_cmd_reader"),
            interest: format!("{prefix}_cmd_interest"),
        }
    }
    pub fn names(&self) -> [&str; 4] {
        [&self.owner, &self.ingest, &self.reader, &self.interest]
    }
    pub fn validate(&self) -> Result<()> {
        let names = self.names();
        ensure!(
            names
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == 4,
            "commander role identities must be distinct"
        );
        for name in names {
            ensure!(
                name.starts_with("edda_")
                    && name.len() <= 63
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
                "invalid bounded commander SQL role name"
            );
        }
        Ok(())
    }
}
