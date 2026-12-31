//! `--version` works without settings.

use std::process::Command;

#[test]
fn version_identifies_the_build_without_configuration() {
	let expected = format!(
		"eddington {} ({})",
		env!("CARGO_PKG_VERSION"),
		env!("EDDINGTON_BUILD_SHA")
	);
	for flag in ["--version", "-V"] {
		let output = Command::new(env!("CARGO_BIN_EXE_eddington"))
			.env("EDDINGTON_CONFIG", "missing-test-settings.toml")
			.arg(flag)
			.output()
			.expect("run eddington");
		assert!(output.status.success());
		assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
	}
}
