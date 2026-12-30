//! Which names the code of the workspace uses.
//!
//! Like the search for callers, this does not resolve names. An item with a common name
//! counts as used when anything of that name is.
use crate::{
	callers::{code, is_test, rust_files},
	comparisons::test_module,
	workspace::{Description, Workspace},
};
use anyhow::{Context, Result};
use std::{collections::HashMap, fs};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Use {
	/// Only tests, examples or benchmarks name it.
	Tests,
	Code,
}

pub(crate) struct Uses {
	names: HashMap<String, Use>,
	/// Whether the package is there for the tests of others.
	pub(crate) for_tests: bool,
	/// Whether code outside of the workspace cannot use the package.
	pub(crate) complete: bool,
}

impl Uses {
	/// Reads the package itself and those that depend on it.
	pub(crate) fn read(workspace: &Workspace, library: &Description) -> Result<Self> {
		let mut uses = Self {
			names: HashMap::new(),
			for_tests: workspace.is_for_tests(&library.package),
			complete: workspace.is_unpublished(&library.package),
		};
		let mut directories = workspace.all_dependents(&library.package);
		directories.push(&library.directory);
		for directory in directories {
			let mut found = Vec::new();
			rust_files(directory, &mut found)?;
			for file in found {
				let text = fs::read_to_string(&file)
					.with_context(|| format!("cannot read {}", file.display()))?;
				let relative = file.strip_prefix(&workspace.root).unwrap_or(&file);
				let from = if is_test(relative) {
					Use::Tests
				} else {
					Use::Code
				};
				uses.add(&text, from);
			}
		}
		Ok(uses)
	}

	pub(crate) fn of(&self, name: &str) -> Option<Use> {
		self.names.get(name).copied()
	}

	/// Adds the names of a file whose code outside of test modules counts as `other`.
	fn add(&mut self, text: &str, other: Use) {
		let tests = test_module(text);
		for (number, line) in code(text) {
			let from = if tests.contains(&number) {
				Use::Tests
			} else {
				other
			};
			for name in used(&line) {
				let known = self.names.entry(name.to_owned()).or_insert(from);
				*known = from.max(*known);
			}
		}
	}

	#[cfg(test)]
	pub(crate) fn of_text(text: &str) -> Self {
		let mut uses = Self {
			names: HashMap::new(),
			for_tests: false,
			complete: true,
		};
		uses.add(text, Use::Code);
		uses
	}
}

/// The names in a line, without one that it declares or implements something for.
fn used(line: &str) -> impl Iterator<Item = &str> {
	const DECLARATIONS: [&str; 9] = [
		"const", "enum", "fn", "impl", "static", "struct", "trait", "type", "union",
	];
	let line = line.split(" //").next().unwrap_or(line);
	let implements = line.starts_with("impl");
	let words = line.split(|c: char| !c.is_alphanumeric() && c != '_');
	let mut before = "";
	words.filter(|word| !word.is_empty()).filter(move |word| {
		let declared = DECLARATIONS.contains(&before) || (implements && before == "for");
		before = word;
		!declared
	})
}

#[cfg(test)]
mod tests {
	use super::{Use, Uses};

	#[test]
	fn a_declaration_or_an_implementation_is_no_use() {
		let uses = Uses::of_text(
			"use a::imported;\npub const fn declared(used: Kind) {\nimpl Own {\nimpl From<Other> for Target {\n#[serde(with = \"module::by_text\")]\nf(); // comment",
		);
		for name in ["imported", "declared", "Own", "Target", "comment"] {
			assert_eq!(uses.of(name), None, "{name}");
		}
		for name in ["Kind", "Other", "by_text", "f"] {
			assert_eq!(uses.of(name), Some(Use::Code), "{name}");
		}
	}

	#[test]
	fn a_use_in_code_counts_more_than_one_in_tests() {
		let uses = Uses::of_text(
			"both();\n#[cfg(test)]\nmod tests {\n\tboth();\n\ttested();\n}\nafter();",
		);
		assert_eq!(uses.of("both"), Some(Use::Code));
		assert_eq!(uses.of("tested"), Some(Use::Tests));
		assert_eq!(uses.of("after"), Some(Use::Code));
	}
}
