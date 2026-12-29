//! Deterministic public Rust API review with configurable rule severity.
mod api;
mod rule;
#[cfg(test)]
mod tests;
mod workspace;

use anyhow::{Context, Result, ensure};
use api::Api;
use clap::{Parser, ValueEnum};
use rule::{
	Rule,
	docs::{self, Inventory},
};
use rustdoc_types::Crate;
use serde::Serialize;
use std::{
	collections::BTreeMap,
	path::{Path, PathBuf},
	process::ExitCode,
};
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

/// Report public Rust API design findings.
#[derive(Parser)]
struct Cli {
	/// Target Cargo workspace directory.
	#[arg(long, default_value = ".")]
	workspace: PathBuf,
	/// Check only this package. May be repeated.
	#[arg(short, long = "package")]
	packages: Vec<String>,
	/// Public module path as `package::module[::nested]`. May be repeated. With
	/// `--internal`, also the path where a private module is written.
	#[arg(long)]
	module: Vec<String>,
	/// Workspace-relative defining source file. May be repeated.
	#[arg(long)]
	file: Vec<PathBuf>,
	/// Output format.
	#[arg(long, value_enum, default_value = "text")]
	format: Format,
	/// Select only these rules. May be repeated.
	#[arg(long)]
	rule: Vec<String>,
	/// Set rule severity as RULE=off|info|warning|error. May be repeated.
	#[arg(long)]
	severity: Vec<String>,
	/// Include authored internal missing-documentation findings.
	#[arg(long)]
	internal: bool,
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
	explanation: &'static str,
	kind: Option<&'static str>,
	scope: &'static str,
}

fn rule_policy(cli: &Cli) -> Result<BTreeMap<String, Severity>> {
	let mut policy = Rule::ALL
		.into_iter()
		.map(|rule| {
			let name = rule.name();
			(
				name.to_owned(),
				if cli.rule.is_empty() || cli.rule.iter().any(|r| r == name) {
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
fn location(root: &Path, package: &Description, file: &Path) -> Option<PathBuf> {
	if file == Path::new("(generated)") {
		return None;
	}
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
		if let Some(span) = &item.span
			&& let Some(file) = location(&workspace.root, description, &span.filename)
		{
			for (i, selected) in cli.file.iter().enumerate() {
				if *selected == file {
					files_seen[i] = true;
				}
			}
		}
	}
}

fn diagnostics(
	cli: &Cli,
	api: &Api,
	inventory: &Inventory<'_>,
	workspace: &Workspace,
	description: &Description,
	modules: &[String],
	policy: &BTreeMap<String, Severity>,
) -> Vec<Diagnostic> {
	let selected = |path: &str| modules.iter().any(|module| in_module(path, module));
	let mut findings = Vec::new();
	for rule in Rule::ALL {
		let severity = policy[rule.name()];
		if severity == Severity::Off {
			continue;
		}
		for finding in rule.check(api, inventory) {
			let mut paths = if finding.paths.is_empty() {
				api.paths(finding.item).to_vec()
			} else {
				finding.paths
			};
			paths.sort();
			paths.dedup();
			let file = location(&workspace.root, description, Path::new(&finding.file));
			// An internal review of a module includes what is written in it and
			// only public elsewhere.
			let written_there = cli.internal
				&& finding.scope == "public"
				&& inventory.definition(finding.item).is_some_and(selected);
			if !cli.module.is_empty() && !written_there && !paths.iter().any(|p| selected(p)) {
				continue;
			}
			if !cli.file.is_empty() && !file.as_ref().is_some_and(|f| cli.file.contains(f)) {
				continue;
			}
			findings.push(Diagnostic {
				package: description.package.clone(),
				rule: rule.name(),
				backend: "custom",
				severity,
				paths,
				file,
				line: (finding.line != 0).then_some(finding.line),
				subject: finding.subject,
				explanation: rule.summary(),
				kind: finding.kind,
				scope: finding.scope,
			});
		}
	}
	findings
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

fn review(cli: &Cli) -> Result<Report> {
	let policy = rule_policy(cli)?;
	check_files(&cli.file)?;
	let workspace = Workspace::load(&cli.workspace)?;
	let descriptions = workspace.describe(&cli.packages, false)?;
	let private = if cli.internal {
		workspace.describe(&cli.packages, true)?
	} else {
		Vec::new()
	};
	let mut modules_seen = vec![false; cli.module.len()];
	let mut files_seen = vec![false; cli.file.len()];
	let mut findings = Vec::new();
	let mut packages = Vec::new();
	for description in &descriptions {
		let mut api = Api::new(api::read(&description.file)?)?;
		packages.push(AnalyzedPackage {
			package: description.package.clone(),
			target: description.library.clone(),
			features: "cargo default features; library; host",
		});
		let private = private
			.iter()
			.find(|p| p.package == description.package)
			.map(|p| api::read(&p.file))
			.transpose()?;
		let modules = selected_modules(
			cli,
			&mut api,
			private.as_ref(),
			description,
			&mut modules_seen,
		);
		let inventory = Inventory::new(&api, private.as_ref());
		mark_files(
			cli,
			&api,
			&inventory,
			&workspace,
			description,
			&mut files_seen,
		);
		findings.extend(diagnostics(
			cli,
			&api,
			&inventory,
			&workspace,
			description,
			&modules,
			&policy,
		));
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
	let status = if findings.iter().any(|f| f.severity == Severity::Error) {
		"violations"
	} else {
		"complete"
	};
	Ok(Report {
		version: 1,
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
	})
}

/// Print the report for people, grouped by rule.
fn print_text(report: &Report) {
	print_findings(report, &Rule::ALL, "public");
	if report.scope.internal {
		println!("Internal documentation inventory:");
		print_findings(report, &[Rule::MissingDocs], "internal");
	}
	let errors = report
		.findings
		.iter()
		.filter(|f| f.severity == Severity::Error)
		.count();
	println!(
		"Checked {} crates. Status: {}. Errors: {errors}. Other findings need review: {}.",
		report.packages.len(),
		report.status,
		report.findings.len() - errors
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
			.collect::<Vec<_>>();
		println!("{}: {}\n{}", rule.name(), findings.len(), rule.summary());
		for f in findings {
			println!(
				"  [{:?}] {}:{}  {}",
				f.severity,
				f.file
					.as_deref()
					.unwrap_or(Path::new("(generated)"))
					.display(),
				f.line.unwrap_or(0),
				f.subject
			);
		}
		println!();
	}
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
					serde_json::json!({"version":1,"status":"failed","error":format!("{error:#}")})
				);
			}
			eprintln!("{error:#}");
			ExitCode::from(2)
		}
	}
}
