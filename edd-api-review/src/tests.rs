//! Each rule against the real description of `fixtures/sample.rs`.
use crate::{
	api::Api,
	rule::Rule,
	workspace::{ALLOW_UNSTABLE, RUSTDOC_FLAGS},
};
use anyhow::{Result, ensure};
use rustdoc_types::FORMAT_VERSION;
use std::{path::Path, process::Command};

fn sample() -> Result<Api> {
	let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
	let output = tempfile::tempdir()?;
	let run = |program: &str, arguments: &[&str]| -> Result<()> {
		let status = Command::new(program)
			.args(arguments)
			.arg("--edition=2024")
			.arg("--out-dir")
			.arg(output.path())
			.current_dir(&fixtures)
			.env(ALLOW_UNSTABLE.0, ALLOW_UNSTABLE.1)
			.status()?;
		ensure!(status.success(), "{program} {arguments:?} failed");
		Ok(())
	};
	run("rustc", &["--crate-type=rlib", "serde_json.rs"])?;
	let stub = output.path().join("libserde_json.rlib");
	let stub = format!("--extern=serde_json={}", stub.display());
	run(
		"rustdoc",
		&[&["sample.rs", &stub], &RUSTDOC_FLAGS[..]].concat(),
	)?;
	Api::read(&output.path().join("sample.json"))
}

fn found(rule: Rule) -> Result<Vec<String>> {
	let mut findings = rule.check(&sample()?);
	findings.sort();
	Ok(findings.iter().map(ToString::to_string).collect())
}

#[test]
fn public_fields_need_a_public_method_that_changes_the_type() -> Result<()> {
	assert_eq!(
		found(Rule::PrivateFields)?,
		[
			"sample.rs:5  sample::Renamed (count)",
			"sample.rs:49  sample::Tuple (0)"
		]
	);
	Ok(())
}

#[test]
fn json_is_found_at_any_depth_of_a_returned_type() -> Result<()> {
	assert_eq!(
		found(Rule::UntypedJson)?,
		[
			"sample.rs:39  sample::ReadOnly::json",
			"sample.rs:63  sample::callback",
			"sample.rs:54  sample::direct",
			"sample.rs:60  sample::iterator",
			"sample.rs:57  sample::nested",
		]
	);
	Ok(())
}

#[test]
fn swappable_arguments_are_neighbors_of_one_plain_type() -> Result<()> {
	assert_eq!(
		found(Rule::SwappableArguments)?,
		[
			"sample.rs:18  sample::facade::reexported (left, right: u8)",
			"sample.rs:28  sample::glob::swapped (a, b: &str)",
			"sample.rs:71  sample::strings (a, b: String)",
		]
	);
	Ok(())
}

#[test]
fn another_format_is_refused_before_its_items_are_read() {
	let other = format!(r#"{{"format_version":{}}}"#, FORMAT_VERSION + 1);
	let error = Api::parse(other.as_bytes())
		.err()
		.map(|error| error.to_string());
	assert!(error.is_some_and(|error| error.contains("expected rustdoc JSON format")));
}
