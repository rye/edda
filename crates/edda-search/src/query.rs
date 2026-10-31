//! Validated material filters and bounded continuation data. Cursors grant no scope.
use anyhow::{Context, Result, ensure};
use edda_domain::{PositionLy, SystemAddress};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_CURSOR_BYTES: usize = 2048;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MaterialFilters {
    pub min_material_percent: Option<f64>,
    /// Some(true) is the default. None includes known false and unknown values.
    pub landable: Option<bool>,
    pub min_temperature_k: Option<f64>,
    pub max_temperature_k: Option<f64>,
    pub min_arrival_distance_ls: Option<f64>,
    pub max_arrival_distance_ls: Option<f64>,
}
impl Default for MaterialFilters {
    fn default() -> Self {
        Self {
            min_material_percent: None,
            landable: Some(true),
            min_temperature_k: None,
            max_temperature_k: None,
            min_arrival_distance_ls: None,
            max_arrival_distance_ls: None,
        }
    }
}
impl MaterialFilters {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.min_material_percent
                .is_none_or(|n| n.is_finite() && (0.0..=100.0).contains(&n)),
            "minimum material percentage must be 0..100"
        );
        for (lo, hi, field) in [
            (
                self.min_temperature_k,
                self.max_temperature_k,
                "temperature",
            ),
            (
                self.min_arrival_distance_ls,
                self.max_arrival_distance_ls,
                "arrival distance",
            ),
        ] {
            ensure!(
                lo.is_none_or(|n| n.is_finite() && n >= 0.0)
                    && hi.is_none_or(|n| n.is_finite() && n >= 0.0),
                "{field} bounds must be finite and nonnegative"
            );
            ensure!(
                !matches!((lo,hi),(Some(a),Some(b)) if a>b),
                "{field} minimum exceeds maximum"
            );
        }
        Ok(())
    }
    fn normalized(&self) -> Self {
        Self {
            min_material_percent: self.min_material_percent.map(zero),
            landable: self.landable,
            min_temperature_k: self.min_temperature_k.map(zero),
            max_temperature_k: self.max_temperature_k.map(zero),
            min_arrival_distance_ls: self.min_arrival_distance_ls.map(zero),
            max_arrival_distance_ls: self.max_arrival_distance_ls.map(zero),
        }
    }
}
#[derive(Debug, Clone)]
pub struct MaterialQuery {
    pub center: PositionLy,
    pub radius_ly: f64,
    pub material: String,
    pub limit: u32,
    pub filters: MaterialFilters,
    pub cursor: Option<String>,
    /// Catalog read generation that supplied explicit public coordinates. None
    /// for caller-supplied/private centers; it never changes hydration identity.
    pub resolved_center_generation: Option<i64>,
}
impl MaterialQuery {
    pub fn new(center: PositionLy, radius_ly: f64, material: &str, limit: u32) -> Self {
        Self {
            center,
            radius_ly,
            material: material.into(),
            limit,
            filters: MaterialFilters::default(),
            cursor: None,
            resolved_center_generation: None,
        }
    }
    pub(crate) fn normalized(&self) -> Result<Self> {
        self.center.validate()?;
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
        self.filters.validate()?;
        ensure!(
            self.resolved_center_generation
                .is_none_or(|generation| generation >= 0),
            "invalid public center generation"
        );
        ensure!(
            self.cursor
                .as_ref()
                .is_none_or(|s| !s.is_empty() && s.len() <= MAX_CURSOR_BYTES),
            "invalid bounded search cursor"
        );
        Ok(Self {
            center: PositionLy {
                x: zero(self.center.x),
                y: zero(self.center.y),
                z: zero(self.center.z),
            },
            radius_ly: zero(self.radius_ly),
            material: self.material.to_ascii_lowercase(),
            limit: self.limit,
            filters: self.filters.normalized(),
            cursor: self.cursor.clone(),
            resolved_center_generation: self.resolved_center_generation,
        })
    }
    pub(crate) fn fingerprint(&self) -> Result<String> {
        // Continuation position/generation is deliberately excluded, so pages
        // suggest the same bounded hydration intent rather than one per page.
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                "material-query-v2",
                self.center,
                self.radius_ly,
                &self.material,
                self.limit,
                &self.filters
            ))?)
        ))
    }
}
fn zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cursor {
    version: u8,
    query_sha256: String,
    pub catalog_generation: i64,
    distance_bits: u64,
    percent_bits: u64,
    pub system_address: String,
    pub game_body_id: i64,
}
impl Cursor {
    pub fn new(query_sha256: String, catalog_generation: i64, body: &crate::MaterialBody) -> Self {
        Self {
            version: 1,
            query_sha256,
            catalog_generation,
            distance_bits: body.distance_ly.to_bits(),
            percent_bits: body.material_percent.to_bits(),
            system_address: body.system_address.clone(),
            game_body_id: body.game_body_id,
        }
    }
    pub fn distance(&self) -> f64 {
        f64::from_bits(self.distance_bits)
    }
    pub fn percent(&self) -> f64 {
        f64::from_bits(self.percent_bits)
    }
    pub fn encode(&self) -> Result<String> {
        use std::fmt::Write;
        let raw = serde_json::to_vec(self)?;
        let mut encoded = String::with_capacity(raw.len() * 2 + 6);
        encoded.push_str("edda1.");
        for byte in raw {
            write!(encoded, "{byte:02x}")?;
        }
        ensure!(
            encoded.len() <= MAX_CURSOR_BYTES,
            "search cursor exceeds bound"
        );
        Ok(encoded)
    }
    pub fn decode(encoded: &str, query: &MaterialQuery, fingerprint: &str) -> Result<Self> {
        ensure!(
            encoded.len() <= MAX_CURSOR_BYTES,
            "search cursor exceeds bound"
        );
        let hex = encoded
            .strip_prefix("edda1.")
            .context("unsupported search cursor")?;
        ensure!(
            !hex.is_empty()
                && hex.len().is_multiple_of(2)
                && hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "malformed search cursor"
        );
        let raw = hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| {
                let nibble = |n: u8| -> u8 {
                    match n {
                        b'0'..=b'9' => n - b'0',
                        b'a'..=b'f' => n - b'a' + 10,
                        b'A'..=b'F' => n - b'A' + 10,
                        _ => unreachable!(),
                    }
                };
                (nibble(b[0]) << 4) | nibble(b[1])
            })
            .collect::<Vec<_>>();
        let value: Self = serde_json::from_slice(&raw).context("malformed search cursor")?;
        ensure!(
            value.version == 1 && value.query_sha256 == fingerprint,
            crate::QueryError::CursorQueryMismatch
        );
        ensure!(
            value.catalog_generation >= 0
                && value.distance().is_finite()
                && (0.0..=query.radius_ly).contains(&value.distance())
                && value.percent().is_finite()
                && (0.0..=100.0).contains(&value.percent())
                && value.game_body_id >= 0,
            "invalid search cursor sort position"
        );
        value
            .system_address
            .parse::<SystemAddress>()
            .context("invalid cursor system address")?;
        Ok(value)
    }
}
