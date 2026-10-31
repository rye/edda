use edda_domain::PositionLy;
// MCP catalog argument schemas and normalization.
use anyhow::{Context, Result, ensure};
use rmcp::schemars;
use serde::Deserialize;
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Center {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    /// Raw-material key, for example polonium. Composition is not harvesting yield.
    #[schemars(length(min = 1, max = 64))]
    pub material: String,
    /// Exact spherical radius in light-years, 0–1000. Defaults to 150.
    #[serde(default = "default_radius")]
    #[schemars(range(min = 0, max = 1000))]
    pub radius_ly: f64,
    /// Maximum returned bodies per page, 1–100. Defaults to 20.
    #[serde(default = "default_limit")]
    #[schemars(range(min = 1, max = 100))]
    pub limit: u32,
    /// Choose at most one explicit center. Coordinates override commander context.
    pub center_ly: Option<Center>,
    /// Explicit unsigned public system address. Requires retained public coordinates; no private API lookup.
    #[schemars(length(min = 1, max = 20))]
    pub center_system_address: Option<String>,
    /// Exact case-insensitive public name/alias. Ambiguous names return bounded alternatives without a query.
    #[schemars(length(min = 1, max = 512))]
    pub center_system_name: Option<String>,
    /// Minimum reported material composition percentage, 0–100. Unknown composition never matches.
    #[schemars(range(min = 0, max = 100))]
    pub min_material_percent: Option<f64>,
    /// Defaults to true. false requires a known non-landable body; explicit null includes unknown landability.
    #[serde(default = "default_landable")]
    pub landable: Option<bool>,
    #[schemars(range(min = 0))]
    pub min_temperature_k: Option<f64>,
    #[schemars(range(min = 0))]
    pub max_temperature_k: Option<f64>,
    #[schemars(range(min = 0))]
    pub min_arrival_distance_ls: Option<f64>,
    #[schemars(range(min = 0))]
    pub max_arrival_distance_ls: Option<f64>,
    /// Opaque next_cursor from the previous page. Keep filters, resolved center and page size unchanged; catalog changes invalidate it.
    #[schemars(length(max = 2048))]
    pub cursor: Option<String>,
    /// Submit a bounded background hydration suggestion when the operator configured a controller. Defaults to true; does not wait for data.
    #[serde(default = "default_hydrate")]
    pub request_hydration: bool,
}
fn default_hydrate() -> bool {
    true
}
fn default_landable() -> Option<bool> {
    Some(true)
}
fn default_radius() -> f64 {
    150.0
}
fn default_limit() -> u32 {
    20
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookupArgs {
    /// Choose one selector: unsigned decimal system address, exact name, or provider/key pair.
    pub system_address: Option<String>,
    pub system_name: Option<String>,
    pub provider: Option<String>,
    /// Namespaced key such as id:214325 or id64:1419260217731.
    pub provider_key: Option<String>,
    #[serde(default = "default_limit")]
    #[schemars(range(min = 1, max = 100))]
    pub limit: u32,
}
impl LookupArgs {
    pub fn selector(&self) -> Result<edda_catalog::read::SystemSelector> {
        ensure!((1..=100).contains(&self.limit), "limit must be 1..100");
        let count = usize::from(self.system_address.is_some())
            + usize::from(self.system_name.is_some())
            + usize::from(self.provider.is_some() || self.provider_key.is_some());
        ensure!(
            count == 1,
            "choose exactly one address, name, or provider/key selector"
        );
        Ok(if let Some(address) = &self.system_address {
            edda_catalog::read::SystemSelector::Address {
                system_address: address.parse()?,
            }
        } else if let Some(name) = &self.system_name {
            edda_catalog::read::SystemSelector::Name { name: name.clone() }
        } else {
            edda_catalog::read::SystemSelector::Provider {
                provider: self.provider.clone().context("provider required")?,
                external_key: self.provider_key.clone().context("provider_key required")?,
            }
        })
    }
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BodyArgs {
    pub system_address: String,
    pub game_body_id: u64,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageArgs {
    pub system_address: String,
    /// Optional receipt UUID from search; reads only the authenticated principal's demand.
    #[schemars(length(min = 36, max = 36))]
    pub demand_id: Option<String>,
    #[serde(default = "default_limit")]
    #[schemars(range(min = 1, max = 100))]
    pub limit: u32,
}

impl SearchArgs {
    pub fn public_center_selector(&self) -> Result<Option<edda_search::PublicCenterSelector>> {
        let selector = if let Some(address) = &self.center_system_address {
            ensure!(
                !address.is_empty() && address.len() <= 20,
                "invalid bounded public center address"
            );
            Some(edda_search::PublicCenterSelector::SystemAddress {
                system_address: address.parse()?,
            })
        } else {
            self.center_system_name
                .as_ref()
                .map(|name| edda_search::PublicCenterSelector::SystemName { name: name.clone() })
        };
        if let Some(selector) = &selector {
            selector.validate()?;
        }
        Ok(selector)
    }
    pub(crate) fn filters(&self) -> edda_search::MaterialFilters {
        edda_search::MaterialFilters {
            min_material_percent: self.min_material_percent,
            landable: self.landable,
            min_temperature_k: self.min_temperature_k,
            max_temperature_k: self.max_temperature_k,
            min_arrival_distance_ls: self.min_arrival_distance_ls,
            max_arrival_distance_ls: self.max_arrival_distance_ls,
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            usize::from(self.center_ly.is_some())
                + usize::from(self.center_system_address.is_some())
                + usize::from(self.center_system_name.is_some())
                <= 1,
            "choose at most one explicit coordinate, public address or public name center"
        );
        self.public_center_selector()?;
        ensure!(
            self.radius_ly.is_finite() && (0.0..=1000.0).contains(&self.radius_ly),
            "radius must be 0..1000 ly"
        );
        ensure!((1..=100).contains(&self.limit), "limit must be 1..100");
        ensure!(
            !self.material.is_empty()
                && self.material.len() <= 64
                && self
                    .material
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || b == b'_'),
            "invalid material key"
        );
        if let Some(center) = &self.center_ly {
            PositionLy {
                x: center.x,
                y: center.y,
                z: center.z,
            }
            .validate()?;
        }
        self.filters().validate()?;
        ensure!(
            self.cursor
                .as_ref()
                .is_none_or(|s| !s.is_empty() && s.len() <= edda_search::MAX_CURSOR_BYTES),
            "invalid bounded search cursor"
        );
        Ok(())
    }
}
