use anyhow::Result;
use edda_prepared_source::{
    PreparedSource, QuarantineReason, QuarantineRecord, QuarantineSummary, encode_record,
    manifest_quarantine, sha256_hex, verify_quarantine,
};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture() -> Result<Temp> {
    let path =
        std::env::temp_dir().join(format!("edda-quarantine-format-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&path)?;
    let t = Temp(path);
    let raw = encode_record(
        &json!({"distance_ly":0,"system":{"system_address":"7","name":"synthetic","provider":"spansh","position_ly":{"x":0,"y":0,"z":0},"observed_at":"2026-01-01T00:00:00Z","bodies":[]}}),
    )?;
    let diagnostic = encode_record(&QuarantineRecord::new(
        QuarantineReason::InvalidValues,
        2,
        100,
        "a".repeat(64),
    )?)?;
    fs::write(t.0.join("systems.jsonl"), &raw)?;
    fs::write(t.0.join("quarantine.jsonl"), &diagnostic)?;
    let m = json!({"format_version":3,"normalizer_revision":4,"source":"spansh","source_sha256":"b".repeat(64),"output_sha256":sha256_hex(&raw),"source_scan_complete":false,"source_eof_verified":true,"normalization_complete":false,"systems_scanned":2,"systems_accepted":1,"systems_selected":1,"bodies_selected":0,"quarantined_records":1,"quarantine":{"version":1,"bytes":diagnostic.len(),"sha256":sha256_hex(&diagnostic)},"coverage":{"status":"partial"}});
    fs::write(t.0.join("manifest.json"), serde_json::to_vec(&m)?)?;
    Ok(t)
}
fn manifest(t: &Temp) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(
        t.0.join("manifest.json"),
    )?)?)
}
#[test]
fn partial_dispositions_verify_exact_bytes_and_taint_all_source_scopes() -> Result<()> {
    let t = fixture()?;
    let source = PreparedSource::inspect(&t.0)?;
    assert!(
        source
            .scopes()
            .iter()
            .all(|(_, _, _, unknown)| *unknown >= 1)
    );
    let before = source.id().to_owned();
    let mut bytes = fs::read(t.0.join("quarantine.jsonl"))?;
    bytes.push(b' ');
    fs::write(t.0.join("quarantine.jsonl"), &bytes)?;
    assert!(PreparedSource::inspect(&t.0).is_err());
    let mut m = manifest(&t)?;
    m["quarantine"]["bytes"] = json!(bytes.len());
    m["quarantine"]["sha256"] = json!(sha256_hex(&bytes));
    fs::write(t.0.join("manifest.json"), serde_json::to_vec(&m)?)?;
    assert!(PreparedSource::inspect(&t.0).is_err());
    assert!(!before.is_empty());
    Ok(())
}
#[test]
fn diagnostics_are_closed_redacted_and_summary_limits_are_not_bypassable() -> Result<()> {
    let t = fixture()?;
    let mut bytes = fs::read(t.0.join("quarantine.jsonl"))?;
    let mut diagnostic: Value = serde_json::from_slice(&bytes)?;
    diagnostic["PRIVATE-PATH"] = json!("PRIVATE-RAW");
    bytes = encode_record(&diagnostic)?;
    fs::write(t.0.join("quarantine.jsonl"), &bytes)?;
    let mut m = manifest(&t)?;
    m["quarantine"]["bytes"] = json!(bytes.len());
    m["quarantine"]["sha256"] = json!(sha256_hex(&bytes));
    let summary = manifest_quarantine(&m)?.unwrap();
    let error = verify_quarantine(&t.0, &summary, &|| Ok(())).unwrap_err();
    assert!(!format!("{error:#}").contains("PRIVATE"));
    let huge = QuarantineSummary {
        records: 1,
        bytes: u64::MAX,
        sha256: "a".repeat(64),
        seen: 2,
    };
    assert!(verify_quarantine(&t.0, &huge, &|| Ok(())).is_err());
    for key in [
        "source_eof_verified",
        "normalization_complete",
        "source_scan_complete",
    ] {
        let mut altered = manifest(&t)?;
        altered[key] = json!(!altered[key].as_bool().unwrap());
        assert!(manifest_quarantine(&altered).is_err());
    }
    Ok(())
}
