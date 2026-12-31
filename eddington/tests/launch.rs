//! The commands and their options, as somebody types them.

#![cfg(feature = "clients")]
use std::{fs, process::Command};

fn cli() -> Command {
	let mut c = Command::new(env!("CARGO_BIN_EXE_eddington"));
	c.env("EDDINGTON_CONFIG", "missing-test-settings.toml");
	c
}

#[cfg(all(feature = "services", feature = "collector"))]
#[test]
fn original_flags_and_help_without_configuration() {
	use std::collections::{BTreeMap, BTreeSet};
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
		// Only the lines that list an option. A description can name others.
		let flags: BTreeSet<_> = text
			.lines()
			.map(str::trim_start)
			.map(|line| line.strip_prefix("-h, ").unwrap_or(line))
			.filter(|line| line.starts_with("--"))
			.filter_map(|line| line.split([' ', '=', '[']).next())
			.map(str::to_owned)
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

/// Both files supply settings, and the token file they name does not exist, so
/// a launched client stops before it connects.
#[test]
fn launcher_options_work_on_either_side_of_the_client() {
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path();
	fs::write(
		path.join("c.toml"),
		"[edd-events-client]\nserver='https://example.invalid'",
	)
	.unwrap();
	fs::write(path.join("p.toml"), "[reader]\ntoken_file='absent.token'").unwrap();
	let run = |line: &str| {
		let out = cli()
			.current_dir(path)
			.args(line.split_whitespace())
			.output()
			.unwrap();
		assert!(!out.status.success(), "{line}");
		String::from_utf8(out.stderr).unwrap()
	};
	let launched = run("--workspace . --config c.toml --profile p.toml events");
	assert!(!launched.contains("Usage:"), "{launched}");
	for line in [
		"--workspace=. --config c.toml --profile p.toml events",
		"--config c.toml --profile p.toml events",
		"--profile p.toml --config c.toml events",
		"--config=c.toml events --profile=p.toml",
		"events --config c.toml --profile p.toml",
		"events --workspace=. --profile p.toml --config c.toml",
	] {
		assert_eq!(run(line), launched, "{line}");
	}
	for line in ["--config c.toml run events", "--config c.toml roles list"] {
		assert_ne!(run(line), launched, "{line}");
	}
	let help = cli()
		.arg(format!("--workspace={}", path.display()))
		.args(["mcp", "--", "--help"])
		.output()
		.unwrap();
	assert!(help.status.success());
	assert!(String::from_utf8_lossy(&help.stdout).contains("--catalog-database"));
}
