//! Each rule against the real description of `fixtures/sample.rs`.
use crate::{
	api::{Api, parse},
	comparisons::Comparisons,
	rule::{
		Finding, Library, Rule,
		docs::{Inventory, coverage, has_summary},
		repeated_enums::Enums,
		source,
	},
	uses::Uses,
	workspace::{ALLOW_UNSTABLE, RUSTDOC_FLAGS},
};
use anyhow::{Result, ensure};
use rustdoc_types::FORMAT_VERSION;
use std::{
	env::consts::{DLL_PREFIX, DLL_SUFFIX},
	path::Path,
	process::Command,
};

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
	run("rustc", &["--crate-type=proc-macro", "derive.rs"])?;
	let stub = |name: &str, file: &str| {
		let file = output.path().join(file);
		format!("--extern={name}={}", file.display())
	};
	let json = stub("serde_json", "libserde_json.rlib");
	let derive = stub("derive", &format!("{DLL_PREFIX}derive{DLL_SUFFIX}"));
	let mut args = [&["sample.rs", &json, &derive], &RUSTDOC_FLAGS[..]].concat();
	if internal {
		args.push("--document-private-items");
	}
	run("rustdoc", &args)?;
	Ok(std::fs::read(output.path().join("sample.json"))?)
}

fn sample() -> Result<Api> {
	Api::new(parse(&sample_description(false)?)?)
}

/// Code that uses the sample.
fn compared() -> Comparisons {
	Comparisons::of_text(
		"user.rs",
		"if job.priority.as_deref() == Some(\"high\") && event.name == \"start\" {}",
	)
}

fn check<'a>(rule: Rule, api: &'a Api, inventory: &Inventory<'a>) -> Vec<Finding<'a>> {
	let mut enums = Enums::default();
	enums.add(inventory);
	rule.check(&Library {
		enums: &enums,
		api,
		inventory,
		comparisons: &compared(),
		uses: &Uses::of_text(
			"wait(1);\nlet queue = Queue;\n#[cfg(test)]\nmod tests {\n\tsleep(1);\n}",
		),
	})
}

fn found(rule: Rule) -> Result<Vec<String>> {
	let api = sample()?;
	let inventory = Inventory::new(&api, None);
	let mut findings = check(rule, &api, &inventory);
	findings.sort_by(|a, b| a.subject.cmp(&b.subject));
	Ok(findings.iter().map(place).collect())
}

fn place(finding: &Finding<'_>) -> String {
	let (file, line) = source(finding.item).expect("source");
	format!("{}:{line}  {}", file.display(), finding.subject)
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
			"sample.rs:141  sample::carried::Answer (Raw::json)",
			"sample.rs:128  sample::carried::Found (rows)",
			"sample.rs:146  sample::carried::Rows",
			"sample.rs:54  sample::direct",
			"sample.rs:60  sample::iterator",
			"sample.rs:57  sample::nested",
		]
	);
	Ok(())
}

#[test]
fn a_type_with_json_is_one_finding_with_every_function_that_returns_it() -> Result<()> {
	let api = sample()?;
	let inventory = Inventory::new(&api, None);
	let findings = check(Rule::UntypedJson, &api, &inventory);
	let returned_by = |subject: &str| {
		let subject = format!("sample::carried::{subject}");
		let finding = findings.iter().find(|finding| finding.subject == subject);
		&finding.expect("finding").returned_by
	};
	assert_eq!(
		*returned_by("Found (rows)"),
		[
			"sample::carried::Found::empty",
			"sample::carried::answer",
			"sample::carried::find",
			"sample::carried::page",
		]
	);
	assert_eq!(
		*returned_by("Answer (Raw::json)"),
		["sample::carried::answer"]
	);
	assert_eq!(*returned_by("Rows"), ["sample::carried::rows"]);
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
fn text_values_have_such_a_name_or_are_compared() -> Result<()> {
	assert_eq!(
		found(Rule::TextValues)?,
		[
			"sample.rs:185  sample::plain::Event (Moved::last_state)",
			"sample.rs:177  sample::plain::Job (state, priority)",
			"sample.rs:192  sample::plain::finish (state)"
		]
	);
	let public = sample()?;
	let private = parse(&sample_description(true)?)?;
	let inventory = Inventory::new(&public, Some(&private));
	let findings = check(Rule::TextValues, &public, &inventory);
	let internal = findings.iter().filter(|f| f.scope == "internal");
	assert_eq!(
		internal.map(place).collect::<Vec<_>>(),
		[
			"sample.rs:177  sample::plain::Job (phase)",
			"sample.rs:189  sample::plain::Private (kind)"
		]
	);
	let job = findings
		.iter()
		.find(|f| f.subject.ends_with("Job (state, priority)"));
	assert_eq!(job.expect("job").compared_in.len(), 1);
	Ok(())
}

#[test]
fn closed_values_have_no_place_for_an_unknown_name() -> Result<()> {
	assert_eq!(
		found(Rule::ClosedValues)?,
		["sample.rs:244  sample::read::Closed"]
	);
	let public = sample()?;
	let private = parse(&sample_description(true)?)?;
	let inventory = Inventory::new(&public, Some(&private));
	let findings = check(Rule::ClosedValues, &public, &inventory);
	let internal = findings.iter().filter(|f| f.scope == "internal");
	assert_eq!(
		internal.map(place).collect::<Vec<_>>(),
		["sample.rs:250  sample::read::PrivateClosed"]
	);
	Ok(())
}

#[test]
fn switches_are_bools_that_are_no_property() -> Result<()> {
	assert_eq!(
		found(Rule::SwitchArguments)?,
		[
			"sample.rs:200  sample::plain::Queue::run (dry_run)",
			"sample.rs:199  sample::plain::Queue::set_limit (force)",
			"sample.rs:202  sample::plain::check (strict)"
		]
	);
	Ok(())
}

#[test]
fn plain_durations_have_a_unit_in_their_name() -> Result<()> {
	assert_eq!(
		found(Rule::PlainDurations)?,
		["sample.rs:207  sample::plain::wait (timeout_ms, max_seconds)"]
	);
	Ok(())
}

#[test]
fn unnamed_parts_are_numbers_or_alike_or_many() -> Result<()> {
	assert_eq!(
		found(Rule::UnnamedParts)?,
		[
			"sample.rs:300  sample::tuples::Cell",
			"sample.rs:302  sample::tuples::Reach::reach (returns)",
			"sample.rs:295  sample::tuples::Seen (first)",
			"sample.rs:305  sample::tuples::lifetimes (pair)",
			"sample.rs:291  sample::tuples::numbers (ends)",
			"sample.rs:285  sample::tuples::range (returns)",
			"sample.rs:288  sample::tuples::three (returns)"
		]
	);
	Ok(())
}

#[test]
fn enums_of_plain_names_can_be_copied_and_compared() -> Result<()> {
	let found = found(Rule::EnumTraits)?;
	let values = found
		.iter()
		.filter(|finding| finding.contains("::values::"));
	assert_eq!(
		values.collect::<Vec<_>>(),
		[
			"sample.rs:318  sample::values::Neither (Copy, Eq)",
			"sample.rs:315  sample::values::NotCopy (Copy)"
		]
	);
	Ok(())
}

#[test]
fn only_text_is_a_summary() {
	let long = "word ".repeat(50);
	for docs in [
		"Text.",
		"\n  Text.",
		"```f()``` starts this line.",
		"#[serde(default)] is set.",
		"|x| x + 1 is the default.",
		"3.5 is the limit.",
		"One of:\n- a\n- b",
	] {
		assert!(has_summary(docs, "function"), "{docs}");
	}
	for block in [
		"# Heading",
		"#",
		"- list",
		"* list",
		"+ list",
		"1. list",
		"2) list",
		"> quote",
		"| a | b |",
		"```\nf();\n```",
		"~~~",
		"<!-- comment -->",
		"![image](i.png)",
		"[![badge](b.svg)](l)",
	] {
		assert!(!has_summary(block, "function"), "{block}");
		// It also ends the paragraph before it, which stays short.
		assert!(
			has_summary(&format!("Text.\n{block}\n{long}"), "function"),
			"{block}"
		);
	}
	assert!(!has_summary("    code();", "function"));
	assert!(!has_summary("", "function"));
	assert!(!has_summary(&long, "function"));
	assert!(!has_summary(
		&format!("Text.\n#[attribute]\n{long}"),
		"function"
	));
	assert!(has_summary(&long, "field"));
}

#[test]
fn summaries_are_short_text_before_anything_else() -> Result<()> {
	let api = sample()?;
	let inventory = Inventory::new(&api, None);
	let findings = check(Rule::MissingSummaries, &api, &inventory);
	let parts = findings.iter().flat_map(|finding| {
		let subject = finding.subject.as_str();
		finding
			.items
			.iter()
			.map(move |part| (subject, part.name.as_deref()))
	});
	assert_eq!(
		parts.collect::<Vec<_>>(),
		[
			("sample::summaries::heading", None),
			("sample::summaries::Parts", Some("list")),
			("sample::summaries::Parts", Some("long_text")),
		]
	);
	Ok(())
}

#[test]
fn weak_errors_do_not_implement_error() -> Result<()> {
	assert_eq!(
		found(Rule::WeakErrors)?,
		[
			"sample.rs:156  sample::carried::find (())",
			"sample.rs:57  sample::nested (())",
			"sample.rs:223  sample::plain::plain_error (Plain)",
			"sample.rs:220  sample::plain::text_error (text)"
		]
	);
	Ok(())
}

#[test]
fn glob_reexports_are_of_modules() -> Result<()> {
	let api = sample()?;
	let inventory = Inventory::new(&api, None);
	let findings = check(Rule::GlobReexports, &api, &inventory);
	assert_eq!(
		findings[0].paths,
		["sample::glob", "sample::plain::other_glob"]
	);
	assert_eq!(
		found(Rule::GlobReexports)?,
		["sample.rs:30  sample::glob (inner::*)"]
	);
	Ok(())
}

#[test]
fn foreign_reexports_are_of_items_of_other_crates() -> Result<()> {
	assert_eq!(
		found(Rule::ForeignReexports)?,
		[
			"sample.rs:376  sample::foreign::Json (serde_json)",
			"sample.rs:376  sample::foreign::Map (serde_json)"
		]
	);
	Ok(())
}

#[test]
fn several_paths_lead_to_an_item_of_the_crate() -> Result<()> {
	// The items in `glob` are not reported again for the second path of the module.
	assert_eq!(
		found(Rule::SeveralPaths)?,
		[
			"sample.rs:100  sample::documentary::Record",
			"sample.rs:24  sample::glob"
		]
	);
	Ok(())
}

#[test]
fn a_type_with_a_part_that_stays_on_its_thread_is_not_send() -> Result<()> {
	assert_eq!(
		found(Rule::NotSend)?,
		[
			"sample.rs:384  sample::threads::Inside",
			"sample.rs:381  sample::threads::Local"
		]
	);
	Ok(())
}

#[test]
fn unused_items_are_named_nowhere_or_only_in_tests() -> Result<()> {
	let found = found(Rule::UnusedItems)?;
	let has = |name: &str| found.iter().any(|finding| finding.ends_with(name));
	assert!(has("sample::plain::Job"));
	assert!(has("sample::plain::Queue::run"));
	assert!(has("sample::plain::sleep (only in tests)"));
	assert!(!has("sample::plain::Queue"));
	assert!(!has("sample::plain::wait"));
	assert!(!has("sample::read::JsonSchema"));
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
	let findings = check(Rule::UntypedJson, &api, &inventory);
	let direct = findings
		.iter()
		.find(|finding| finding.subject == "sample::direct")
		.expect("direct finding");
	assert_eq!(source(direct.item), None);
	assert_eq!(api.paths(direct.item.id), ["sample::direct"]);
	assert!(
		!check(Rule::MissingDocs, &api, &inventory)
			.iter()
			.flat_map(|finding| &finding.items)
			.any(|part| part.item.id == direct.item.id)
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
			.filter(|f| f.scope == scope)
			.flat_map(|f| &f.items)
			.any(|part| part.paths.iter().any(|p| p.ends_with(name)))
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
		.filter(|f| f.scope == "public")
		.filter(|f| f.paths.iter().any(|p| p.ends_with("documentary::Record")))
		.collect::<Vec<_>>();
	assert_eq!(records.len(), 1);
	let names = |finding: &Finding<'_>| -> Vec<_> {
		let parts = finding.items.iter();
		parts
			.map(|part| part.name.clone().unwrap_or_default())
			.collect()
	};
	assert_eq!(names(records[0]), ["", "exposed"]);
	let variant = docs.iter().find(|f| f.subject.ends_with("::Variant"));
	assert_eq!(
		names(variant.expect("variant")),
		["", "One", "One::field", "Two", "Two::0"]
	);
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
