//! Where the other packages of the workspace use an item.
//!
//! This looks for names in the files that name the library. It does not resolve them,
//! so it can report another item with the same name. It misses a use through an alias
//! or a macro, and one in a file that gets the item from another module.
use crate::{
	api::Api,
	rule::Finding,
	workspace::{Description, Workspace},
};
use anyhow::{Context, Result};
use rustdoc_types::{Id, ItemEnum};
use serde::Serialize;
use std::{
	collections::{BTreeSet, HashMap},
	fmt, fs,
	path::{Path, PathBuf},
};

/// The uses in one file.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Caller {
	pub(crate) package: String,
	pub(crate) file: PathBuf,
	/// Whether the file has only tests, examples or benchmarks, as far as its path
	/// tells.
	pub(crate) test: bool,
	pub(crate) lines: Vec<usize>,
}

impl fmt::Display for Caller {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let lines: Vec<_> = self.lines.iter().map(ToString::to_string).collect();
		write!(f, "{}:{}", self.file.display(), lines.join(","))
	}
}

/// What a use of an item looks like.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Pattern {
	/// A function or a type by its name.
	Name(String),
	/// A call of `.name`, for a method with a receiver. A field can have the same name.
	Method(String),
	/// `Type::name`, for one without.
	Associated(String),
}

/// The files that name a library, in the packages that depend on it.
pub(crate) struct Dependents {
	files: Vec<Source>,
}

struct Source {
	package: String,
	file: PathBuf,
	/// Lines of code with their numbers, without imports and comments.
	lines: Vec<(usize, String)>,
}

impl Dependents {
	pub(crate) fn read(workspace: &Workspace, library: &Description) -> Result<Self> {
		let library_name = Pattern::Name(library.library.clone());
		let mut files = Vec::new();
		for (name, directory) in workspace.dependents(&library.package) {
			let mut found = Vec::new();
			rust_files(directory, &mut found)?;
			found.sort();
			for file in found {
				let text = fs::read_to_string(&file)
					.with_context(|| format!("cannot read {}", file.display()))?;
				if !text.lines().any(|line| library_name.is_in(line)) {
					continue;
				}
				files.push(Source {
					package: name.to_owned(),
					file: file
						.strip_prefix(&workspace.root)
						.map_or_else(|_| file.clone(), Path::to_owned),
					lines: code(&text),
				});
			}
		}
		Ok(Self { files })
	}

	/// The files that use what a finding is about. For a type that functions return,
	/// that includes their uses.
	pub(crate) fn of(&self, api: &Api, finding: &Finding<'_>) -> Vec<Caller> {
		let patterns = patterns(api, finding);
		let callers = self.files.iter().filter_map(|source| {
			let lines: Vec<_> = source
				.lines
				.iter()
				.filter(|(_, line)| patterns.iter().any(|pattern| pattern.is_in(line)))
				.map(|(number, _)| *number)
				.collect();
			(!lines.is_empty()).then(|| Caller {
				package: source.package.clone(),
				test: is_test(&source.file),
				file: source.file.clone(),
				lines,
			})
		});
		callers.collect()
	}
}

/// The Rust files of a package, without those of a package inside it.
pub(crate) fn rust_files(directory: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
	let entries =
		fs::read_dir(directory).with_context(|| format!("cannot list {}", directory.display()))?;
	for entry in entries {
		let entry = entry?;
		let path = entry.path();
		let kind = entry.file_type()?;
		if kind.is_file() && path.extension().is_some_and(|extension| extension == "rs") {
			found.push(path);
		} else if kind.is_dir() {
			let name = entry.file_name();
			let is_output = name == "target" || name.to_string_lossy().starts_with('.');
			if !is_output && !path.join("Cargo.toml").exists() {
				rust_files(&path, found)?;
			}
		}
	}
	Ok(())
}

pub(crate) fn is_test(file: &Path) -> bool {
	let folders = ["tests", "examples", "benches"];
	let stem = file.file_stem().unwrap_or_default().to_string_lossy();
	stem == "tests"
		|| stem.ends_with("_tests")
		|| file
			.components()
			.any(|part| folders.iter().any(|folder| part.as_os_str() == *folder))
}

/// The lines that can use something. An import or a comment only names it.
pub(crate) fn code(text: &str) -> Vec<(usize, String)> {
	let mut lines = Vec::new();
	let mut in_import = false;
	for (index, line) in text.lines().enumerate() {
		let line = line.trim();
		if line.starts_with("//") {
			continue;
		}
		let without_visibility = match line.strip_prefix("pub") {
			Some(rest) if rest.starts_with('(') => {
				rest.split_once(')').map_or(line, |(_, rest)| rest)
			}
			Some(rest) => rest,
			None => line,
		};
		in_import |= without_visibility.trim_start().starts_with("use ");
		if in_import {
			in_import = !line.ends_with(';');
			continue;
		}
		lines.push((index + 1, line.to_owned()));
	}
	lines
}

fn patterns(api: &Api, finding: &Finding<'_>) -> BTreeSet<Pattern> {
	let functions: HashMap<Id, _> = api
		.functions()
		.map(|public| (public.item.id, public))
		.collect();
	let of_function = |id: Id| {
		let public = functions.get(&id)?;
		let inputs = &public.function.sig.inputs;
		let has_receiver = inputs.first().is_some_and(|(name, _)| name == "self");
		let is_method = public.owner.is_some();
		let patterns = api.paths(id).iter().filter_map(move |path| {
			let (parent, name) = path.rsplit_once("::")?;
			Some(match (is_method, has_receiver) {
				(false, _) => Pattern::Name(name.to_owned()),
				(true, true) => Pattern::Method(name.to_owned()),
				(true, false) => {
					let owner = parent.rsplit("::").next()?;
					Pattern::Associated(format!("{owner}::{name}"))
				}
			})
		});
		Some(patterns.collect::<Vec<_>>())
	};
	if let ItemEnum::Function(_) = finding.item.inner {
		return of_function(finding.item.id).into_iter().flatten().collect();
	}
	let names = api.paths(finding.item.id).iter();
	let names = names.filter_map(|path| Some(Pattern::Name(path.rsplit("::").next()?.to_owned())));
	let returning = functions
		.values()
		.filter(|public| finding.returned_by.contains(&public.path))
		.filter_map(|public| of_function(public.item.id))
		.flatten();
	names.chain(returning).collect()
}

impl Pattern {
	fn is_in(&self, line: &str) -> bool {
		let (text, is_call) = match self {
			Self::Name(name) => (name, false),
			Self::Method(name) => (name, true),
			Self::Associated(path) => (path, false),
		};
		let is_word = |character: char| character.is_alphanumeric() || character == '_';
		line.match_indices(text.as_str()).any(|(start, _)| {
			let before = line[..start].chars().next_back();
			let after = line[start + text.len()..].chars().next();
			!before.is_some_and(is_word)
				&& !after.is_some_and(is_word)
				&& (!is_call || (before == Some('.') && matches!(after, Some('(' | ':'))))
		})
	}
}

#[cfg(test)]
mod tests {
	use super::{Pattern, code, is_test};
	use std::path::Path;

	#[test]
	fn imports_and_comments_are_no_uses() {
		let text = "// find\npub(crate) use a::{\n\tfind,\n\tother,\n};\nuse b::find;\npub used: find,\n\tfind(1); // so\n";
		let lines = code(text);
		let numbers: Vec<_> = lines.iter().map(|(number, _)| *number).collect();
		assert_eq!(numbers, [7, 8]);
	}

	#[test]
	fn a_use_has_the_whole_name_and_the_form_of_its_kind() {
		let name = Pattern::Name("find".into());
		assert!(name.is_in("search::find(db)"));
		assert!(name.is_in("each(find)"));
		assert!(!name.is_in("find_all(db)"));
		assert!(!name.is_in("refind(db)"));
		let method = Pattern::Method("limit".into());
		assert!(method.is_in(".limit()"));
		assert!(method.is_in("near.limit().max(1)"));
		assert!(!method.is_in("let limit = 1;"));
		assert!(!method.is_in("request.limit,"));
		let associated = Pattern::Associated("Near::new".into());
		assert!(associated.is_in("a::Near::new(1)"));
		assert!(!associated.is_in("NotNear::new(1)"));
		assert!(!associated.is_in("Other::new(1)"));
	}

	#[test]
	fn tests_are_known_by_their_path() {
		for file in [
			"a/tests/b.rs",
			"a/src/tests.rs",
			"a/src/b_tests.rs",
			"a/examples/b/main.rs",
		] {
			assert!(is_test(Path::new(file)), "{file}");
		}
		assert!(!is_test(Path::new("a/src/latests/contests.rs")));
	}
}
