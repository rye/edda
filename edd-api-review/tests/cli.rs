//! Exercise the installed-style executable against an unrelated workspace.
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
	fmt::Write as _,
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
	assert_eq!(report["version"], 2);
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

/// Writes a workspace of one package, with a lockfile.
fn package(root: &Path, name: &str, source: &str) -> Result<()> {
	write(
		root,
		"Cargo.toml",
		&format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n"),
	)?;
	write(root, "src/lib.rs", source)?;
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

/// What lacks documentation in one finding.
fn parts(finding: &Value) -> Vec<&str> {
	let items = finding["items"].as_array().expect("items");
	let names = items.iter().map(|item| item["name"].as_str());
	names.map(|name| name.unwrap_or("itself")).collect()
}

fn subjects(report: &Value) -> Vec<&str> {
	let findings = report["findings"].as_array().expect("findings");
	let subjects = findings.iter().map(|f| f["subject"].as_str());
	subjects.map(|s| s.expect("subject")).collect()
}

/// Following every route through these modules would take factorial time.
#[test]
fn modules_that_glob_each_other_have_bounded_paths() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let mut source = String::new();
	for i in 0..10 {
		writeln!(
			source,
			"pub mod m{i} {{ pub use super::*; pub fn f{i}(a: u64, b: u64) {{ let _ = (a, b); }}
			mod p{i} {{ use super::*; fn g{i}() {{}} }} }}"
		)?;
	}
	package(temp.path(), "circle", &source)?;
	let (output, report) = run(temp.path(), &["--rule", "swappable-arguments"])?;
	assert!(output.status.success(), "{report}");
	let findings = report["findings"].as_array().expect("findings");
	assert_eq!(findings.len(), 10);
	for (i, finding) in findings.iter().enumerate() {
		assert_eq!(
			finding["paths"],
			serde_json::json!([format!("circle::m{i}::f{i}")])
		);
	}
	// A longer route is still a valid selector.
	let (output, report) = run(
		temp.path(),
		&[
			"--rule",
			"swappable-arguments",
			"--module",
			"circle::m3::m7",
		],
	)?;
	assert!(output.status.success(), "{report}");
	let findings = report["findings"].as_array().expect("findings");
	assert_eq!(findings.len(), 10);
	assert_eq!(
		findings[7]["paths"],
		serde_json::json!(["circle::m3::m7::f7", "circle::m7::f7"])
	);
	// The description with private items has the private globs too.
	let (output, report) = run(temp.path(), &["--internal", "--rule", "missing-docs"])?;
	assert!(output.status.success(), "{report}");
	let mut expected = vec!["circle".to_owned()];
	expected.extend((0..10).flat_map(|i| [format!("circle::m{i}"), format!("circle::m{i}::f{i}")]));
	expected.extend((0..10).flat_map(|i| {
		[
			format!("circle::m{i}::p{i}"),
			format!("circle::m{i}::p{i}::g{i}"),
		]
	}));
	assert_eq!(subjects(&report), expected);
	Ok(())
}

#[test]
fn every_path_of_a_module_selects_what_it_exports() -> Result<()> {
	let temp = tempfile::tempdir()?;
	package(
		temp.path(),
		"aliases",
		"pub mod a { pub mod b { pub mod c {
			pub struct Kind;
			impl Kind { pub fn swap(&self, a: u64, b: u64) { let _ = (a, b); } }
		} } }
		pub use a::b as short;
		pub use a::b::c as shorter;
		pub mod other { pub fn swap(a: u64, b: u64) { let _ = (a, b); } }
		",
	)?;
	for module in ["a", "a::b", "a::b::c", "short", "short::c", "shorter"] {
		let module = format!("aliases::{module}");
		let (output, report) = run(
			temp.path(),
			&["--rule", "swappable-arguments", "--module", &module],
		)?;
		assert!(output.status.success(), "{report}");
		assert_eq!(
			subjects(&report),
			["aliases::shorter::Kind::swap (a, b: u64)"]
		);
		let paths = report["findings"][0]["paths"].as_array().expect("paths");
		assert!(
			paths
				.iter()
				.any(|p| p.as_str().is_some_and(|p| p.starts_with(&module))),
			"{module}: {paths:?}"
		);
	}
	// A type is not a module.
	let (output, report) = run(
		temp.path(),
		&[
			"--rule",
			"swappable-arguments",
			"--module",
			"aliases::shorter::Kind",
		],
	)?;
	assert_eq!(output.status.code(), Some(2), "{report}");
	Ok(())
}

/// Two of the design rules find something here. The documentation rules do too,
/// but only if they are selected.
const TWO_RULES: &str = "//! Two rules.
pub struct Open {
	/// A number.
	pub x: u64,
	hidden: u64,
}
impl Open {
	pub fn set(&mut self, a: u64, b: u64) { self.x = a + b + self.hidden; }
}
";

#[test]
fn rules_are_selected_disabled_and_configured() -> Result<()> {
	let temp = tempfile::tempdir()?;
	package(temp.path(), "rules", TWO_RULES)?;
	let fields = ("private-fields", "info");
	let arguments = ("swappable-arguments", "info");
	for (flags, expected) in [
		(&[][..], &[fields, arguments][..]),
		(&["--rule", "private-fields"], &[fields]),
		(
			&["--rule", "private-fields", "--rule", "swappable-arguments"],
			&[fields, arguments],
		),
		(&["--severity", "private-fields=off"], &[arguments]),
		(
			&[
				"--rule",
				"private-fields",
				"--severity",
				"swappable-arguments=warning",
			],
			&[fields, ("swappable-arguments", "warning")],
		),
		// Added to the design rules.
		(
			&["--severity", "missing-docs=info"],
			&[("missing-docs", "info"), fields, arguments],
		),
	] {
		let (output, report) = run(temp.path(), flags)?;
		assert!(output.status.success(), "{report}");
		let found = report["findings"].as_array().expect("findings");
		let found: Vec<_> = found
			.iter()
			.map(|f| (f["rule"].as_str(), f["severity"].as_str()))
			.collect();
		let expected: Vec<_> = expected.iter().map(|(r, s)| (Some(*r), Some(*s))).collect();
		assert_eq!(found, expected, "{flags:?}");
	}
	Ok(())
}

#[test]
fn unused_items_are_those_of_packages_that_stay_here() -> Result<()> {
	let temp = tempfile::tempdir()?;
	package(temp.path(), "stays", "pub fn unused() {}\n")?;
	let (_, report) = run(temp.path(), &["--rule", "unused-items"])?;
	assert_eq!(report["findings"].as_array().expect("findings").len(), 0);
	let manifest = temp.path().join("Cargo.toml");
	let unpublished = fs::read_to_string(&manifest)? + "publish = false\n";
	fs::write(manifest, unpublished)?;
	let (_, report) = run(temp.path(), &["--rule", "unused-items"])?;
	assert_eq!(report["findings"][0]["subject"], "stays::unused");
	Ok(())
}

/// `alpha` uses `beta`, and `gamma` uses an item of `beta` through `alpha`.
#[test]
fn a_use_through_another_package_counts() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path();
	fixture(root)?;
	let manifest = |name: &str, dependency: &str| {
		format!(
			"[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\npublish=false\n[dependencies]\n{dependency}\n"
		)
	};
	write(
		root,
		"Cargo.toml",
		"[workspace]\nresolver='3'\nmembers=['*a']\n",
	)?;
	write(root, "beta/Cargo.toml", &manifest("beta", ""))?;
	write(
		root,
		"beta/src/lib.rs",
		"pub fn external() {}\npub fn unused() {}\n",
	)?;
	write(
		root,
		"gamma/Cargo.toml",
		&manifest("gamma", "alpha={path='../alpha'}"),
	)?;
	write(root, "gamma/src/lib.rs", "fn f() { alpha::external(); }\n")?;
	let locked = Command::new("cargo")
		.arg("generate-lockfile")
		.current_dir(root)
		.status()?;
	ensure!(locked.success());
	let (_, report) = run(root, &["-p", "beta", "--rule", "unused-items"])?;
	let findings = report["findings"].as_array().expect("findings");
	let subjects: Vec<_> = findings.iter().map(|f| f["subject"].as_str()).collect();
	assert_eq!(subjects, [Some("beta::unused")]);
	Ok(())
}

/// Only the tests of `alpha` use an item of `beta`.
#[test]
fn a_package_for_tests_is_used_by_tests() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path();
	fixture(root)?;
	let beta = root.join("beta/Cargo.toml");
	fs::write(&beta, fs::read_to_string(&beta)? + "publish = false\n")?;
	write(root, "alpha/src/lib.rs", "")?;
	write(
		root,
		"alpha/tests/a.rs",
		"fn f() { beta::external(1, 2); }\n",
	)?;
	let manifest = root.join("alpha/Cargo.toml");
	let needed = fs::read_to_string(&manifest)?;
	let for_tests = needed.replace("[dependencies]", "[dev-dependencies]");
	let arguments = ["-p", "beta", "--rule", "unused-items"];
	for (manifest_text, expected) in [
		(needed, &["beta::external (only in tests)"][..]),
		(for_tests, &[]),
	] {
		fs::write(&manifest, manifest_text)?;
		let (_, report) = run(root, &arguments)?;
		let findings = report["findings"].as_array().expect("findings");
		let subjects: Vec<_> = findings.iter().map(|f| f["subject"].as_str()).collect();
		let expected: Vec<_> = expected.iter().map(|subject| Some(*subject)).collect();
		assert_eq!(subjects, expected);
	}
	Ok(())
}

/// `Open` and its method are in different files.
#[test]
fn findings_show_declarations_and_select_the_parts_of_a_type() -> Result<()> {
	let temp = tempfile::tempdir()?;
	package(
		temp.path(),
		"declared",
		"//! Declared.
mod methods;
pub struct Open {
	/// A number.
	pub x: u64,
}
",
	)?;
	write(
		temp.path(),
		"src/methods.rs",
		"use crate::Open;
impl Open {
	pub fn set(
		&mut self,
		a: u64,
		b: u64,
	) -> u64 {
		self.x = a + b;
		self.x
	}
}
",
	)?;
	let (output, report) = run(temp.path(), &[])?;
	assert!(output.status.success(), "{report}");
	let findings = report["findings"].as_array().expect("findings");
	let declarations: Vec<_> = findings.iter().map(|f| f["declaration"].as_str()).collect();
	let open = "pub struct Open {\n\t/// A number.\n\tpub x: u64,\n}";
	let set = "pub fn set(\n\t&mut self,\n\ta: u64,\n\tb: u64,\n) -> u64";
	assert_eq!(declarations, [Some(open), Some(set)]);

	let docs = ["--rule", "missing-docs", "--file", "src/methods.rs"];
	let (output, report) = run(temp.path(), &docs)?;
	assert!(output.status.success(), "{report}");
	assert_eq!(subjects(&report), ["declared::Open"]);
	let finding = &report["findings"][0];
	assert_eq!(finding["file"], "src/lib.rs");
	assert_eq!(
		finding["items"],
		serde_json::json!([
			{"kind": "function", "name": "set", "file": "src/methods.rs", "line": 3}
		])
	);
	Ok(())
}

/// `alpha` uses `beta`. Its tests do too, and one file only has the same names.
#[test]
fn findings_list_the_files_of_other_packages_that_use_them() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	write(
		&root,
		"beta/src/lib.rs",
		"pub struct Limits;
impl Limits {
	pub fn between(low: u64, high: u64) -> Self { let _ = (low, high); Self }
	pub fn move_by(&self, low: u64, high: u64) { let _ = (low, high); }
}
pub fn external(first: u64, second: u64) { let _ = (first, second); }
fn inside() { external(1, 2); }
",
	)?;
	write(
		&root,
		"alpha/src/lib.rs",
		"mod other;
use beta::{
	Limits, external,
};
pub fn all() {
	// external
	external(1, 2);
	let limits = Limits::between(1, 2);
	limits.move_by(3, 4);
	external(3, 4);
}
",
	)?;
	write(
		&root,
		"alpha/src/other.rs",
		"fn external(only: u64) { let _ = only; }\n",
	)?;
	write(
		&root,
		"alpha/tests/uses.rs",
		"#[test]\nfn works() { beta::external(1, 2); }\n",
	)?;
	let (output, report) = run(&root, &["-p", "beta"])?;
	assert!(output.status.success(), "{report}");
	let callers = |subject: &str| {
		let mut findings = report["findings"].as_array().expect("findings").iter();
		let finding = findings.find(|f| f["subject"].as_str().is_some_and(|s| s.contains(subject)));
		finding.expect(subject)["callers"].clone()
	};
	let used = |file: &str, test: bool, lines: &[u32]| serde_json::json!({"package": "alpha", "file": file, "test": test, "lines": lines});
	assert_eq!(
		callers("external"),
		serde_json::json!([
			used("alpha/src/lib.rs", false, &[7, 10]),
			used("alpha/tests/uses.rs", true, &[2]),
		])
	);
	let library = |line| serde_json::json!([used("alpha/src/lib.rs", false, &[line])]);
	assert_eq!(callers("between"), library(8));
	assert_eq!(callers("move_by"), library(9));
	// Nothing depends on this one.
	let (_, report) = run(&root, &["-p", "alpha", "--severity", "missing-docs=info"])?;
	let findings = report["findings"].as_array().expect("findings");
	assert_ne!(findings, &[] as &[Value]);
	assert!(
		findings
			.iter()
			.all(|f| f["callers"] == serde_json::json!([]))
	);
	Ok(())
}

#[test]
fn text_report_shows_disabled_rules_and_the_outcome() -> Result<()> {
	let temp = tempfile::tempdir()?;
	package(temp.path(), "text", TWO_RULES)?;
	let text = |flags: &[&str]| -> Result<(Option<i32>, String)> {
		let output = Command::new(env!("CARGO_BIN_EXE_edd-api-review"))
			.arg("--workspace")
			.arg(temp.path())
			.args(flags)
			.output()?;
		Ok((output.status.code(), String::from_utf8(output.stdout)?))
	};
	let (code, report) = text(&["--severity", "untyped-json=off"])?;
	assert_eq!(code, Some(0));
	assert!(report.contains("private-fields: 1\n"), "{report}");
	assert!(report.contains("  [Info] src/lib.rs:2  text::Open (x)\n"));
	assert!(report.contains("untyped-json: off\n"));
	assert!(report.contains("missing-docs: off\n"));
	assert!(report.ends_with(
		"Checked 1 crates. Status: complete. Errors: 0. Other findings need review: 2. Accepted: 0.\n"
	));

	let (_, report) = text(&["--rule", "missing-docs"])?;
	assert!(report.contains("  [Info] src/lib.rs:2  text::Open (itself, set)\n"));

	let (code, report) = text(&["--severity", "private-fields=error"])?;
	assert_eq!(code, Some(1));
	assert!(report.contains("  [Error] src/lib.rs:2  text::Open (x)\n"));
	assert!(report.contains("untyped-json: 0\n"));
	assert!(report.ends_with(
		"Checked 1 crates. Status: violations. Errors: 1. Other findings need review: 1. Accepted: 0.\n"
	));

	let file = temp.path().join("accepted.toml");
	fs::write(
		&file,
		"[[accepted]]\nrule = 'private-fields'\nwhy = 'Checked.'\nsubjects = ['text::Open (x)', 'text::Gone (x)']\n",
	)?;
	let (code, report) = text(&["--accepted", file.to_str().expect("path")])?;
	assert_eq!(code, Some(0));
	assert!(report.contains("private-fields: 0 and 1 accepted\n"));
	assert!(!report.contains("  text::Open (x)\n"), "{report}");
	assert!(report.contains("Accepted, but no longer found:\n  private-fields  text::Gone (x)\n"));
	Ok(())
}

/// `fn_params_excessive_bools` is Clippy's nearest lint to `swappable-arguments`.
#[test]
fn clippy_and_the_custom_rule_do_not_report_the_same_function() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path();
	let many = "(a: bool, b: bool, c: bool, d: bool) { let _ = (a, b, c, d); }";
	package(
		root,
		"compare",
		&format!(
			"pub fn numbers(a: u64, b: u64) {{ let _ = (a, b); }}
pub fn three(a: bool, b: bool, c: bool) {{ let _ = (a, b, c); }}
pub fn four{many}
fn private{many}
pub extern \"C\" fn foreign{many}
pub fn mixed(a: bool, b: bool, c: bool, d: bool, e: u64, f: u64) {{ let _ = (a, b, c, d, e, f); }}
"
		),
	)?;
	let lint = "clippy::fn_params_excessive_bools";
	let output = Command::new("cargo")
		.args(["clippy", "--message-format=json", "--", "-W", lint])
		.current_dir(root)
		.output()?;
	ensure!(
		output.status.success(),
		"{}",
		String::from_utf8_lossy(&output.stderr)
	);
	let upstream: Vec<_> = String::from_utf8(output.stdout)?
		.lines()
		.filter_map(|line| serde_json::from_str::<Value>(line).ok())
		.filter(|v| v["message"]["code"]["code"] == lint)
		.filter_map(|v| v["message"]["spans"][0]["line_start"].as_u64())
		.collect();
	assert_eq!(upstream, [3, 4, 6]);

	let (output, custom) = run(root, &["--rule", "swappable-arguments"])?;
	assert!(output.status.success(), "{custom}");
	assert_eq!(
		subjects(&custom),
		[
			"compare::numbers (a, b: u64)",
			"compare::three (a, b: bool; b, c: bool)",
			"compare::foreign (a, b: bool; b, c: bool; c, d: bool)",
			// Only the numbers: Clippy has the `bool` arguments.
			"compare::mixed (e, f: u64)",
		]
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
	assert_eq!(subjects(&report), ["alpha::renamed", "alpha::hidden"]);
	Ok(())
}

/// All items of one macro call have the same source span.
#[test]
fn internal_items_are_told_apart_from_public_ones_of_the_same_macro() -> Result<()> {
	let temp = tempfile::tempdir()?;
	package(
		temp.path(),
		"calls",
		"//! Calls.
macro_rules! ids { ($($v:vis $n:ident),*) => { $($v struct $n(pub u64); impl $n { pub fn get(&self) -> u64 { self.0 } })* } }
ids!(pub Open, pub(crate) Closed);
mod hidden { pub enum Choice { Picked, Other } }
pub use hidden::Choice::Picked;
",
	)?;
	let (output, report) = run(temp.path(), &["--internal", "--rule", "missing-docs"])?;
	assert!(output.status.success(), "{report}");
	let findings = report["findings"].as_array().expect("findings");
	let found = |scope| {
		let found = findings.iter().filter(|f| f["scope"] == scope);
		let mut found: Vec<_> = found
			.map(|f| (f["subject"].as_str().expect("subject"), parts(f)))
			.collect();
		found.sort_unstable();
		found
	};
	assert_eq!(
		found("public"),
		[
			("calls::Open", vec!["itself", "0", "get"]),
			("calls::Picked", vec!["itself"]),
		]
	);
	assert_eq!(
		found("internal"),
		[
			("calls::Closed", vec!["itself", "0", "get"]),
			("calls::hidden", vec!["itself"]),
			("calls::hidden::Choice", vec!["itself", "Other"]),
			("calls::ids", vec!["itself"]),
		]
	);
	// The source has a macro call there, not a declaration.
	let open = findings.iter().find(|f| f["subject"] == "calls::Open");
	assert_eq!(open.expect("finding")["declaration"], Value::Null);
	Ok(())
}

#[test]
fn a_private_module_selects_the_public_items_written_in_it() -> Result<()> {
	let temp = tempfile::tempdir()?;
	package(
		temp.path(),
		"parts",
		"mod state {
			pub struct Shape;
			impl Shape { pub fn swap(&self, a: u64, b: u64) { let _ = (a, b); } fn helper(&self) {} }
		}
		pub use state::Shape as Form;
		pub fn elsewhere(a: u64, b: u64) { let _ = (a, b); }
		",
	)?;
	let rules = ["--rule", "missing-docs", "--rule", "swappable-arguments"];
	let scoped = [&["--module", "parts::state"][..], &rules].concat();
	let (output, report) = run(temp.path(), &scoped)?;
	assert_eq!(output.status.code(), Some(2), "{report}");

	let (output, report) = run(temp.path(), &[&["--internal"][..], &scoped].concat())?;
	assert!(output.status.success(), "{report}");
	assert_eq!(
		subjects(&report),
		[
			"parts::Form",
			"parts::Form::swap (a, b: u64)",
			"parts::state",
			"parts::state::Shape",
		]
	);
	assert_eq!(parts(&report["findings"][0]), ["itself", "swap"]);
	assert_eq!(parts(&report["findings"][3]), ["helper"]);
	// The private path selects, but callers cannot use it.
	assert_eq!(report["findings"][0]["scope"], "public");
	assert_eq!(
		report["findings"][0]["paths"],
		serde_json::json!(["parts::Form"])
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

#[test]
fn accepted_findings_are_no_errors_and_stale_entries_are_listed() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	let group = |rule: &str, subject: &str| {
		format!(
			"[[accepted]]\nrule = '{rule}'\nwhy = 'Checked.'\nsubjects = [\"\"\"{subject}\"\"\"]\n"
		)
	};
	let rule = [
		"--rule",
		"swappable-arguments",
		"--severity",
		"swappable-arguments=error",
	];
	let (_, report) = run(&root, &rule)?;
	let [first, second] = subjects(&report)[..] else {
		anyhow::bail!("{report}");
	};
	let file = root.join("accepted.toml");
	let flags = |more: &[&'static str]| {
		let mut flags = rule.to_vec();
		flags.extend(["--accepted", file.to_str().expect("path")]);
		flags.extend(more);
		flags.into_iter().map(str::to_owned).collect::<Vec<_>>()
	};
	let review = |more: &[&'static str]| {
		let flags = flags(more);
		run(&root, &flags.iter().map(String::as_str).collect::<Vec<_>>())
	};

	let entries = [
		group("swappable-arguments", first),
		group("swappable-arguments", "alpha::gone"),
		group("swappable-arguments", "gamma::gone"),
		// This rule is not part of the review.
		group("text-values", "alpha::Gone (kind)"),
	];
	fs::write(&file, entries.concat())?;
	let (output, report) = review(&[])?;
	assert_eq!(output.status.code(), Some(1), "{report}");
	assert_eq!(report["findings"][0]["accepted"]["why"], "Checked.");
	assert_eq!(report["findings"][1]["accepted"], Value::Null);
	let stale = |names: &[&str]| {
		let entry = |name| serde_json::json!({"rule": "swappable-arguments", "subject": name});
		names.iter().map(entry).collect::<Value>()
	};
	// No library is called `gamma`, so a review of all of them would have found it.
	assert_eq!(report["unmatched"], stale(&["alpha::gone", "gamma::gone"]));
	let (_, report) = review(&["-p", "alpha"])?;
	assert_eq!(report["unmatched"], stale(&["alpha::gone"]));

	let entries = [first, second].map(|subject| group("swappable-arguments", subject));
	fs::write(&file, entries.concat())?;
	let (output, report) = review(&[])?;
	assert!(output.status.success(), "{report}");
	assert_eq!(report["status"], "complete");
	assert_eq!(report["unmatched"], serde_json::json!([]));
	// The entry of `beta` can't match here.
	let (_, report) = review(&["--module", "alpha::outer"])?;
	assert_eq!(report["unmatched"], serde_json::json!([]));

	fs::write(&file, group("swappable-argument", first))?;
	let (output, report) = review(&[])?;
	assert_eq!(output.status.code(), Some(2));
	assert_eq!(report["status"], "failed");
	Ok(())
}

#[test]
fn a_check_fails_on_unjudged_findings_and_on_stale_entries() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	let file = root.join("accepted.toml");
	let accepted = file.to_str().expect("path");
	let rule = ["--rule", "swappable-arguments", "--accepted", accepted];
	let accept = |subjects: &[&str]| {
		let entry = "[[accepted]]\nrule = 'swappable-arguments'\nwhy = 'Checked.'\n";
		fs::write(&file, format!("{entry}subjects = {subjects:?}\n"))
	};
	accept(&["alpha::gone"])?;
	let (_, report) = run(&root, &rule)?;
	let [first, second] = subjects(&report)[..] else {
		anyhow::bail!("{report}");
	};
	for (entries, code, status) in [
		(&[first, second][..], 0, "complete"),
		(&[first], 1, "violations"),
		(&[first, second, "alpha::gone"], 1, "violations"),
	] {
		accept(entries)?;
		let (output, report) = run(&root, &[&rule[..], &["--check"]].concat())?;
		assert_eq!(output.status.code(), Some(code), "{report}");
		assert_eq!(report["status"], status);
	}
	Ok(())
}

/// Another package can switch on a feature that decides whether there is a finding.
#[test]
fn a_package_alone_has_the_features_that_the_workspace_gives_it() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	write(
		&root,
		"alpha/Cargo.toml",
		"[package]\nname='alpha'\nversion='0.1.0'\nedition='2024'\n[dependencies]\nbeta={path='../beta',features=['extra']}
[dev-dependencies]\nbeta={path='../beta',features=['tested']}\n",
	)?;
	write(
		&root,
		"beta/Cargo.toml",
		"[package]\nname='beta'\nversion='0.1.0'\nedition='2024'\n[features]\nextra=[]\ntested=[]\nunused=[]\n[dependencies]\ngamma={path='../gamma'}\n",
	)?;
	// Cargo shows a package with dependencies only once, and marks it from then on.
	package(&root.join("gamma"), "gamma", "")?;
	write(
		&root,
		"Cargo.toml",
		"[workspace]\nresolver='3'\nmembers=['alpha','beta','gamma']\n",
	)?;
	write(
		&root,
		"beta/src/lib.rs",
		"#[cfg(feature = \"extra\")]\npub fn external(first: u64, second: u64) { let _ = (first, second); }
#[cfg(feature = \"unused\")]\npub fn unused(first: u64, second: u64) { let _ = (first, second); }
#[cfg(feature = \"tested\")]\npub fn tested(first: u64, second: u64) { let _ = (first, second); }\n",
	)?;
	let flags = ["-p", "beta", "--rule", "swappable-arguments"];
	// Continuous integration often asks for colors, also in text that a program reads.
	for color in ["never", "always"] {
		let (output, report) = run_with_env(&root, &flags, &[("CARGO_TERM_COLOR", color)])?;
		assert!(output.status.success(), "{report}");
		assert_eq!(subjects(&report), ["beta::external (first, second: u64)"]);
	}
	Ok(())
}

/// The first resolver of Cargo can't name the features of the root package.
#[test]
fn a_root_package_with_the_first_resolver_can_have_features() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let source = "#[cfg(feature = \"extra\")]\npub fn swap(first: u64, second: u64) { let _ = (first, second); }\n";
	package(temp.path(), "old", source)?;
	write(
		temp.path(),
		"Cargo.toml",
		"[package]\nname='old'\nversion='0.1.0'\nedition='2018'\n[features]\ndefault=['extra']\nextra=[]\n",
	)?;
	let (output, report) = run(temp.path(), &["--rule", "swappable-arguments"])?;
	assert!(output.status.success(), "{report}");
	assert_eq!(subjects(&report), ["old::swap (first, second: u64)"]);
	Ok(())
}

#[test]
fn enums_with_the_same_names_are_found_in_several_libraries() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let root = temp.path().join("workspace");
	fixture(&root)?;
	write(
		&root,
		"alpha/src/lib.rs",
		"pub enum Tier { Body, System }\npub enum Data { Body(u8), System }\n",
	)?;
	write(
		&root,
		"beta/src/lib.rs",
		"pub enum Level { System, Body, Galaxy }\npub enum Other { System, Station }\nenum Kept { Body, System }\n",
	)?;
	let rule = ["--rule", "repeated-enums"];
	let (output, report) = run(&root, &rule)?;
	assert!(output.status.success(), "{report}");
	assert_eq!(subjects(&report), ["beta::Level (like alpha::Tier)"]);
	let (_, report) = run(&root, &[&rule[..], &["--internal"]].concat())?;
	assert_eq!(
		subjects(&report),
		[
			"beta::Level (like alpha::Tier)",
			"beta::Level (like beta::Kept)",
			"beta::Kept (like alpha::Tier)",
		]
	);
	// Alone, a library has less to be compared with, which does not make an entry stale.
	let file = root.join("accepted.toml");
	fs::write(
		&file,
		"[[accepted]]\nrule = 'repeated-enums'\nwhy = 'Checked.'\nsubjects = ['beta::Level (like alpha::Tier)', 'beta::Gone (like alpha::Tier)']\n",
	)?;
	let accepted = ["--internal", "--accepted", file.to_str().expect("path")];
	let review = |more: &[&str]| run(&root, &[&rule[..], &accepted, more].concat());
	let (_, report) = review(&["-p", "beta"])?;
	assert_eq!(subjects(&report), ["beta::Level (like beta::Kept)"]);
	assert_eq!(report["unmatched"], serde_json::json!([]));
	let (_, report) = review(&[])?;
	assert_eq!(
		report["unmatched"][0]["subject"],
		"beta::Gone (like alpha::Tier)"
	);
	assert_eq!(report["unmatched"][1], Value::Null);
	Ok(())
}
