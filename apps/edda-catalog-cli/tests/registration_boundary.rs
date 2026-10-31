use std::process::Command;

#[test]
fn legacy_registration_refuses_before_database_or_source_access() {
    let output = Command::new(env!("CARGO_BIN_EXE_edda-catalog-cli"))
        .env("PGHOST", "/edda-registration-test-no-such-socket")
        .args([
            "--database",
            "edda_test_registration_boundary",
            "ingest",
            "register",
            "--extract-dir",
            "/edda-registration-test-no-such-source",
        ])
        .output()
        .expect("run catalog CLI");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("measured registration requires edda-import-work register"));
    assert!(!error.contains("connect to dedicated Edda database"));
    assert!(!error.contains("edda-registration-test-no-such-source"));
}
