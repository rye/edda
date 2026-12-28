//! Exercise the installed-style executable against an unrelated workspace.
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
	fs,
	path::Path,
	process::{Command, Output},
};

fn write(root: &Path, name: &str, value: &str) -> Result<()> {
	let path = root.join(name);
	fs::create_dir_all(path.parent().expect("fixture parent"))?;
	fs::write(path, value)?;
	Ok(())
}

fn fixture(root: &Path) -> Result<()> {
	write(
		root,
		"Cargo.toml",
		"[workspace]\nresolver='3'\nmembers=['alpha','beta']\n",
	)?;
	write(
		root,
		"alpha/Cargo.toml",
		"[package]\nname='alpha'\nversion='0.1.0'\nedition='2024'\n[dependencies]\nbeta={path='../beta'}\n",
	)?;
	write(
		root,
		"beta/Cargo.toml",
		"[package]\nname='beta'\nversion='0.1.0'\nedition='2024'\n",
	)?;
	write(
		root,
		"alpha/src/lib.rs",
		"mod hidden;\npub use hidden::swap as renamed;\npub mod outer { pub use super::hidden::*; pub mod empty {} }\npub use beta::external;\n",
	)?;
	write(
		root,
		"alpha/src/hidden.rs",
		"pub fn swap(first: u64, second: u64) { let _ = (first, second); }\n",
	)?;
	write(
		root,
		"beta/src/lib.rs",
		"pub fn external(first: u64, second: u64) { let _ = (first, second); }\n",
	)?;
	let result = Command::new("cargo")
		.arg("generate-lockfile")
		.current_dir(root)
		.output()?;
	ensure!(
		result.status.success(),
		"{}",
		String::from_utf8_lossy(&result.stderr)
	);
	Ok(())
}

fn run(root: &Path, flags: &[&str]) -> Result<(Output, Value)> {
	let output = Command::new(env!("CARGO_BIN_EXE_edd-api-review"))
		.arg("--workspace")
		.arg(root)
		.args(["--format", "json"])
		.args(flags)
		.current_dir(root.parent().expect("temp parent"))
		.output()?;
	let parsed = serde_json::from_slice(&output.stdout)?;
	Ok((output, parsed))
}

#[test]
fn portable_scoped_report_and_exit_policy() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	let (all, report) = run(&root, &[])?;
	assert!(all.status.success(), "{report}");
	assert_eq!(report["version"], 1);
	assert_eq!(report["status"], "complete");
	assert_eq!(report["findings"].as_array().expect("findings").len(), 2);
	let (again, _) = run(&root, &[])?;
	assert_eq!(all.stdout, again.stdout);

	for scope in [
		&["-p", "alpha"][..],
		&["--module", "alpha::outer"],
		&["--file", "alpha/src/hidden.rs"],
	] {
		let (out, report) = run(&root, scope)?;
		assert!(out.status.success(), "{report}");
		let rows = report["findings"].as_array().expect("findings");
		assert_eq!(rows.len(), 1, "{report}");
		assert_eq!(
			rows[0]["paths"],
			serde_json::json!(["alpha::outer::swap", "alpha::renamed"])
		);
	}
	let (out, report) = run(&root, &["--module", "alpha::outer::empty"])?;
	assert!(out.status.success());
	assert_eq!(report["findings"], serde_json::json!([]));
	for flags in [
		&["--module", "alpha::missing"][..],
		&["--file", "missing.rs"],
		&["--rule", "fake"],
	] {
		let (out, report) = run(&root, flags)?;
		assert_eq!(out.status.code(), Some(2));
		assert_eq!(report["status"], "failed");
	}

	let (out, report) = run(
		&root,
		&[
			"--rule",
			"swappable-arguments",
			"--severity",
			"swappable-arguments=off",
		],
	)?;
	assert!(out.status.success());
	assert_eq!(report["findings"], serde_json::json!([]));
	let (out, report) = run(&root, &["--severity", "swappable-arguments=error"])?;
	assert_eq!(out.status.code(), Some(1));
	assert_eq!(report["status"], "violations");
	assert_eq!(report["findings"][0]["severity"], "error");

	let (out, report) = run(&root, &["--severity", "swappable-arguments=warning"])?;
	assert!(out.status.success());
	assert_eq!(report["findings"][0]["severity"], "warning");
	Ok(())
}

#[test]
fn clippy_comparison_retains_custom_rule_for_pinned_toolchain() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path();
	write(
		root,
		"Cargo.toml",
		"[package]\nname='compare'\nversion='0.1.0'\nedition='2024'\n",
	)?;
	write(
		root,
		"src/lib.rs",
		"pub fn exposed(first: u64, second: u64) { let _ = (first, second); }\nfn private(first: u64, second: u64) { let _ = (first, second); }\n",
	)?;
	let output = Command::new("cargo")
		.arg("generate-lockfile")
		.current_dir(root)
		.output()?;
	ensure!(
		output.status.success(),
		"{}",
		String::from_utf8_lossy(&output.stderr)
	);
	let output = Command::new("cargo")
		.args([
			"clippy",
			"--message-format=json",
			"--",
			"-W",
			"clippy::easy_swappable_parameters",
		])
		.current_dir(root)
		.output()?;
	ensure!(
		output.status.success(),
		"{}",
		String::from_utf8_lossy(&output.stderr)
	);
	let diagnostics = String::from_utf8(output.stdout)?
		.lines()
		.filter_map(|line| serde_json::from_str::<Value>(line).ok())
		.collect::<Vec<_>>();
	assert!(
		diagnostics.iter().any(|v| v["message"]["message"]
			.as_str()
			.is_some_and(|s| s.contains("unknown lint: `clippy::easy_swappable_parameters`"))),
		"{diagnostics:?}"
	);
	let (output, custom) = run(root, &["--rule", "swappable-arguments"])?;
	assert!(output.status.success(), "{custom}");
	assert_eq!(custom["findings"].as_array().expect("findings").len(), 1);
	assert_eq!(
		custom["findings"][0]["paths"],
		serde_json::json!(["compare::exposed"])
	);
	Ok(())
}
