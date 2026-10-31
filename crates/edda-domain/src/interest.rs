//! Minimum private location projection. Never a public catalog observation.
use crate::{CommanderId, PositionLy};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoarseInterest {
    pub schema_version: u32,
    pub commander_id: CommanderId,
    pub source_generation: String,
    pub source_revision: u64,
    pub confirmed_position: Option<PositionLy>,
    pub observed_at: Option<String>,
    pub received_at_unix: Option<u64>,
    pub transport_gap: bool,
}
impl CoarseInterest {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "unsupported interest schema");
        ensure!(
            self.source_generation.len() == 64
                && self
                    .source_generation
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit()),
            "invalid interest generation"
        );
        if let Some(p) = self.confirmed_position {
            p.validate()?;
        }
        ensure!(
            self.observed_at
                .as_ref()
                .is_none_or(|t| t.len() <= 64 && !t.chars().any(char::is_control)),
            "invalid bounded observation time"
        );
        ensure!(
            self.confirmed_position.is_some()
                || (self.observed_at.is_none() && self.received_at_unix.is_none()),
            "unlocated interest has source times"
        );
        Ok(())
    }
}
