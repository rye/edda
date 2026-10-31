//! Bounded public-source framing and normalization. No network or database access.
use anyhow::{Context, Result, bail, ensure};
use edda_domain::{
    ArrivalDistanceLs, BodyObservation, GameBodyId, MaterialPercent, PositionLy, SystemObservation,
    TemperatureK,
};
use serde_json::Value;
use std::{collections::BTreeMap, io::Read};

pub const DEFAULT_MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;
/// Legacy shared revision, retained for reading historical references. New
/// projections must use `normalizer_revision` for their selected adapter.
#[deprecated(note = "use normalizer_revision(adapter) for new projections")]
pub const NORMALIZER_REVISION: u32 = 2;
pub const SPANSH_NORMALIZER_REVISION: u32 = 4;
pub const EDSM_NORMALIZER_REVISION: u32 = 5;
pub fn normalizer_revision(adapter: AdapterKind) -> Option<u32> {
    match adapter {
        AdapterKind::SpanshSystemArray => Some(SPANSH_NORMALIZER_REVISION),
        AdapterKind::EdsmSystemBodyPair => Some(EDSM_NORMALIZER_REVISION),
        AdapterKind::Unknown => None,
    }
}
mod contract;
pub use contract::*;
mod failure;
pub use failure::*;
mod raw_json;
pub use raw_json::{MAX_KEYS_PER_OBJECT, MAX_KEYS_PER_RECORD};
mod framing;
pub use framing::{
    MAX_RECORD_BYTES, QuarantineLimits, SourceRecord, StreamReport, stream_spansh_checked,
    stream_spansh_quarantined,
};
mod edsm;
pub use edsm::{EdsmPair, EdsmPairContext, edsm_system_checked, read_edsm_pair};

/// Compatibility wrapper; typed callers can distinguish source and consumer
/// failures with stream_spansh_checked without losing the original callback value.
pub fn stream_spansh(
    input: &mut impl Read,
    max_record_bytes: usize,
    accept: impl FnMut(SystemObservation) -> Result<()>,
) -> Result<u64> {
    match stream_spansh_checked(input, max_record_bytes, &ArtifactContext::default(), accept) {
        Ok(count) => Ok(count),
        Err(StreamFailure::Source(error)) => Err(error.into()),
        Err(StreamFailure::Consumer { error, .. }) => Err(error.context("consumer_rejected")),
    }
}

/// EDSM body response is a single bounded system wrapper. Coordinates come
/// from the separate public EDSM system response, never a private journal row.
/// This Value compatibility API cannot attest raw duplicate-key validation.
pub fn edsm_system(system_json: &Value, bodies_json: &Value) -> Result<SystemObservation> {
    Ok(edsm_system_checked(
        system_json,
        bodies_json,
        &ArtifactContext::default(),
    )?)
}
fn id(value: Option<&Value>) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) => Ok(Some(
            v.parse::<u64>()
                .context("invalid unsigned identifier")?
                .to_string(),
        )),
        Some(Value::Number(v)) => Ok(Some(
            v.as_u64()
                .context("invalid unsigned identifier")?
                .to_string(),
        )),
        _ => bail!("invalid identifier type"),
    }
}
fn text(v: &Value, key: &str) -> Result<Option<String>> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        _ => bail!("invalid string field {key}"),
    }
}
fn optional_number(v: &Value, key: &str) -> Result<Option<f64>> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => {
            let n = x
                .as_f64()
                .with_context(|| format!("invalid numeric field {key}"))?;
            ensure!(n.is_finite() && n >= 0.0, "invalid nonnegative field {key}");
            Ok(Some(n))
        }
    }
}
fn position(v: Option<&Value>) -> Result<Option<PositionLy>> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(
            PositionLy {
                x: v.get("x")
                    .and_then(Value::as_f64)
                    .context("invalid x coordinate")?,
                y: v.get("y")
                    .and_then(Value::as_f64)
                    .context("invalid y coordinate")?,
                z: v.get("z")
                    .and_then(Value::as_f64)
                    .context("invalid z coordinate")?,
            }
            .validate()?,
        )),
    }
}
fn normalize_system(
    v: &Value,
    provider: &str,
    supplied_position: Option<PositionLy>,
) -> Result<SystemObservation> {
    ensure!(v.is_object(), "system is not an object");
    let bodies = match v.get("bodies") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .map(|body| normalize_body(body, provider))
                .collect::<Result<Vec<_>>>()?,
        ),
        _ => bail!("invalid bodies list"),
    };
    Ok(SystemObservation {
        system_address: id(v.get("id64"))?.map(|id| id.parse()).transpose()?,
        provider_id: id(v.get("id"))?,
        name: text(v, "name")?
            .filter(|s| !s.is_empty())
            .context("system missing name")?,
        position_ly: supplied_position.or(position(v.get("coords"))?),
        bodies,
        observed_at: text(v, "date")?,
        provider: provider.into(),
    })
}
fn normalize_body(v: &Value, provider: &str) -> Result<BodyObservation> {
    ensure!(v.is_object(), "body is not an object");
    let material_percent = match v.get("materials") {
        None | Some(Value::Null) => None,
        Some(Value::Object(materials)) => {
            let mut canonical = BTreeMap::new();
            for (key, value) in materials {
                let percent = value.as_f64().context("invalid material percentage")?;
                ensure!(
                    percent.is_finite() && (0.0..=100.0).contains(&percent),
                    "material percentage outside 0..100"
                );
                ensure!(
                    canonical
                        .insert(key.to_ascii_lowercase(), MaterialPercent::new(percent)?)
                        .is_none(),
                    "colliding material aliases"
                );
            }
            Some(canonical)
        }
        _ => bail!("invalid material mapping"),
    };
    let landable = match v.get("isLandable") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        _ => bail!("invalid landability"),
    };
    let game_body_id = match v.get("bodyId") {
        None | Some(Value::Null) => None,
        Some(n) => Some(GameBodyId(n.as_u64().context("invalid body ID")?)),
    };
    let parents = match v.get("parents") {
        None | Some(Value::Null) => None,
        Some(x) => Some(serde_json::from_value(x.clone()).context("invalid parent chain")?),
    };
    Ok(BodyObservation {
        provider_id: id(v.get("id"))?,
        game_body_id,
        body_address: id(v.get("id64"))?.map(|id| id.parse()).transpose()?,
        name: text(v, "name")?.context("body missing name")?,
        body_type: text(v, "type")?,
        sub_type: text(v, "subType")?,
        landable,
        // The current upstream Spansh schema describes kilometres here, while
        // older adapters labeled the raw value LS. Revision 3 preserves unknown
        // until source semantics can support a verified conversion.
        arrival_distance_ls: optional_number(v, "distanceToArrival")?
            .filter(|_| provider != "spansh")
            .map(ArrivalDistanceLs::new)
            .transpose()?,
        surface_temperature_k: optional_number(v, "surfaceTemperature")?
            .map(TemperatureK::new)
            .transpose()?,
        parents,
        material_percent,
        observed_at: text(v, "updateTime")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn provider_only_identities_remain_unresolved_and_never_use_names_as_keys() {
        let public = json!({"id":7,"name":"Same Name","coords":{"x":1,"y":2,"z":3}});
        let bodies = json!({"id":7,"name":"Same Name","bodies":[{"id":88,"name":"Same Name 1","isLandable":true}]});
        let parsed = edsm_system(&public, &bodies).unwrap();
        assert!(parsed.system_address.is_none());
        assert_eq!(parsed.provider_id.as_deref(), Some("7"));
        let body = &parsed.bodies.as_ref().unwrap()[0];
        assert!(body.game_body_id.is_none());
        assert_eq!(body.provider_id.as_deref(), Some("88"));
        let wrong = json!({"id":8,"name":"Same Name","bodies":[]});
        assert!(edsm_system(&public, &wrong).is_err());
        let public_with_address =
            json!({"id":7,"id64":42,"name":"Same Name","coords":{"x":1,"y":2,"z":3}});
        assert_eq!(
            edsm_system(&public_with_address, &bodies)
                .unwrap()
                .system_address
                .unwrap()
                .get(),
            42
        );
    }
    struct Chunks<'a>(&'a [u8]);
    impl Read for Chunks<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let n = out.len().min(3).min(self.0.len());
            out[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }
    #[test]
    fn array_framing_handles_tiny_chunks_nested_strings_and_unsigned_ids() {
        let input=br#"[ {"id64":18446744073709551615,"name":"braces } [ and escaped \" quote","coords":{"x":-2,"y":3,"z":4},"bodies":[]}, {"id64":"42","name":"unlocated"} ]"#;
        let mut records = Vec::new();
        assert_eq!(
            stream_spansh(&mut Chunks(input), 4096, |v| {
                records.push(v);
                Ok(())
            })
            .unwrap(),
            2
        );
        assert_eq!(
            records[0].system_address.unwrap().to_string(),
            "18446744073709551615"
        );
        assert_eq!(records[0].position_ly.unwrap().x, -2.0);
        assert!(records[0].bodies.as_ref().unwrap().is_empty());
        assert!(records[1].position_ly.is_none());
        assert!(records[1].bodies.is_none());
    }
    #[test]
    fn invalid_framing_truncation_and_record_budgets_fail_closed() {
        for text in [
            "{}\n{}",
            "[",
            "[{}",
            "[{\"id64\":1,\"name\":\"s\"},]",
            "[] {}",
            "[null]",
        ] {
            assert!(
                stream_spansh(&mut text.as_bytes(), 4096, |_| Ok(())).is_err(),
                "{text}"
            );
        }
        let text = r#"[{"id64":1,"name":"long enough"}]"#;
        assert!(stream_spansh(&mut text.as_bytes(), 8, |_| Ok(())).is_err());
        assert_eq!(
            stream_spansh(&mut "[]".as_bytes(), 8, |_| Ok(())).unwrap(),
            0
        );
    }
    #[test]
    fn edsm_identity_missingness_and_material_normalization_are_explicit() {
        let public = json!({"id64":7,"name":"s","coords":{"x":-1,"y":0,"z":1}});
        let bodies = json!({"id64":7,"name":"s","bodies":[{"name":"s 1","bodyId":1,"materials":{"Polonium":1.1},"isLandable":true},{"name":"s 2","materials":{}},{"name":"s 3"}]});
        let result = edsm_system(&public, &bodies).unwrap();
        let bodies = result.bodies.unwrap();
        assert_eq!(
            bodies[0].material_percent.as_ref().unwrap()["polonium"].get(),
            1.1
        );
        assert!(bodies[1].material_percent.as_ref().unwrap().is_empty());
        assert!(bodies[2].material_percent.is_none());
        assert_eq!(bodies[2].landable, None);
        assert!(edsm_system(&public, &json!({"id64":8,"name":"s","bodies":[]})).is_err());
        assert!(
            edsm_system(
                &public,
                &json!({"id64":7,"name":"s","bodies":[{"name":"b","materials":{"Polonium":101}}]})
            )
            .is_err()
        );
    }
}
