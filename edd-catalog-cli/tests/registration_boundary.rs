//! An old form of registration is refused before anything is opened.

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;

#[test]
fn legacy_registration_refuses_before_database_or_source_access() {
	let output = eddington::command("catalog")
		.env("PGHOST", "/edd-registration-test-no-such-socket")
		.args([
			"--database",
			"edd_test_registration_boundary",
			"ingest",
			"register",
			"--extract-dir",
			"/edd-registration-test-no-such-source",
		])
		.output()
		.expect("run catalog CLI");
	assert!(!output.status.success());
	assert_eq!(output.stdout, [] as [u8; 0]);
	let error = String::from_utf8(output.stderr).unwrap();
	assert!(error.contains("measured registration requires eddington import-work register"));
	assert!(!error.contains("connect to dedicated Eddington database"));
	assert!(!error.contains("edd-registration-test-no-such-source"));
}
