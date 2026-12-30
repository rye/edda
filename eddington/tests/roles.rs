//! Which settings file is used, and which roles are refused.

#![cfg(feature = "services")]
use std::{fs, path::Path, process::Command};

fn cli(dir: &Path) -> Command {
	let mut c = Command::new(env!("CARGO_BIN_EXE_eddington"));
	c.env_clear().current_dir(dir);
	c
}

#[test]
fn nearest_file_explicit_overrides_and_collisions() {
	let root = tempfile::tempdir().unwrap();
	let child = root.path().join("child");
	fs::create_dir(&child).unwrap();
	let legacy = root.path().join("edda.toml");
	fs::write(
		&legacy,
		"[roles]\ndefault='ui'\n[roles.ui]\ncomponents=['ui']",
	)
	.unwrap();
	let list = || cli(&child).args(["roles", "list"]).output().unwrap();
	assert_eq!(list().stdout, b"ui (default)\n");
	assert!(String::from_utf8_lossy(&list().stderr).contains("deprecated"));
	let new = child.join("eddington.toml");
	fs::write(&new, "[roles.host]\ncomponents=['ingest-api']").unwrap();
	assert_eq!(list().stdout, b"host\n");
	let explicit = cli(&child)
		.env("EDD_CONFIG", "missing")
		.args(["--config", "../edda.toml", "roles", "list"])
		.output()
		.unwrap();
	assert_eq!(explicit.stdout, b"ui (default)\n");
	assert!(
		cli(&child)
			.args(["ui", "--help"])
			.output()
			.unwrap()
			.status
			.success()
	);
	assert!(
		String::from_utf8_lossy(&cli(&child).output().unwrap().stderr).contains("no default role")
	);
}

#[test]
fn invalid_roles_fail_before_touching_storage() {
	let root = tempfile::tempdir().unwrap();
	let api = "[edd-ingest-api]\ndata_dir='data'\ntoken_file='collector'\nreader_token_file='reader'\ncollector_id='test'\n";
	for (config, reason) in [
		("[roles.test]\ncomponents=['ui']", "unknown role"),
		("[roles.r]\ncomponents=['bad']", "unknown role component"),
		("[roles.r]\ncomponents=['ui','ui']", "duplicate component"),
		("[roles.r]\ncomponents=['ui']", "requires"),
		(
			"[roles.r]\ncomponents=['ingest-api']\ngalaxy_profile='absent'",
			"galaxy_profile",
		),
		(
			"[roles.r]\ncomponents=['ingest-api','ui']\napi_bind='127.0.0.1:4223'\nui_bind='127.0.0.1:4223'\n[edd-ui]\nupstream='http://127.0.0.1:4223'",
			"duplicate listener",
		),
		(
			"[roles.r]\ncomponents=['ingest-api']\napi_bind='do-not-print'",
			"invalid role",
		),
		(
			"[roles.r]\ncomponents=['ui']\n[edd-ui]\nupstream='http://user:do-not-print@example.test'",
			"invalid [edd-ui]",
		),
		("[roles.r]\ncomponents=['do-not-print'", "invalid TOML"),
	] {
		fs::write(root.path().join("eddington.toml"), format!("{api}{config}")).unwrap();
		let out = cli(root.path()).args(["run", "r"]).output().unwrap();
		let err = String::from_utf8_lossy(&out.stderr);
		assert!(
			!out.status.success() && err.contains(reason) && !err.contains("do-not-print"),
			"{reason}: {err}"
		);
		assert!(!root.path().join("data").exists());
	}
}
