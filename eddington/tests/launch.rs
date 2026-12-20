#![cfg(all(feature = "services", feature = "collector"))]
use std::{
	collections::{BTreeMap, BTreeSet},
	fs,
	process::Command,
};

fn cli() -> Command {
	let mut c = Command::new(env!("CARGO_BIN_EXE_eddington"));
	c.env("EDDINGTON_CONFIG", "missing-test-settings.toml");
	c
}

#[test]
fn original_flags_and_help_without_configuration() {
	let cases: BTreeMap<String, BTreeSet<String>> =
		serde_json::from_str(include_str!("component-flags.json")).unwrap();
	let root = String::from_utf8(cli().arg("--help").output().unwrap().stdout).unwrap();
	for (name, expected) in cases {
		assert!(root.contains(&name));
		let out = cli().args([&name, "--help"]).output().unwrap();
		assert!(
			out.status.success(),
			"{name}: {}",
			String::from_utf8_lossy(&out.stderr)
		);
		let text = String::from_utf8(out.stdout).unwrap();
		let flags: BTreeSet<_> = text
			.split("--")
			.skip(1)
			.map(|part| {
				part.chars()
					.take_while(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '-')
					.collect::<String>()
			})
			.filter(|s| !s.is_empty())
			.map(|s| format!("--{s}"))
			.collect();
		assert_eq!(flags, expected, "{name}");
	}
	for name in ["ui", "galaxy-store", "galaxy-survey", "mcp-preflight"] {
		assert!(
			cli()
				.args([name, "--help"])
				.output()
				.unwrap()
				.status
				.success(),
			"{name}"
		);
	}
}

#[test]
fn compatibility_launcher_reads_old_config_and_state_without_a_companion() {
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path();
	fs::create_dir(path.join(".edda")).unwrap();
	fs::write(
		path.join("edda.toml"),
		"[edda-events-client]\nserver='https://example.invalid'",
	)
	.unwrap();
	let out = cli()
		.env_remove("EDDINGTON_CONFIG")
		.arg("--workspace")
		.arg(path)
		.args(["--bin-dir", ".", "events"])
		.output()
		.unwrap();
	assert!(!out.status.success());
	let stderr = String::from_utf8(out.stderr).unwrap();
	assert!(
		stderr.contains("edda.toml is deprecated") && stderr.contains(".edda/ is deprecated"),
		"{stderr}"
	);
	assert!(!path.join(".eddington").exists());
}
