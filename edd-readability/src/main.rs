//! Points at the functions that are probably the hardest to read, and at parts of them that
//! could be functions of their own.
//!
//! Whether code is pleasant to read is for a person to say. This tool only says where to
//! look first. It has no limit that a function must keep, and continuous integration does
//! not run it: a high number can be right, and a rewrite that only lowers it can make the
//! code worse.
//!
//! ```text
//! cargo run -p edd-readability
//! cargo run -p edd-readability -- edd-commander/src --limit 5
//! cargo run -p edd-readability -- --unformatted
//! ```
//!
//! It only reads the source, so it needs no build of it. The file `README.md` of this crate
//! says what the numbers mean and how well they match the judgment of readers.
#![expect(
	clippy::renamed_function_params,
	reason = "The visitor of syn names every parameter `i`"
)]
mod branches;
mod functions;
mod macros;
mod names;
mod pieces;
#[cfg(test)]
mod tests;
mod unformatted;

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use functions::Function;
use pieces::Piece;
use proc_macro2::LineColumn;
use std::{
	fs,
	path::{Path, PathBuf},
	process::ExitCode,
};

/// A place in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
	line: usize,
	column: usize,
}
impl From<LineColumn> for Place {
	fn from(place: LineColumn) -> Self {
		Self {
			line: place.line,
			column: place.column,
		}
	}
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Format {
	Text,
	Json,
}

/// Show which functions are probably hard to read, and which parts could be their own.
#[derive(Parser)]
struct Cli {
	/// Files and directories to read.
	#[arg(default_value = ".")]
	paths: Vec<PathBuf>,
	/// Show this many functions, the hardest first.
	#[arg(long, default_value_t = 20)]
	limit: usize,
	/// Also read tests.
	#[arg(long)]
	tests: bool,
	/// Print text for people, or JSON for programs.
	#[arg(long, value_enum, default_value = "text")]
	format: Format,
	/// Instead of functions, list the lines that rustfmt left alone, and fail if there are any.
	#[arg(long, conflicts_with_all = ["limit", "format"])]
	unformatted: bool,
}

fn main() -> Result<ExitCode> {
	let cli = Cli::parse();
	let mut files = Vec::new();
	for path in &cli.paths {
		let path = path.strip_prefix(".").unwrap_or(path);
		rust_files(path, cli.tests, &mut files)?;
	}
	files.sort();
	files.dedup();
	ensure!(!files.is_empty(), "there is no Rust source here");

	let mut functions = Vec::new();
	let mut unformatted = 0;
	for file in &files {
		let text =
			fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
		let source = functions::read(file, &text, cli.tests)?;
		if cli.unformatted {
			for line in &source.unformatted {
				let code = text.lines().nth(line - 1).unwrap_or_default();
				println!("{}:{line}: {}", file.display(), code.trim());
			}
		}
		unformatted += source.unformatted.len();
		functions.extend(source.functions);
	}
	if cli.unformatted {
		return Ok(if unformatted == 0 {
			ExitCode::SUCCESS
		} else {
			ExitCode::FAILURE
		});
	}

	functions.sort_by(|a, b| b.score.total_cmp(&a.score));
	functions.truncate(cli.limit);
	match cli.format {
		Format::Json => println!("{}", serde_json::to_string_pretty(&functions)?),
		Format::Text => {
			for function in &functions {
				print!("{}", report(function));
			}
		}
	}
	Ok(ExitCode::SUCCESS)
}

/// Collects the source files below a path, without hidden and build directories.
fn rust_files(path: &Path, tests: bool, files: &mut Vec<PathBuf>) -> Result<()> {
	if path.extension().is_some_and(|extension| extension == "rs") {
		if tests || !is_test_file(path) {
			files.push(path.to_owned());
		}
		return Ok(());
	}
	// The empty path is the current directory.
	let directory = if path.as_os_str().is_empty() {
		Path::new(".")
	} else {
		path
	};
	let entries = fs::read_dir(directory)
		.with_context(|| format!("cannot read the directory {}", directory.display()))?;
	for entry in entries {
		let entry = entry?;
		let name = entry.file_name();
		let name = name.to_string_lossy();
		let ignored = name.starts_with('.') || ["target", "node_modules"].contains(&&*name);
		let wanted = entry.file_type()?.is_dir() || name.ends_with(".rs");
		if wanted && !ignored {
			rust_files(&path.join(&*name), tests, files)?;
		}
	}
	Ok(())
}

/// Goes by the usual names of files with tests, because their `#[cfg(test)]` is in another.
fn is_test_file(path: &Path) -> bool {
	let in_directory = path
		.parent()
		.is_some_and(|parent| parent.components().any(|part| part.as_os_str() == "tests"));
	let name = path.file_stem().unwrap_or_default().to_string_lossy();
	in_directory || name == "tests" || name.ends_with("_tests")
}

fn report(function: &Function) -> String {
	let signals = &function.signals;
	let mut text = format!(
		"{}:{} {}\n    {} lines, {} variables with up to {} at once, cognitive complexity {}, \
		cyclomatic {}, widest condition {}",
		function.file,
		function.line,
		function.name,
		signals.lines,
		signals.variables,
		signals.at_once,
		signals.cognitive,
		signals.cyclomatic,
		signals.widest_condition,
	);
	if signals.unformatted > 0 {
		text.push_str(", ");
		text.push_str(&signals.unformatted.to_string());
		text.push_str(" lines not formatted");
	}
	text.push('\n');
	text.extend(function.pieces.iter().map(describe));
	text
}

fn describe(piece: &Piece) -> String {
	let list = |names: &[String]| {
		// Two variables can have one name.
		let mut once: Vec<&str> = Vec::new();
		for name in names {
			if !once.contains(&name.as_str()) {
				once.push(name);
			}
		}
		if once.is_empty() {
			"nothing".to_owned()
		} else {
			once.join(", ")
		}
	};
	format!(
		"    lines {} to {} could be a function: it needs {} and gives {}; only it uses {}\n",
		piece.first_line,
		piece.last_line,
		list(&piece.needs),
		list(&piece.gives),
		list(&piece.own),
	)
}
