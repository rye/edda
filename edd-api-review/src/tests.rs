//! Each rule against the real description of `fixtures/sample.rs`.
use crate::{
	api::{Api, parse},
	rule::{
		Rule,
		docs::{Inventory, coverage},
	},
	workspace::{ALLOW_UNSTABLE, RUSTDOC_FLAGS},
};
use anyhow::{Result, ensure};
use rustdoc_types::FORMAT_VERSION;
use std::{path::Path, process::Command};

fn sample_description(internal: bool) -> Result<Vec<u8>> {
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
	let mut args = [&["sample.rs", &stub], &RUSTDOC_FLAGS[..]].concat();
	if internal {
		args.push("--document-private-items");
	}
	run("rustdoc", &args)?;
	Ok(std::fs::read(output.path().join("sample.json"))?)
}

fn sample() -> Result<Api> {
	Api::new(parse(&sample_description(false)?)?)
}

fn found(rule: Rule) -> Result<Vec<String>> {
	let api = sample()?;
	let mut findings = rule.check(&api, &Inventory::new(&api, None));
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
	let error = parse(other.as_bytes()).err().map(|error| error.to_string());
	assert!(error.is_some_and(|error| error.contains("expected rustdoc JSON format")));
}

#[test]
fn generated_finding_does_not_invent_a_source_location() -> Result<()> {
	let mut description: serde_json::Value = serde_json::from_slice(&sample_description(false)?)?;
	let item = description["index"]
		.as_object_mut()
		.expect("index")
		.values_mut()
		.find(|item| item["name"] == "direct")
		.expect("direct");
	item["span"] = serde_json::Value::Null;
	let api = Api::new(parse(&serde_json::to_vec(&description)?)?)?;
	let inventory = Inventory::new(&api, None);
	let findings = Rule::UntypedJson.check(&api, &inventory);
	let direct = findings
		.iter()
		.find(|finding| finding.subject == "sample::direct")
		.expect("direct finding");
	assert_eq!(direct.file, "(generated)");
	assert_eq!(direct.line, 0);
	assert_eq!(api.paths(direct.item), ["sample::direct"]);
	assert!(
		!Rule::MissingDocs
			.check(&api, &inventory)
			.iter()
			.any(|finding| finding.item == direct.item)
	);
	Ok(())
}

#[test]
fn documentation_inventory_distinguishes_public_and_internal() -> Result<()> {
	let public = sample()?;
	let private = parse(&sample_description(true)?)?;
	let inventory = Inventory::new(&public, Some(&private));
	let docs = inventory.check(Rule::MissingDocs);
	let has = |name: &str, scope| {
		docs.iter()
			.any(|f| f.scope == scope && f.paths.iter().any(|p| p.ends_with(name)))
	};
	assert!(has("documentary::undocumented", "public"));
	assert!(has("Record::exposed", "public"));
	assert!(has("Variant::One::field", "public"));
	assert!(has("Variant::Two::0", "public"));
	assert!(has("Contract::operation", "public"));
	assert!(has("Contract::Output", "public"));
	assert!(has("Contract::VALUE", "public"));
	assert!(has("documentary::helper", "internal"));
	assert!(has("Record::hidden", "internal"));
	assert!(has("undocumented_module", "internal"));
	assert!(has("undocumented_module::internal_only", "internal"));
	assert!(!has("documentary::documented", "public"));
	assert!(!has("documentary", "public"));
	assert!(!has("Record::operation", "public"));
	assert!(!has("Record::fmt", "internal"));
	assert!(!has("Record::exposed", "internal"));
	let records = docs
		.iter()
		.filter(|f| f.paths.iter().any(|p| p.ends_with("documentary::Record")))
		.collect::<Vec<_>>();
	assert_eq!(records.len(), 1);
	assert!(
		records[0]
			.paths
			.iter()
			.any(|p| p.ends_with("documentary::Alias"))
	);
	let examples = inventory.check(Rule::MissingExamples);
	assert!(examples.iter().any(|f| f.subject.ends_with("text_example")));
	assert!(
		examples
			.iter()
			.any(|f| f.subject.ends_with("ignored_example"))
	);
	assert!(
		!examples
			.iter()
			.any(|f| f.subject.ends_with("documented") && !f.subject.ends_with("undocumented"))
	);
	assert!(examples.iter().any(|f| f.kind == Some("crate")));
	assert!(
		!examples
			.iter()
			.any(|f| f.kind == Some("field") || f.kind == Some("variant"))
	);
	Ok(())
}

#[test]
fn prose_and_examples_are_told_apart_by_their_fences() {
	let fence = |tags: &str| format!("```{tags}\nf();\n```");
	for tags in [
		"",
		"rust",
		"no_run",
		"should_panic,edition2024",
		"standalone_crate",
		"text,rust",
	] {
		assert_eq!(coverage(&fence(tags)), (false, true), "{tags}");
	}
	for tags in [
		"text",
		"ignore",
		"rust,ignore-windows",
		"compile_fail",
		"text,no_run",
	] {
		assert_eq!(coverage(&fence(tags)), (false, false), "{tags}");
	}
	assert_eq!(coverage("```f()``` starts this line."), (true, false));
	assert_eq!(coverage("```f()``` first.\n\n```\nf();\n```"), (true, true));
	assert_eq!(coverage("~~~rust\n```\n~~~"), (false, true));
	assert_eq!(coverage("```\n```"), (false, false));
	assert_eq!(coverage(""), (false, false));
}
