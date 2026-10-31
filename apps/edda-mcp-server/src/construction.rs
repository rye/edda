use rmcp::schemars;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Args {
    /// Exact market ID as a decimal string. Cannot be combined with station_name.
    pub market_id: Option<String>,
    /// Exact station label; ambiguous matches return alternatives.
    pub station_name: Option<String>,
    /// latest (default), history (newest sequence first), or sites (all retained depots).
    pub view: Option<String>,
    /// Canonical commodity name or localized display name, for example structuralregulators.
    pub commodity: Option<String>,
    /// In latest view, include only resources with positive remaining amounts.
    pub remaining_only: bool,
    /// In history view, omit repeated reports with unchanged full state.
    pub changes_only: bool,
    /// Exclusive sequence cursor returned by history paging.
    pub before_sequence: Option<String>,
    /// In latest view, select the last processed report at or before this sequence.
    pub at_sequence: Option<String>,
    /// In latest view, select a retained report at or before this RFC3339 source timestamp.
    pub at_time: Option<String>,
    /// History page size, 1..100; default 25. Latest requirements are bounded separately.
    pub limit: Option<usize>,
}
