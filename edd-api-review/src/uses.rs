//! Which names the code of the workspace uses.
//!
//! Like the search for callers, this does not resolve names. An item with a common name
//! counts as used when anything of that name is.
use crate::{
	callers::{code, is_test, rust_files},
	comparisons::test_lines,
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
		let tests = test_lines(text);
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
fn used(line: &str) -> Vec<&str> {
	const DECLARATIONS: [&str; 8] = [
		"const", "enum", "fn", "static", "struct", "trait", "type", "union",
	];
	let line = line.split(" //").next().unwrap_or(line);
	if let Some(rest) = line.strip_prefix("impl")
		&& rest.starts_with([' ', '<'])
	{
		let (parameters, implemented) = rest.split_at(parameters(rest));
		let mut used: Vec<_> = words(parameters).collect();
		let mut before = "for";
		for word in words(implemented) {
			if before != "for" {
				used.push(word);
			}
			before = word;
		}
		return used;
	}
	let mut before = "";
	let used = words(line).filter(|word| {
		// `*const Type` is a pointer.
		let declares = DECLARATIONS.contains(&before) && !line.contains("*const ");
		before = word;
		!declares
	});
	used.collect()
}

/// The words of code, without lifetimes such as `'static`.
fn words(code: &str) -> impl Iterator<Item = &str> {
	let words = code.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '\'');
	words.filter(|word| !word.is_empty() && !word.starts_with('\''))
}

/// The length of the generic parameters that code starts with.
fn parameters(code: &str) -> usize {
	let mut open = 0_usize;
	for (at, character) in code.char_indices() {
		match character {
			'<' => open += 1,
			'>' if !code[..at].ends_with('-') => open = open.saturating_sub(1),
			_ => {}
		}
		if open == 0 {
			return at + 1;
		}
	}
	code.len()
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
	fn a_lifetime_or_a_pointer_declares_nothing() {
		let uses = Uses::of_text(
			"live: &'static [Live],\nfn f(a: *const Pointed) {}\nimpl<'a, T: Bound<u8>> Own<'a, T> {\nimpl<F: Fn(u8) -> u8> Trait<Other> for Target<F> {",
		);
		for name in ["Live", "Pointed", "Bound", "Other"] {
			assert_eq!(uses.of(name), Some(Use::Code), "{name}");
		}
		for name in ["static", "Own", "Target"] {
			assert_eq!(uses.of(name), None, "{name}");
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
