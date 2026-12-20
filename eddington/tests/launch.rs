#![cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

struct Fixture(PathBuf);
impl Fixture {
	fn new() -> Self {
		let root = std::env::temp_dir().join(format!("eddington-{}", uuid::Uuid::new_v4()));
		for path in ["edd-mcp-server", "edd-events-client", "bin"] {
			fs::create_dir_all(root.join(path)).unwrap();
		}
		for path in [
			"Cargo.toml",
			"edd-mcp-server/Cargo.toml",
			"edd-events-client/Cargo.toml",
		] {
			fs::write(root.join(path), "").unwrap();
		}
		for name in ["edd-mcp-server", "edd-events-client"] {
			let path = root.join("bin").join(name);
			// This owned inert probe prints literal arguments and never opens a
			// credential or network socket. Its exit code verifies exec behavior.
			fs::write(&path, "#!/bin/sh\npwd -P\nprintf '%s\\n' \"$@\"\nexit 23\n").unwrap();
			fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
		}
		Self(root)
	}
	fn launch(&self) -> Command {
		let mut command = Command::new(env!("CARGO_BIN_EXE_eddington"));
		command
			.args(["--workspace"])
			.arg(&self.0)
			.arg("--bin-dir")
			.arg(self.0.join("bin"))
			.env_remove("EDDINGTON_CONFIG")
			.env_remove("EDDINGTON_PROFILE")
			.env_remove("EDDINGTON_READER_TOKEN_FILE")
			.env_remove("EDDINGTON_CATALOG_DATABASE")
			.env_remove("EDDINGTON_CATALOG_USER");
		command
	}
}
impl Drop for Fixture {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}

#[test]
fn mcp_keeps_stdout_clean_defaults_scoped_and_arguments_literal() {
	let f = Fixture::new();
	let workspace = fs::canonicalize(&f.0).unwrap();
	let out = f
		.launch()
		.current_dir(workspace.parent().unwrap())
		.args([
			"mcp",
			"--",
			"--literal",
			"$(touch should-not-exist); value with spaces",
		])
		.output()
		.unwrap();
	assert_eq!(out.status.code(), Some(23));
	assert_eq!(out.stderr, [] as [u8; 0]);
	let text = String::from_utf8(out.stdout).unwrap();
	let mut lines = text.lines();
	assert_eq!(lines.next(), workspace.to_str());
	assert_eq!(
		lines.collect::<Vec<_>>(),
		[
			"--server",
			"http://127.0.0.1:8733",
			"--token-file",
			".eddington/reader.token",
			"--allow-insecure-http",
			"--catalog-database",
			"edda-dev",
			"--catalog-user",
			"edda_material_reader",
			"--literal",
			"$(touch should-not-exist); value with spaces",
		]
	);
	assert!(!f.0.join("should-not-exist").exists());
	assert!(!f.0.join(".eddington").exists());
}

#[test]
fn events_uses_only_reader_override_and_does_not_enable_audio() {
	let f = Fixture::new();
	let out = f
		.launch()
		.env("EDDINGTON_READER_TOKEN_FILE", "reader path with spaces")
		.env("EDDINGTON_CATALOG_DATABASE", "unused")
		.args(["events", "--", "--events", "Touchdown,Docked"])
		.output()
		.unwrap();
	assert_eq!(out.status.code(), Some(23));
	assert_eq!(out.stderr, [] as [u8; 0]);
	let text = String::from_utf8(out.stdout).unwrap();
	assert_eq!(
		text.lines().skip(1).collect::<Vec<_>>(),
		[
			"--server",
			"http://127.0.0.1:8733",
			"--token-file",
			"reader path with spaces",
			"--allow-insecure-http",
			"--events",
			"Touchdown,Docked",
		]
	);
	assert!(!text.contains("--speak"));
	assert!(!text.contains("--catalog"));
}

#[test]
fn launcher_reads_legacy_settings_without_moving_the_file() {
	let f = Fixture::new();
	let old_dir = f.0.join("apps").join("edd-events-client");
	fs::create_dir_all(&old_dir).unwrap();
	fs::write(f.0.join("eddington.toml"), "").unwrap();
	let old = old_dir.join("config.toml");
	let source = "server = 'https://reader.example.test'\ntoken_file = 'reader.token'\n";
	fs::write(&old, source).unwrap();
	let output = f.launch().arg("events").output().unwrap();
	assert_eq!(output.status.code(), Some(23));
	assert_eq!(output.stderr, [] as [u8; 0]);
	assert!(
		String::from_utf8(output.stdout)
			.unwrap()
			.lines()
			.skip(1)
			.all(str::is_empty)
	);
	assert_eq!(fs::read_to_string(&old).unwrap(), source);
	assert!(!f.0.join("edd-events-client").join("config.toml").exists());
}

#[test]
fn missing_workspace_or_companion_fails_before_launch() {
	let f = Fixture::new();
	fs::remove_file(f.0.join("bin/edd-mcp-server")).unwrap();
	let out = f.launch().arg("mcp").output().unwrap();
	assert!(!out.status.success());
	assert_eq!(out.stdout, [] as [u8; 0]);
	assert!(
		String::from_utf8(out.stderr)
			.unwrap()
			.contains("companion executable is missing")
	);
	fs::remove_file(f.0.join("edd-events-client/Cargo.toml")).unwrap();
	let out = f.launch().arg("events").output().unwrap();
	assert!(!out.status.success());
	assert_eq!(out.stdout, [] as [u8; 0]);
	assert!(
		String::from_utf8(out.stderr)
			.unwrap()
			.contains("select an Eddington workspace")
	);
}

#[test]
fn mcp_preflight_forwards_the_same_reader_options() {
	let f = Fixture::new();
	let invoke = |mode| {
		f.launch()
			.env("EDDINGTON_READER_TOKEN_FILE", "reader-file")
			.env("EDDINGTON_CATALOG_USER", "reader-role")
			.args([mode, "--", "--no-config"])
			.output()
			.unwrap()
	};
	let normal = invoke("mcp");
	let check = invoke("mcp-preflight");
	assert_eq!(check.status.code(), Some(23));
	let text = String::from_utf8(check.stdout).unwrap();
	assert_eq!(text.lines().nth(1), Some("preflight"));
	assert_eq!(
		text.replacen("\npreflight\n", "\n", 1).as_bytes(),
		normal.stdout
	);
}

#[test]
fn legacy_config_and_state_are_used_in_place() {
	let fixture = Fixture::new();
	fs::create_dir(fixture.0.join(".edda")).unwrap();
	fs::write(
		fixture.0.join("edda.toml"),
		"[edda-events-client]\nserver='https://example.org'",
	)
	.unwrap();
	let result = fixture.launch().arg("events").output().unwrap();
	let stderr = String::from_utf8(result.stderr).unwrap();
	assert!(stderr.contains("edda.toml is deprecated"));
	assert!(stderr.contains(".edda/ is deprecated"));
	let args = String::from_utf8(result.stdout).unwrap();
	assert!(args.contains(".edda/reader.token"));
	assert!(!args.contains("127.0.0.1"));
	assert!(!fixture.0.join(".eddington").exists());
}
