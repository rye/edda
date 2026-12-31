//! Reports what callers of a Rust library may find hard to use, or undocumented.
//!
//! It reviews the libraries of a Cargo workspace. For that it lets `rustdoc` describe
//! their public items as JSON, and applies a list of **rules**. A rule finds, for
//! example, a function with two neighboring `bool` arguments, a public field that a
//! method also changes, or an item that nothing uses. A **finding** names an item and the
//! rule. The tool can't know whether it is a real problem, so a person decides: change
//! the code, or write down in a file why it stays.
//!
//! It runs no code of the libraries except what building them needs. The same input gives
//! the same report.
//!
//! ```text
//! cargo run -p edd-api-review -- --workspace /path/to/workspace
//! cargo run -p edd-api-review -- --package example --rule missing-docs
//! cargo run -p edd-api-review -- --accepted accepted.toml --check
//! ```
//!
//! The last form is for continuous integration. It fails if a finding is not in the file,
//! or if the file has an entry that no longer matches.
//!
//! The file `README.md` of this crate lists the rules, the format of the file and of the
//! JSON report, the exit codes, and the version of Rust that is needed.
mod accepted;
mod api;
mod callers;
mod comparisons;
mod declaration;
mod rule;
#[cfg(test)]
mod tests;
mod uses;
mod workspace;

use accepted::{Accepted, Reason};
use anyhow::{Context, Result, ensure};
use api::Api;
use callers::{Caller, Dependents};
use clap::{Parser, ValueEnum};
use comparisons::Comparisons;
use rule::{
	Finding, Library, Rule,
	docs::{self, Inventory},
	repeated_enums::Enums,
	source,
};
use rustdoc_types::{Crate, Item};
use serde::Serialize;
use std::{
	collections::BTreeMap,
	path::{Path, PathBuf},
	process::ExitCode,
};
use uses::Uses;
use workspace::{Description, Workspace};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
enum Severity {
	Off,
	Info,
	Warning,
	Error,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Format {
	Text,
	Json,
}

/// The format of the JSON report.
const VERSION: u32 = 2;

/// Report what callers of a Rust library may find hard to use, or undocumented.
#[derive(Parser)]
struct Cli {
	/// Directory of the Cargo workspace to review.
	#[arg(long, default_value = ".")]
	workspace: PathBuf,
	/// Review only this package, instead of all with a library. May be repeated.
	#[arg(short, long = "package")]
	packages: Vec<String>,
	/// Review only this public module, written as `package::module[::nested]`. May be
	/// repeated. With `--internal`, it can also be a private module.
	#[arg(long)]
	module: Vec<String>,
	/// Review only what this source file defines. The path begins at the workspace. May be
	/// repeated.
	#[arg(long)]
	file: Vec<PathBuf>,
	/// Print the report as text for people, or as JSON for programs.
	#[arg(long, value_enum, default_value = "text")]
	format: Format,
	/// Apply this rule, instead of the default ones. May be repeated. README.md lists all rules.
	#[arg(long)]
	rule: Vec<String>,
	/// Set the severity of a rule, as RULE=off|info|warning|error. All but `off` also switch
	/// the rule on. The program fails if a finding has `error` and is not in the file of
	/// `--accepted`. May be repeated.
	#[arg(long)]
	severity: Vec<String>,
	/// Also review items that are not public, with the rules `text-values`, `closed-values`,
	/// `repeated-enums` and `missing-docs`.
	#[arg(long)]
	internal: bool,
	/// TOML file with findings that stay as they are, and why.
	#[arg(long, value_name = "FILE")]
	accepted: Option<PathBuf>,
	/// Fail unless every finding is accepted and every accepted entry is still found.
	#[arg(long)]
	check: bool,
}

#[derive(Serialize)]
struct Report {
	version: u32,
	status: &'static str,
	toolchain: String,
	packages: Vec<AnalyzedPackage>,
	scope: Scope,
	policy: BTreeMap<String, Severity>,
	findings: Vec<Diagnostic>,
	/// Accepted findings that are no longer there.
	unmatched: Vec<Unmatched>,
}

#[derive(Serialize)]
struct Unmatched {
	rule: &'static str,
	subject: String,
}

#[derive(Serialize)]
struct Scope {
	packages: Vec<String>,
	modules: Vec<String>,
	files: Vec<PathBuf>,
	internal: bool,
}

#[derive(Serialize)]
struct AnalyzedPackage {
	package: String,
	target: String,
	features: &'static str,
}

#[derive(Serialize)]
struct Diagnostic {
	package: String,
	rule: &'static str,
	backend: &'static str,
	severity: Severity,
	paths: Vec<String>,
	file: Option<PathBuf>,
	line: Option<usize>,
	subject: String,
	/// The type, or the function without its body, as the source has it.
	declaration: Option<String>,
	explanation: &'static str,
	kind: Option<&'static str>,
	scope: &'static str,
	/// For a type with JSON in it, the public functions that return it.
	returned_by: Vec<String>,
	/// For text that code compares with literals, where it does.
	compared_in: Vec<Caller>,
	/// For a design rule, where other packages of the workspace seem to use it.
	callers: Vec<Caller>,
	/// For a documentation rule, what lacks it.
	items: Vec<Part>,
	/// Why the project leaves it as it is, if it was judged.
	accepted: Option<Reason>,
}

/// An item without documentation: the subject of its finding, or a part of it.
#[derive(Serialize)]
struct Part {
	kind: &'static str,
	/// Its path below the subject. Null for the subject itself.
	name: Option<String>,
	file: Option<PathBuf>,
	line: Option<usize>,
}

fn rule_policy(cli: &Cli) -> Result<BTreeMap<String, Severity>> {
	let mut policy = Rule::ALL
		.into_iter()
		.map(|rule| {
			let name = rule.name();
			(
				name.to_owned(),
				if (cli.rule.is_empty() && rule.runs_by_default())
					|| cli.rule.iter().any(|r| r == name)
				{
					Severity::Info
				} else {
					Severity::Off
				},
			)
		})
		.collect::<BTreeMap<_, _>>();
	for name in &cli.rule {
		ensure!(policy.contains_key(name), "unknown rule {name}");
	}
	for value in &cli.severity {
		let (name, level) = value.split_once('=').context("expected RULE=severity")?;
		let target = policy
			.get_mut(name)
			.with_context(|| format!("unknown rule {name}"))?;
		*target = Severity::from_str(level, false).map_err(anyhow::Error::msg)?;
	}
	Ok(policy)
}

/// Normalize compiler locations to workspace-relative paths where possible.
fn location(root: &Path, package: &Description, item: &Item) -> Option<PathBuf> {
	let (file, _) = source(item)?;
	let resolved = if file.is_absolute() {
		file.to_owned()
	} else if root.join(file).exists() {
		root.join(file)
	} else {
		package.directory.join(file)
	};
	resolved.strip_prefix(root).ok().map(Path::to_owned)
}

fn module_path(package: &Description, selector: &str) -> Option<String> {
	if selector == package.package {
		return Some(package.library.clone());
	}
	let suffix = selector
		.strip_prefix(&package.package)?
		.strip_prefix("::")?;
	Some(format!("{}::{suffix}", package.library))
}

fn in_module(path: &str, module: &str) -> bool {
	path == module
		|| path
			.strip_prefix(module)
			.is_some_and(|suffix| suffix.starts_with("::"))
}

/// The selected modules of this package. An internal review also accepts the
/// path where a private module is written.
fn selected_modules(
	cli: &Cli,
	api: &mut Api,
	private: Option<&Crate>,
	description: &Description,
	modules_seen: &mut [bool],
) -> Vec<String> {
	cli.module
		.iter()
		.enumerate()
		.filter_map(|(i, selector)| {
			let module = module_path(description, selector)?;
			// Always select, to record the public paths below the module.
			let public = api.select(&module);
			(public || private.is_some_and(|krate| docs::has_module(krate, &module))).then(|| {
				modules_seen[i] = true;
				module
			})
		})
		.collect()
}

/// Record the selected files that define an item of this package.
fn mark_files(
	cli: &Cli,
	api: &Api,
	inventory: &Inventory<'_>,
	workspace: &Workspace,
	description: &Description,
	files_seen: &mut [bool],
) {
	for item in api.source_items().chain(inventory.internal_items()) {
		if let Some(file) = location(&workspace.root, description, item) {
			for (i, selected) in cli.file.iter().enumerate() {
				if *selected == file {
					files_seen[i] = true;
				}
			}
		}
	}
}

/// What is the same for every library.
struct Common<'a> {
	cli: &'a Cli,
	workspace: &'a Workspace,
	policy: &'a BTreeMap<String, Severity>,
	enums: Enums,
}

fn diagnostics(
	common: &Common<'_>,
	api: &Api,
	inventory: &Inventory<'_>,
	description: &Description,
	modules: &[String],
) -> Result<Vec<Diagnostic>> {
	let Common {
		cli,
		workspace,
		policy,
		enums,
	} = common;
	let in_modules = |path: &str| modules.iter().any(|module| in_module(path, module));
	let selected = |item: &Item, paths: &[String], scope: &str| {
		// An internal review of a module includes what is written in it and
		// only public elsewhere.
		let written_there = cli.internal
			&& scope == "public"
			&& inventory.definition(item.id).is_some_and(in_modules);
		let file = || location(&workspace.root, description, item);
		(cli.module.is_empty() || written_there || paths.iter().any(|path| in_modules(path)))
			&& (cli.file.is_empty() || file().is_some_and(|file| cli.file.contains(&file)))
	};
	let dependents = Dependents::read(workspace, description)?;
	let comparisons = Comparisons::read(workspace, description)?;
	let uses = Uses::read(workspace, description)?;
	let library = Library {
		api,
		inventory,
		comparisons: &comparisons,
		uses: &uses,
		enums,
	};
	let mut findings = Vec::new();
	for rule in Rule::ALL {
		let severity = policy[rule.name()];
		if severity == Severity::Off {
			continue;
		}
		for mut finding in rule.check(&library) {
			if finding.paths.is_empty() {
				finding.paths = api.paths(finding.item.id).to_vec();
			}
			finding.paths.sort();
			finding.paths.dedup();
			let scope = finding.scope;
			// Select parts and not their type, which can be in another file.
			let keep = if finding.items.is_empty() {
				selected(finding.item, &finding.paths, scope)
			} else {
				finding
					.items
					.retain(|part| selected(part.item, &part.paths, scope));
				!finding.items.is_empty()
			};
			if keep {
				// Item IDs of private items are from another description.
				let callers = if finding.items.is_empty() && scope == "public" {
					dependents.of(api, &finding)
				} else {
					Vec::new()
				};
				findings.push(Diagnostic {
					callers,
					..diagnostic(finding, rule, severity, workspace, description)
				});
			}
		}
	}
	Ok(findings)
}

fn diagnostic(
	finding: Finding<'_>,
	rule: Rule,
	severity: Severity,
	workspace: &Workspace,
	description: &Description,
) -> Diagnostic {
	let place = |item: &Item| {
		let file = location(&workspace.root, description, item);
		(file, source(item).map(|(_, line)| line))
	};
	let (file, line) = place(finding.item);
	let declaration = file
		.as_ref()
		.and_then(|file| declaration::read(&workspace.root.join(file), finding.item));
	let items = finding.items.into_iter().map(|part| {
		let (file, line) = place(part.item);
		Part {
			kind: part.kind,
			name: part.name,
			file,
			line,
		}
	});
	Diagnostic {
		package: description.package.clone(),
		rule: rule.name(),
		backend: "custom",
		severity,
		paths: finding.paths,
		file,
		line,
		subject: finding.subject,
		declaration,
		explanation: rule.summary(),
		kind: finding.kind,
		scope: finding.scope,
		returned_by: finding.returned_by,
		compared_in: finding.compared_in,
		callers: Vec::new(),
		items: items.collect(),
		accepted: None,
	}
}

fn check_files(files: &[PathBuf]) -> Result<()> {
	for file in files {
		ensure!(
			file.components()
				.all(|c| matches!(c, std::path::Component::Normal(_))),
			"file selector must be workspace-relative: {}",
			file.display()
		);
	}
	Ok(())
}

/// Public items first, in the order of the source.
fn sort(findings: &mut [Diagnostic]) {
	findings.sort_by(|a, b| {
		(
			a.scope != "public",
			&a.package,
			a.rule,
			&a.file,
			a.line,
			&a.subject,
		)
			.cmp(&(
				b.scope != "public",
				&b.package,
				b.rule,
				&b.file,
				b.line,
				&b.subject,
			))
	});
}

/// Marks the accepted findings. Returns the entries of the file that this review covers
/// but did not find.
fn accept(
	cli: &Cli,
	mut accepted: Accepted,
	policy: &BTreeMap<String, Severity>,
	libraries: &[String],
	findings: &mut [Diagnostic],
) -> Result<Vec<Unmatched>> {
	for finding in findings {
		let rule = Rule::named(finding.rule).context("unknown rule")?;
		finding.accepted = accepted.reason(rule, &finding.subject);
	}
	let is_whole = cli.module.is_empty() && cli.file.is_empty();
	let unmatched = accepted.unmatched(|rule, subject| {
		let library = subject.split("::").next().unwrap_or_default();
		is_whole
			&& policy[rule.name()] != Severity::Off
			&& (cli.internal || !rule.has_internal_items())
			// A review of every library also covers those that are gone.
			&& (cli.packages.is_empty()
				|| !rule.compares_libraries() && libraries.iter().any(|name| name == library))
	});
	let unmatched = unmatched.into_iter().map(|(rule, subject)| Unmatched {
		rule: rule.name(),
		subject,
	});
	Ok(unmatched.collect())
}

/// Each selected library, and the description of its private items if they are reviewed.
fn read_libraries(
	cli: &Cli,
	workspace: &Workspace,
) -> Result<Vec<(Description, Api, Option<Crate>)>> {
	let descriptions = workspace.describe(&cli.packages, false)?;
	let private = if cli.internal {
		workspace.describe(&cli.packages, true)?
	} else {
		Vec::new()
	};
	descriptions
		.into_iter()
		.map(|description| {
			let api = Api::new(api::read(&description.file)?)?;
			let private = private.iter().find(|p| p.package == description.package);
			let private = private.map(|p| api::read(&p.file)).transpose()?;
			Ok((description, api, private))
		})
		.collect()
}

fn review(cli: &Cli) -> Result<Report> {
	let policy = rule_policy(cli)?;
	check_files(&cli.file)?;
	// First, because the analysis takes longer than finding a mistake in the file.
	let accepted = cli.accepted.as_deref().map(Accepted::read).transpose()?;
	let workspace = Workspace::load(&cli.workspace)?;
	let libraries = read_libraries(cli, &workspace)?;
	let mut modules_seen = vec![false; cli.module.len()];
	let mut files_seen = vec![false; cli.file.len()];
	let mut findings = Vec::new();
	let mut packages = Vec::new();
	let mut enums = Enums::default();
	for (_, api, private) in &libraries {
		enums.add(&Inventory::new(api, private.as_ref()));
	}
	let names: Vec<_> = libraries
		.iter()
		.map(|(description, ..)| description.library.clone())
		.collect();
	let common = Common {
		cli,
		workspace: &workspace,
		policy: &policy,
		enums,
	};
	for (description, mut api, private) in libraries {
		packages.push(AnalyzedPackage {
			package: description.package.clone(),
			target: description.library.clone(),
			features: "those that the workspace uses; library; host",
		});
		let modules = selected_modules(
			cli,
			&mut api,
			private.as_ref(),
			&description,
			&mut modules_seen,
		);
		let inventory = Inventory::new(&api, private.as_ref());
		mark_files(
			cli,
			&api,
			&inventory,
			&workspace,
			&description,
			&mut files_seen,
		);
		findings.extend(diagnostics(
			&common,
			&api,
			&inventory,
			&description,
			&modules,
		)?);
	}
	for (i, seen) in modules_seen.into_iter().enumerate() {
		ensure!(seen, "unknown module {}", cli.module[i]);
	}
	for (i, seen) in files_seen.into_iter().enumerate() {
		ensure!(
			seen,
			"no reviewed items in selected source file {}",
			cli.file[i].display()
		);
	}
	sort(&mut findings);
	let unmatched = match accepted {
		Some(accepted) => accept(cli, accepted, &policy, &names, &mut findings)?,
		None => Vec::new(),
	};
	let is_unjudged = |finding: &Diagnostic| finding.accepted.is_none();
	let fails_check = !unmatched.is_empty() || findings.iter().any(is_unjudged);
	let status = if findings.iter().any(is_error) || cli.check && fails_check {
		"violations"
	} else {
		"complete"
	};
	Ok(Report {
		version: VERSION,
		status,
		toolchain: workspace.toolchain,
		packages,
		scope: Scope {
			packages: cli.packages.clone(),
			modules: cli.module.clone(),
			files: cli.file.clone(),
			internal: cli.internal,
		},
		policy,
		findings,
		unmatched,
	})
}

fn is_error(finding: &Diagnostic) -> bool {
	finding.severity == Severity::Error && finding.accepted.is_none()
}

/// Print the report for people, grouped by rule.
fn print_text(report: &Report) {
	print_findings(report, &Rule::ALL, "public");
	if report.scope.internal {
		println!("Internal items:");
		let rules: Vec<_> = Rule::ALL
			.into_iter()
			.filter(|rule| rule.has_internal_items())
			.collect();
		print_findings(report, &rules, "internal");
	}
	if !report.unmatched.is_empty() {
		println!("Accepted, but no longer found:");
		for entry in &report.unmatched {
			println!("  {}  {}", entry.rule, entry.subject);
		}
		println!();
	}
	let errors = report.findings.iter().filter(|f| is_error(f)).count();
	let accepted = report.findings.iter().filter(|f| f.accepted.is_some());
	let accepted = accepted.count();
	println!(
		"Checked {} crates. Status: {}. Errors: {errors}. Other findings need review: {}. Accepted: {accepted}.",
		report.packages.len(),
		report.status,
		report.findings.len() - errors - accepted
	);
}

fn print_findings(report: &Report, rules: &[Rule], scope: &str) {
	for rule in rules {
		if report.policy[rule.name()] == Severity::Off {
			println!("{}: off\n", rule.name());
			continue;
		}
		let findings = report
			.findings
			.iter()
			.filter(|f| f.rule == rule.name() && f.scope == scope)
			.partition::<Vec<_>, _>(|f| f.accepted.is_some());
		let (accepted, findings) = findings;
		let accepted = match accepted.len() {
			0 => String::new(),
			count => format!(" and {count} accepted"),
		};
		let count = findings.len();
		println!("{}: {count}{accepted}\n{}", rule.name(), rule.summary());
		for f in findings {
			println!(
				"  [{:?}] {}:{}  {}{}",
				f.severity,
				f.file
					.as_deref()
					.unwrap_or(Path::new("(generated)"))
					.display(),
				f.line.unwrap_or(0),
				f.subject,
				parts(&f.items)
			);
			if !f.returned_by.is_empty() {
				println!("    returned by {}", f.returned_by.join(", "));
			}
			for place in &f.compared_in {
				println!("    compared in {place}");
			}
			for caller in &f.callers {
				println!("    used in {caller}");
			}
		}
		println!();
	}
}

/// What lacks documentation, unless it is only the subject itself.
fn parts(items: &[Part]) -> String {
	if items.iter().all(|part| part.name.is_none()) {
		return String::new();
	}
	let names: Vec<_> = items
		.iter()
		.map(|part| part.name.as_deref().unwrap_or("itself"))
		.collect();
	format!(" ({})", names.join(", "))
}

fn main() -> ExitCode {
	let cli = Cli::parse();
	match review(&cli) {
		Ok(report) => {
			match cli.format {
				Format::Json => println!(
					"{}",
					serde_json::to_string_pretty(&report).expect("serializable report")
				),
				Format::Text => print_text(&report),
			}
			if report.status == "violations" {
				ExitCode::from(1)
			} else {
				ExitCode::SUCCESS
			}
		}
		Err(error) => {
			if matches!(cli.format, Format::Json) {
				println!(
					"{}",
					serde_json::json!({"version":VERSION,"status":"failed","error":format!("{error:#}")})
				);
			}
			eprintln!("{error:#}");
			ExitCode::from(2)
		}
	}
}
