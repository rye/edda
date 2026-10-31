use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("edda-inventory-audit-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn write(&self, values: &[Value], tail: &[u8]) {
        let mut bytes = values
            .iter()
            .map(|v| format!("{v}\r\n"))
            .collect::<String>()
            .into_bytes();
        bytes.extend_from_slice(tail);
        fs::write(self.0.join("Journal.synthetic.log"), bytes).unwrap();
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_edda-journal-audit"))
            .env_clear()
            .arg("--journal-dir")
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn local_audit_detects_count_drift_before_snapshot_replacement_and_caps_samples() {
    let f = Fixture::new();
    f.write(
        &[
            json!({"event":"Materials","Raw":[{"Name":"iron","Count":10}]}),
            json!({"event":"Synthesis","Materials":[{"Name":"iron","Count":3}]}),
            json!({"event":"Materials","Raw":[{"Name":"iron","Count":7}]}),
            json!({"event":"MaterialCollected","Category":"Raw","Name":"iron","Count":2}),
            json!({"event":"Materials","Raw":[{"Name":"iron","Count":8}]}),
            json!({"event":"Materials","Raw":false}),
        ],
        b"{\"event\":\"Music\"}",
    );
    let before = fs::read(f.0.join("Journal.synthetic.log")).unwrap();
    let output = f.run(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["snapshot_categories"],
        json!({"unverifiable":1,"matched":1,"mismatched":1,"invalid_snapshot":1})
    );
    assert_eq!(report["complete_records"], 6);
    assert_eq!(report["partial_tail_bytes"], 17);
    assert_eq!(report["mismatch_samples"][0]["sequence"], 5);
    assert_eq!(
        report["mismatch_samples"][0]["differences"],
        json!([{"name":"iron","calculated":9,"reported":8}])
    );
    assert_eq!(report["final_category_complete"]["Raw"], false);
    let report: Value = serde_json::from_slice(&f.run(&["--max-samples", "0"]).stdout).unwrap();
    assert_eq!(report["mismatch_samples"], json!([]));
    assert_eq!(report["mismatch_samples_omitted"], 1);
    assert_eq!(fs::read(f.0.join("Journal.synthetic.log")).unwrap(), before);
}
#[test]
fn source_limits_refuse_partial_success_reports() {
    let f = Fixture::new();
    f.write(&[json!({"event":"Music"}), json!({"event":"Music"})], b"");
    for args in [
        &["--max-records", "1"][..],
        &["--max-source-bytes", "1"][..],
    ] {
        let output = f.run(args);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    // A complete oversized line must be refused without an unbounded read.
    fs::write(
        f.0.join("Journal.synthetic.log"),
        vec![b'x'; edda_journal_protocol::MAX_RECORD_BYTES + 1],
    )
    .unwrap();
    let output = f.run(&[]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}
#[test]
fn unknown_or_malformed_history_makes_the_next_snapshot_unverifiable() {
    let f = Fixture::new();
    f.write(
        &[
            json!({"event":"Materials","Raw":[{"Name":"iron","Count":10}]}),
            json!({"event":"FutureUnknown"}),
            json!({"event":"Materials","Raw":[{"Name":"iron","Count":10}]}),
        ],
        b"bad json\n",
    );
    let output = f.run(&[]);
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["unknown_events"], 1);
    assert_eq!(report["malformed_events"], 1);
    assert_eq!(report["snapshot_categories"], json!({"unverifiable":2}));
    assert_eq!(report["complete_records"], 4);
}
