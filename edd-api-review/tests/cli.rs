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
	run_with_env(root, flags, &[])
}

fn run_with_env(root: &Path, flags: &[&str], env: &[(&str, &str)]) -> Result<(Output, Value)> {
	let output = Command::new(env!("CARGO_BIN_EXE_edd-api-review"))
		.arg("--workspace")
		.arg(root)
		.args(["--format", "json"])
		.args(flags)
		.envs(env.iter().copied())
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
	let (all, report) = run(&root, &["--rule", "swappable-arguments"])?;
	assert!(all.status.success(), "{report}");
	assert_eq!(report["version"], 1);
	assert_eq!(report["status"], "complete");
	assert_eq!(report["findings"].as_array().expect("findings").len(), 2);
	let (again, _) = run(&root, &["--rule", "swappable-arguments"])?;
	assert_eq!(all.stdout, again.stdout);

	for scope in [
		&["-p", "alpha"][..],
		&["--module", "alpha::outer"],
		&["--file", "alpha/src/hidden.rs"],
	] {
		let mut selected = scope.to_vec();
		selected.extend(["--rule", "swappable-arguments"]);
		let (out, report) = run(&root, &selected)?;
		assert!(out.status.success(), "{report}");
		let rows = report["findings"].as_array().expect("findings");
		assert_eq!(rows.len(), 1, "{report}");
		assert_eq!(
			rows[0]["paths"],
			serde_json::json!(["alpha::outer::swap", "alpha::renamed"])
		);
	}
	let (out, report) = run(
		&root,
		&[
			"--module",
			"alpha::outer::empty",
			"--rule",
			"swappable-arguments",
		],
	)?;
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
	let (out, report) = run(
		&root,
		&[
			"--rule",
			"swappable-arguments",
			"--severity",
			"swappable-arguments=error",
		],
	)?;
	assert_eq!(out.status.code(), Some(1));
	assert_eq!(report["status"], "violations");
	assert_eq!(report["findings"][0]["severity"], "error");

	let (out, report) = run(
		&root,
		&[
			"--rule",
			"swappable-arguments",
			"--severity",
			"swappable-arguments=warning",
		],
	)?;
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

#[test]
fn configured_build_target_cannot_reuse_stale_description() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	let (output, before) = run(&root, &["-p", "alpha", "--rule", "swappable-arguments"])?;
	assert!(output.status.success(), "{before}");
	assert_eq!(before["findings"].as_array().expect("findings").len(), 1);

	let version = Command::new("rustc").args(["-vV"]).output()?;
	ensure!(version.status.success(), "could not read host target");
	let version = String::from_utf8(version.stdout)?;
	let host = version
		.lines()
		.find_map(|line| line.strip_prefix("host: "))
		.expect("host");
	write(
		&root,
		".cargo/config.toml",
		&format!("[build]\ntarget={host:?}\n"),
	)?;
	write(
		&root,
		"alpha/src/hidden.rs",
		"pub fn swap(first: u64, second: bool) { let _ = (first, second); }\n",
	)?;
	let (output, after) = run(&root, &["-p", "alpha", "--rule", "swappable-arguments"])?;
	assert!(output.status.success(), "{after}");
	assert_eq!(after["findings"], serde_json::json!([]));

	// Analysis remains host-only even with a configured foreign target.
	write(
		&root,
		".cargo/config.toml",
		"[build]\ntarget='wasm32-unknown-unknown'\n",
	)?;
	write(
		&root,
		"alpha/src/hidden.rs",
		"pub fn swap(first: u64, second: u64) { let _ = (first, second); }\n",
	)?;
	let (output, foreign) = run(&root, &["-p", "alpha", "--rule", "swappable-arguments"])?;
	assert!(output.status.success(), "{foreign}");
	assert_eq!(foreign["findings"].as_array().expect("findings").len(), 1);

	write(
		&root,
		"alpha/src/hidden.rs",
		"compile_error!(\"broken fixture\");\n",
	)?;
	let (output, failure) = run(&root, &["-p", "alpha", "--rule", "swappable-arguments"])?;
	assert_eq!(output.status.code(), Some(2));
	assert_eq!(failure["status"], "failed");
	Ok(())
}

#[test]
fn document_rules_are_advisory_and_internal_scope_is_opt_in() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	let (out, report) = run(
		&root,
		&["--rule", "missing-docs", "--rule", "missing-examples"],
	)?;
	assert!(out.status.success(), "{report}");
	let rows = report["findings"].as_array().expect("findings");
	assert!(rows.iter().any(|r| r["rule"] == "missing-docs"));
	assert!(rows.iter().any(|r| r["rule"] == "missing-examples"));
	assert!(rows.iter().all(|r| r["scope"] == "public"));
	let (out, report) = run(
		&root,
		&["-p", "alpha", "--internal", "--rule", "missing-docs"],
	)?;
	assert!(out.status.success(), "{report}");
	let rows = report["findings"].as_array().expect("findings");
	assert!(
		rows.iter()
			.any(|r| r["scope"] == "internal" && r["kind"] == "module")
	);
	assert!(rows.iter().all(|r| r["package"] == "alpha"));
	let (_, public_rules) = run(&root, &["--rule", "swappable-arguments"])?;
	let (_, with_internal) = run(&root, &["--rule", "swappable-arguments", "--internal"])?;
	assert_eq!(public_rules["findings"], with_internal["findings"]);
	let (out, report) = run(
		&root,
		&[
			"--internal",
			"--module",
			"alpha::hidden",
			"--rule",
			"missing-docs",
		],
	)?;
	assert!(out.status.success(), "{report}");
	assert!(
		report["findings"]
			.as_array()
			.expect("findings")
			.iter()
			.all(|r| r["scope"] == "internal")
	);
	Ok(())
}

#[test]
fn internal_description_refreshes_with_foreign_build_target() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	let flags = ["-p", "alpha", "--internal", "--rule", "missing-docs"];
	let (output, before) = run(&root, &flags)?;
	assert!(output.status.success(), "{before}");
	assert!(before["findings"].as_array().expect("findings").iter().any(|r| r["scope"] == "internal" && r["paths"] == serde_json::json!(["alpha::hidden"])));
	write(
		&root,
		".cargo/config.toml",
		"[build]\ntarget='wasm32-unknown-unknown'\n",
	)?;
	write(
		&root,
		"alpha/src/lib.rs",
		"/// Internal helpers.\nmod hidden;\npub use hidden::swap as renamed;\npub mod outer { pub use super::hidden::*; pub mod empty {} }\npub use beta::external;\n",
	)?;
	let (output, after) = run_with_env(
		&root,
		&flags,
		&[("CARGO_ENCODED_RUSTDOCFLAGS", "--output-format\x1fhtml")],
	)?;
	assert!(output.status.success(), "{after}");
	assert!(!after["findings"].as_array().expect("findings").iter().any(|r| r["scope"] == "internal" && r["paths"] == serde_json::json!(["alpha::hidden"])));
	write(
		&root,
		"alpha/src/lib.rs",
		"compile_error!(\"broken fixture\");\n",
	)?;
	let (output, failure) = run(&root, &flags)?;
	assert_eq!(output.status.code(), Some(2));
	assert_eq!(failure["status"], "failed");
	Ok(())
}

#[test]
fn inherited_rustdoc_flags_cannot_return_stale_json() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	let flags = ["-p", "alpha", "--rule", "swappable-arguments"];
	let (output, before) = run(&root, &flags)?;
	assert!(output.status.success(), "{before}");
	assert_eq!(before["findings"].as_array().expect("findings").len(), 1);
	write(
		&root,
		"alpha/src/hidden.rs",
		"pub fn swap(first: u64, second: bool) { let _ = (first, second); }\n",
	)?;
	let (output, after) = run_with_env(&root, &flags, &[("CARGO_ENCODED_RUSTDOCFLAGS", "")])?;
	assert!(output.status.success(), "{after}");
	assert_eq!(after["findings"], serde_json::json!([]));

	// The review must use JSON regardless of configuration and inherited flags.
	write(
		&root,
		".cargo/config.toml",
		"[build]\nrustdocflags=['--output-format','html']\n",
	)?;
	write(
		&root,
		"alpha/src/hidden.rs",
		"pub fn swap(first: u64, second: u64) { let _ = (first, second); }\n",
	)?;
	let (output, after) = run_with_env(
		&root,
		&flags,
		&[
			("RUSTDOCFLAGS", "--output-format html"),
			("CARGO_ENCODED_RUSTDOCFLAGS", "--output-format\x1fhtml"),
		],
	)?;
	assert!(output.status.success(), "{after}");
	assert_eq!(after["findings"].as_array().expect("findings").len(), 1);
	Ok(())
}

#[cfg(unix)]
#[test]
fn successful_cargo_without_json_cannot_reuse_a_description() -> Result<()> {
	use std::os::unix::fs::PermissionsExt;

	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	let flags = ["-p", "alpha", "--rule", "swappable-arguments"];
	let (output, before) = run(&root, &flags)?;
	assert!(output.status.success(), "{before}");
	assert_eq!(before["findings"].as_array().expect("findings").len(), 1);

	// Simulate an alternate rustdoc executable that exits successfully but
	// produces no JSON; the prior result must never be treated as its output.
	write(&root, "noop-rustdoc", "#!/bin/sh\nexit 0\n")?;
	let executable = root.join("noop-rustdoc");
	fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
	write(
		&root,
		"alpha/src/hidden.rs",
		"pub fn swap(first: u64, second: bool) { let _ = (first, second); }\n",
	)?;
	let (output, failure) = run_with_env(
		&root,
		&flags,
		&[("RUSTDOC", executable.to_str().expect("path"))],
	)?;
	assert_eq!(output.status.code(), Some(2));
	assert_eq!(failure["status"], "failed");
	// Cargo itself successfully completed, so failure is due to missing JSON.
	assert!(String::from_utf8_lossy(&output.stderr).contains("Finished"));
	Ok(())
}
