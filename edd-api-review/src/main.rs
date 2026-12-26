//! Reports public Rust APIs that three design rules flag. A finding is a
//! question for a reviewer, so findings never fail the command.
mod api;
mod rule;
#[cfg(test)]
mod tests;
mod workspace;

use anyhow::Result;
use api::Api;
use clap::Parser;
use rule::Rule;
use workspace::Workspace;

/// Report public Rust APIs that three design rules flag.
#[derive(Parser)]
struct Cli {
	/// Check only this package. May be repeated.
	#[arg(short, long = "package")]
	packages: Vec<String>,
}

fn main() -> Result<()> {
	let cli = Cli::parse();
	let apis = Workspace::load()?
		.describe(&cli.packages)?
		.iter()
		.map(|path| Api::read(path))
		.collect::<Result<Vec<_>>>()?;
	for rule in Rule::ALL {
		let mut findings: Vec<_> = apis.iter().flat_map(|api| rule.check(api)).collect();
		findings.sort();
		println!("{}: {}\n{}", rule.name(), findings.len(), rule.summary());
		for finding in findings {
			println!("  {finding}");
		}
		println!();
	}
	println!(
		"Checked {} crates. This is a report: each finding needs a person to judge it.",
		apis.len()
	);
	Ok(())
}
