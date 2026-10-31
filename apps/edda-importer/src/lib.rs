mod preparation;
mod publication;
use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use edda_domain::{PositionLy, RegionalSystem, SystemObservation};
use edda_sources::{
    AdapterKind, ContainerEvidence, DEFAULT_MAX_RECORD_BYTES, EdsmPairContext, QuarantineLimits,
    SourceCapabilities, SourceContainer, SourceRecord, StreamFailure, normalizer_revision,
    read_edsm_pair, stream_spansh, stream_spansh_quarantined,
};
use flate2::read::MultiGzDecoder;
use preparation::prepare_extract;
use publication::{PreparedExtract, Staging, publish_new};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

pub mod acquisition;
pub mod broad;
mod region;
pub use region::prepare_region_cli;

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Source {
    Spansh,
    Edsm,
}
impl Source {
    fn adapter(self) -> AdapterKind {
        match self {
            Self::Spansh => AdapterKind::SpanshSystemArray,
            Self::Edsm => AdapterKind::EdsmSystemBodyPair,
        }
    }
}

#[derive(clap::Args)]
struct Args {
    #[arg(long, value_enum)]
    source: Source,
    /// Spansh array (JSON/gzip) or EDSM bodies response.
    #[arg(long)]
    input: PathBuf,
    /// Required for EDSM: the matching public system identity/coordinate response.
    #[arg(long)]
    public_system: Option<PathBuf>,
    /// Saved commander context, EDSM system response, or {x,y,z} position.
    #[arg(long)]
    center_file: PathBuf,
    #[arg(long, default_value_t = 150.0, allow_hyphen_values = true)]
    radius_ly: f64,
    /// New output directory; existing directories are never overwritten.
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value = "sample")]
    source_label: String,
    #[arg(long, default_value_t=DEFAULT_MAX_RECORD_BYTES)]
    max_record_bytes: usize,
    #[arg(long, default_value_t=128*1024*1024)]
    max_output_bytes: u64,
    #[arg(long, default_value_t = 100_000_000)]
    max_systems: u64,
}

#[derive(Parser)]
#[command(
    about = "Stream a bounded public extract with attested resource admission; no source downloads or public catalog writes"
)]
struct Cli {
    #[arg(long, default_value = "edda-dev")]
    database: String,
    #[command(flatten)]
    resources: acquisition::ResourceOptions,
    #[command(flatten)]
    extract: Args,
    /// Recover only complete grammar-valid Spansh objects with semantic faults.
    #[arg(long)]
    quarantine_complete_records: bool,
    #[arg(long, default_value_t = 128)]
    max_quarantined_records: u32,
    #[arg(long, default_value_t = 1048576)]
    max_quarantine_bytes: u64,
}

struct HashReader<'a, R> {
    inner: R,
    hash: Sha256,
    bytes: u64,
    guard: Option<&'a edda_ingestion::AcquisitionReservation>,
}
impl<R: Read> Read for HashReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        acquisition::check(self.guard).map_err(std::io::Error::other)?;
        let n = self.inner.read(buffer)?;
        acquisition::check(self.guard).map_err(std::io::Error::other)?;
        self.hash.update(&buffer[..n]);
        self.bytes += n as u64;
        Ok(n)
    }
}
fn bounded_json(path: &Path, max: usize) -> Result<(Value, String)> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= max,
        "JSON metadata/record exceeds byte limit"
    );
    Ok((
        serde_json::from_slice(&bytes)?,
        format!("{:x}", Sha256::digest(&bytes)),
    ))
}
fn center(v: &Value) -> Result<PositionLy> {
    if let Some(location) = v.get("confirmed_location") {
        let p = location
            .get("star_pos_ly")
            .and_then(Value::as_array)
            .context("confirmed center unavailable")?;
        ensure!(p.len() == 3, "invalid commander position");
        return PositionLy {
            x: p[0].as_f64().context("invalid center x")?,
            y: p[1].as_f64().context("invalid center y")?,
            z: p[2].as_f64().context("invalid center z")?,
        }
        .validate();
    }
    let v = v.get("coords").unwrap_or(v);
    serde_json::from_value::<PositionLy>(v.clone())?.validate()
}
fn validate_args(args: &Args) -> Result<()> {
    ensure!(
        args.radius_ly.is_finite() && args.radius_ly >= 0.0,
        "radius must be finite and nonnegative"
    );
    ensure!(
        args.max_record_bytes > 0 && args.max_record_bytes <= 256 * 1024 * 1024,
        "record cap must be 1..256 MiB"
    );
    ensure!(
        args.max_output_bytes > 0 && args.max_systems > 0,
        "work/output limits must be positive"
    );
    if matches!(args.source, Source::Edsm) {
        ensure!(
            args.public_system.is_some(),
            "EDSM requires --public-system"
        );
    }
    Ok(())
}
#[cfg(test)]
fn run(args: Args) -> Result<()> {
    prepare_extract(args, None, None, 0, None)?.publish(None)
}
pub async fn run_cli() -> Result<()> {
    let Cli {
        database,
        resources,
        mut extract,
        quarantine_complete_records,
        max_quarantined_records,
        max_quarantine_bytes,
    } = Cli::parse();
    validate_args(&extract)?;
    let quarantine = if quarantine_complete_records {
        ensure!(
            matches!(extract.source, Source::Spansh)
                && (1..=1024).contains(&max_quarantined_records)
                && (1..=1048576).contains(&max_quarantine_bytes),
            "complete-record quarantine requires Spansh and finite diagnostic limits; EDSM pairs remain strict"
        );
        Some(QuarantineLimits {
            max_records: max_quarantined_records,
            max_diagnostic_bytes: max_quarantine_bytes,
        })
    } else {
        None
    };
    if resources.allow_unmeasured_resources_for_development {
        eprintln!("resource_acquisition development=true measured=false");
        return prepare_extract(extract, None, None, 0, quarantine)?.publish(None);
    }
    let mut db = acquisition::connect(&database).await?;
    let guard = acquisition::begin(&mut db, &resources, &extract.output_dir).await?;
    extract.output_dir = guard.source_target().into();
    extract.max_output_bytes = extract.max_output_bytes.min(resources.resource_bytes);
    let prepared = prepare_extract(
        extract,
        Some(&guard),
        Some(guard.staging_target().into()),
        0,
        quarantine,
    )?;
    edda_ingestion::validate_acquisition(&mut db, &guard).await?;
    prepared.publish(Some(&guard))?;
    edda_ingestion::finish_acquisition(&mut db, guard).await?;
    Ok(())
}

/// Reuse the bounded parser and atomic extract writer for acquired public pairs.
pub fn extract_edsm(
    input: PathBuf,
    public_system: PathBuf,
    center_file: PathBuf,
    radius_ly: f64,
    output_dir: PathBuf,
    source_label: String,
) -> Result<()> {
    extract_edsm_controlled(
        input,
        public_system,
        center_file,
        radius_ly,
        output_dir,
        source_label,
        None,
    )
}
fn extract_edsm_controlled(
    input: PathBuf,
    public_system: PathBuf,
    center_file: PathBuf,
    radius_ly: f64,
    output_dir: PathBuf,
    source_label: String,
    control: Option<(&edda_ingestion::AcquisitionReservation, u64)>,
) -> Result<()> {
    let guard = control.map(|(guard, _)| guard);
    prepare_extract(
        Args {
            source: Source::Edsm,
            input,
            public_system: Some(public_system),
            center_file,
            radius_ly,
            output_dir,
            source_label,
            max_record_bytes: DEFAULT_MAX_RECORD_BYTES,
            max_output_bytes: 128 * 1024 * 1024,
            max_systems: 1,
        },
        guard,
        None,
        control.map_or(0, |(_, offset)| offset),
        None,
    )?
    .publish(guard)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("edda-extract-test-{}", Uuid::new_v4()));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn args(t: &Temp) -> Args {
        fs::write(t.0.join("center.json"), br#"{"x":-25,"y":-50,"z":-75}"#).unwrap();
        Args {
            source: Source::Spansh,
            input: t.0.join("input.json.gz"),
            public_system: None,
            center_file: t.0.join("center.json"),
            radius_ly: 150.0,
            output_dir: t.0.join("extract"),
            source_label: "test fixture".into(),
            max_record_bytes: 4096,
            max_output_bytes: 1024 * 1024,
            max_systems: 100,
        }
    }
    fn fixture() -> Vec<u8> {
        serde_json::to_vec(&json!([
            {"id64":3,"name":"outside","coords":{"x":-25,"y":-50,"z":75.001}},
            {"id64":18446744073709551615u64,"name":"boundary","coords":{"x":-25,"y":-50,"z":75},"bodies":[{"name":"planet","bodyId":1,"materials":{"Polonium":1.1}}]},
            {"id64":4,"name":"unlocated"},
            {"id64":1,"name":"center","coords":{"x":-25,"y":-50,"z":-75},"bodies":[]}
        ])).unwrap()
    }
    fn gzip_file(path: &Path, bytes: &[u8]) {
        let mut gz = GzEncoder::new(File::create(path).unwrap(), Compression::fast());
        gz.write_all(bytes).unwrap();
        gz.finish().unwrap();
    }
    #[test]
    fn gzip_extract_selects_exact_sphere_with_negative_coordinates_and_preserves_id() {
        let t = Temp::new();
        let args = args(&t);
        gzip_file(&args.input, &fixture());
        run(args).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(t.0.join("extract"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0,
                "private selection manifest was published with group/other access"
            );
        }
        let manifest: Value =
            serde_json::from_slice(&fs::read(t.0.join("extract/manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["systems_scanned"], 4);
        assert_eq!(manifest["systems_selected"], 2);
        assert_eq!(manifest["systems_unlocated"], 1);
        assert_eq!(manifest["coverage"]["status"], "partial");
        assert_eq!(manifest["gzip_integrity_checked"], true);
        assert_eq!(manifest["normalizer_revision"], 4);
        assert_eq!(manifest["source_capabilities"]["mapping_revision"], 4);
        assert_eq!(
            manifest["source_capabilities"]["complete_baseline"],
            "not_established"
        );
        assert_eq!(manifest["source_container"]["gzip_trailer_checked"], true);
        let text = fs::read_to_string(t.0.join("extract/systems.jsonl")).unwrap();
        let results = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(results[0]["distance_ly"], 150.0);
        assert_eq!(
            results[0]["system"]["system_address"],
            "18446744073709551615"
        );
        assert_eq!(
            results[0]["system"]["bodies"][0]["material_percent"]["polonium"],
            1.1
        );
    }
    #[test]
    fn truncated_gzip_and_output_budget_never_publish_an_extract() {
        let t = Temp::new();
        let a = args(&t);
        gzip_file(&a.input, &fixture());
        let mut bytes = fs::read(&a.input).unwrap();
        bytes.truncate(bytes.len() - 8);
        fs::write(&a.input, bytes).unwrap();
        let error = run(a).unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<edda_sources::SourceFailure>()
                .unwrap()
                .code,
            edda_sources::SourceFailureCode::TruncatedStream
        );
        assert!(!t.0.join("extract").exists());
        let mut a = args(&t);
        gzip_file(&a.input, &fixture());
        a.max_output_bytes = 1;
        assert!(run(a).is_err());
        assert!(!t.0.join("extract").exists());
        assert!(!fs::read_dir(&t.0).unwrap().any(|p| {
            p.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".edda-extract-")
        }));
    }
    #[test]
    fn edsm_wrapper_uses_public_coordinates_and_keeps_unknown_fields_unknown() {
        let t = Temp::new();
        let mut a = args(&t);
        a.source = Source::Edsm;
        a.public_system = Some(t.0.join("public.json"));
        fs::write(
            a.public_system.as_ref().unwrap(),
            br#"{"id64":5,"name":"s","coords":{"x":-25,"y":-50,"z":-75}}"#,
        )
        .unwrap();
        fs::write(
            &a.input,
            br#"{"id64":5,"name":"s","bodies":[{"name":"s 1","distanceToArrival":42.5}]}"#,
        )
        .unwrap();
        run(a).unwrap();
        let text = fs::read_to_string(t.0.join("extract/systems.jsonl")).unwrap();
        let row: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(row["distance_ly"].as_f64(), Some(0.0));
        assert!(row["system"]["bodies"][0]["landable"].is_null());
        assert_eq!(row["system"]["bodies"][0]["arrival_distance_ls"], 42.5);
        assert!(row["system"]["observed_at"].is_null());
        let manifest: Value =
            serde_json::from_slice(&fs::read(t.0.join("extract/manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["normalizer_revision"], 5);
        assert_eq!(
            manifest["source_capabilities"]["input_scope"],
            "point_observations"
        );
        assert_eq!(manifest["source_container"]["gzip_trailer_checked"], false);
    }
    #[test]
    fn duplicate_raw_fields_abort_extract_without_publishing_or_resynchronizing() {
        for (source,raw,public) in [
            (Source::Spansh,br#"[{"id64":1,"name":"s","coords":{"x":-25,"y":-50,"z":-75}},{"name":"ambiguous","id64":-1,"id64":2}]"#.as_slice(),None),
            (Source::Edsm,br#"{"id64":5,"name":"s","bodies":[]}"#.as_slice(),Some(br#"{"id64":-1,"id64":5,"name":"s","coords":{"x":-25,"y":-50,"z":-75}}"#.as_slice())),
            (Source::Edsm,br#"{"id64":5,"name":"s","bodies":[{"name":"s 1","materials":{"Polonium":101,"Polonium":1.1}}]}"#.as_slice(),Some(br#"{"id64":5,"name":"s","coords":{"x":-25,"y":-50,"z":-75}}"#.as_slice())),
        ] {
            let t=Temp::new();let mut a=args(&t);a.source=source;fs::write(&a.input,raw).unwrap();
            if let Some(public)=public {let path=t.0.join("public.json");fs::write(&path,public).unwrap();a.public_system=Some(path);}
            let error=run(a).unwrap_err();
            assert_eq!(error.downcast_ref::<edda_sources::SourceFailure>().unwrap().reason,edda_sources::FailureReason::DuplicateObjectKey);
            assert!(!t.0.join("extract").exists());
            assert!(!fs::read_dir(&t.0).unwrap().any(|entry|entry.unwrap().file_name().to_string_lossy().starts_with(".edda-extract-")));
            assert_eq!(fs::read(t.0.join("input.json.gz")).unwrap(),raw);
        }
    }
    #[test]
    fn quarantine_publication_requires_verified_eof_and_never_hides_budget_failure() {
        let first = r#"{"id64":1,"name":"first","coords":{"x":-25,"y":-50,"z":-75},"bodies":[]}"#;
        let last = r#"{"id64":3,"name":"last","coords":{"x":-25,"y":-50,"z":-75},"bodies":[]}"#;
        let bad = r#"{"id64":2,"name":"PRIVATE-NAME","coords":{"x":"PRIVATE-RAW","y":0,"z":0}}"#;
        let mixed = format!("[{first},{bad},{last}]");
        for (raw, ok, selected) in [
            (mixed.clone(), true, 2),
            (format!("[{bad}]"), true, 0),
            (format!("[{first},{bad},]"), false, 0),
            (format!("[{bad},{bad},{last}]"), false, 0),
        ] {
            let t = Temp::new();
            let a = args(&t);
            fs::write(&a.input, raw).unwrap();
            let result = prepare_extract(
                a,
                None,
                None,
                0,
                Some(QuarantineLimits {
                    max_records: 1,
                    max_diagnostic_bytes: 16384,
                }),
            )
            .and_then(|prepared| prepared.publish(None));
            assert_eq!(result.is_ok(), ok);
            if ok {
                let manifest: Value =
                    serde_json::from_slice(&fs::read(t.0.join("extract/manifest.json")).unwrap())
                        .unwrap();
                assert_eq!(manifest["format_version"], 3);
                assert_eq!(manifest["source_scan_complete"], false);
                assert_eq!(manifest["source_eof_verified"], true);
                assert_eq!(manifest["normalization_complete"], false);
                assert_eq!(manifest["systems_selected"], selected);
                assert!(
                    !fs::read_to_string(t.0.join("extract/quarantine.jsonl"))
                        .unwrap()
                        .contains("PRIVATE")
                );
                if selected == 0 {
                    assert!(edda_ingestion::PreparedSource::inspect(&t.0.join("extract")).is_err());
                }
            } else {
                assert!(!t.0.join("extract").exists());
            }
            assert!(!fs::read_dir(&t.0).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".edda-extract-")
            }));
        }
        let t = Temp::new();
        let mut a = args(&t);
        a.max_systems = 1;
        fs::write(&a.input, &mixed).unwrap();
        assert!(
            prepare_extract(
                a,
                None,
                None,
                0,
                Some(QuarantineLimits {
                    max_records: 2,
                    max_diagnostic_bytes: 16384
                })
            )
            .is_err()
        );
        assert!(!t.0.join("extract").exists());
        let t = Temp::new();
        let a = args(&t);
        gzip_file(&a.input, mixed.as_bytes());
        let mut compressed = fs::read(&a.input).unwrap();
        compressed.truncate(compressed.len() - 8);
        fs::write(&a.input, compressed).unwrap();
        assert!(
            prepare_extract(
                a,
                None,
                None,
                0,
                Some(QuarantineLimits {
                    max_records: 2,
                    max_diagnostic_bytes: 16384
                })
            )
            .is_err()
        );
        assert!(!t.0.join("extract").exists());
        let t = Temp::new();
        let a = args(&t);
        fs::write(&a.input, format!("[{first},{last}]")).unwrap();
        prepare_extract(
            a,
            None,
            None,
            0,
            Some(QuarantineLimits {
                max_records: 2,
                max_diagnostic_bytes: 16384,
            }),
        )
        .unwrap()
        .publish(None)
        .unwrap();
        assert!(!t.0.join("extract/quarantine.jsonl").exists());
        let manifest: Value =
            serde_json::from_slice(&fs::read(t.0.join("extract/manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["format_version"], 2);
    }
}
