//! Where code compares a field with literal text.
//!
//! Like the search for callers, this looks for names and does not resolve them. Two types
//! with a field of the same name share their comparisons.
use crate::{
	callers::{Caller, code, is_test, rust_files},
	workspace::{Description, Workspace},
};
use anyhow::{Context, Result};
use std::{
	collections::BTreeSet,
	fs,
	path::{Path, PathBuf},
};

pub(crate) struct Comparisons {
	files: Vec<Source>,
}

struct Source {
	package: String,
	file: PathBuf,
	/// The lines of code, one after the other.
	text: String,
	/// Where each line starts in `text`, with its number in the file.
	lines: Vec<(usize, usize)>,
}

impl Comparisons {
	/// Reads the package itself and those that depend on it, without their tests, which
	/// compare everything.
	pub(crate) fn read(workspace: &Workspace, library: &Description) -> Result<Self> {
		let own = (library.package.as_str(), library.directory.as_path());
		let mut files = Vec::new();
		for (package, directory) in workspace.dependents(&library.package).chain([own]) {
			let mut found = Vec::new();
			rust_files(directory, &mut found)?;
			for file in found {
				let place = file.strip_prefix(&workspace.root).unwrap_or(&file);
				if is_test(place) {
					continue;
				}
				let text = fs::read_to_string(&file)
					.with_context(|| format!("cannot read {}", file.display()))?;
				if package == library.package || text.contains(&library.library) {
					files.push(Source::new(package, place, &text));
				}
			}
		}
		files.sort_by(|a, b| a.file.cmp(&b.file));
		Ok(Self { files })
	}

	/// The files that compare a field of this name with a literal.
	pub(crate) fn of(&self, field: &str) -> Vec<Caller> {
		let files = self.files.iter().filter_map(|source| {
			let lines = source.comparisons(field);
			(!lines.is_empty()).then(|| Caller {
				package: source.package.clone(),
				file: source.file.clone(),
				test: false,
				lines: lines.into_iter().collect(),
			})
		});
		files.collect()
	}

	#[cfg(test)]
	pub(crate) fn of_text(file: &str, text: &str) -> Self {
		Self {
			files: vec![Source::new("sample", Path::new(file), text)],
		}
	}
}

impl Source {
	fn new(package: &str, file: &Path, text: &str) -> Self {
		let mut source = Self {
			package: package.to_owned(),
			file: file.to_owned(),
			text: String::new(),
			lines: Vec::new(),
		};
		let tests = test_lines(text);
		for (number, line) in code(text) {
			if tests.contains(&number) {
				continue;
			}
			source.lines.push((source.text.len(), number));
			source.text.push_str(&line);
			source.text.push('\n');
		}
		source
	}

	/// The lines of the file with a comparison.
	fn comparisons(&self, field: &str) -> BTreeSet<usize> {
		let accesses = [format!(".{field}"), format!(".r#{field}")];
		let found = accesses.iter().flat_map(|access| {
			let places = self.text.match_indices(access);
			places.map(|(at, access)| (at, at + access.len()))
		});
		found
			.filter(|(at, end)| is_compared(&self.text[..*at], &self.text[*end..]))
			.filter_map(|(at, _)| {
				let after = self.lines.partition_point(|(start, _)| *start <= at);
				Some(self.lines[after.checked_sub(1)?].1)
			})
			.collect()
	}
}

/// The numbers of the lines of the modules that are compiled only for tests.
pub(crate) fn test_lines(text: &str) -> BTreeSet<usize> {
	let mut found = BTreeSet::new();
	let mut lines = (1..).zip(text.lines()).peekable();
	while let Some((_, line)) = lines.next() {
		let next = lines.peek().map_or("", |(_, next)| next);
		let is_module = next.contains("mod ") && next.ends_with('{');
		if line.starts_with("#[cfg(test)]") && is_module {
			let module = lines.by_ref().take_while(|(_, line)| *line != "}");
			found.extend(module.map(|(number, _)| number));
		}
	}
	found
}

/// Whether the code after a field compares it with literal text.
fn is_compared(before: &str, after: &str) -> bool {
	if after.starts_with(|next: char| next.is_alphanumeric() || next == '_' || next == '(') {
		return false;
	}
	let mut rest = after.trim_start();
	while let Some(next) = [".as_str()", ".as_deref()", ".as_ref()"]
		.iter()
		.find_map(|borrow| rest.strip_prefix(borrow))
	{
		rest = next.trim_start();
	}
	if let Some(other) = rest.strip_prefix("==").or_else(|| rest.strip_prefix("!=")) {
		return starts_with_name(other);
	}
	if let Some(arms) = rest.strip_prefix('{') {
		return is_matched(before) && has_arm_with_name(arms);
	}
	let pattern = rest.strip_prefix(',');
	pattern.is_some_and(|pattern| in_matches(before) && starts_with_name(pattern))
}

/// Whether the expression that ends here is what a `match` looks at.
fn is_matched(before: &str) -> bool {
	let expression = &before[start(before)..];
	expression.split_whitespace().any(|word| word == "match")
}

/// Whether the expression that ends here is the first argument of `matches!`.
fn in_matches(before: &str) -> bool {
	before[..start(before)].ends_with("matches!(")
}

/// Where the expression that ends here starts, with the words before it such as `match`.
fn start(before: &str) -> usize {
	let mut open = 0_usize;
	for (at, character) in before.char_indices().rev() {
		match character {
			')' => open += 1,
			'(' if open > 0 => open -= 1,
			'(' | ',' | ';' | '{' | '}' if open == 0 => return at + 1,
			_ => {}
		}
	}
	0
}

/// Whether one of the arms of a `match` starts with a literal that looks like a name.
fn has_arm_with_name(arms: &str) -> bool {
	let mut open = 0_usize;
	for line in arms.lines() {
		if open == 0 && starts_with_name(line.trim_start_matches('|')) {
			return true;
		}
		for character in line.chars() {
			match character {
				'{' => open += 1,
				'}' if open == 0 => return false,
				'}' => open -= 1,
				_ => {}
			}
		}
	}
	false
}

/// Whether the code starts with a literal that looks like the name of a value.
fn starts_with_name(code: &str) -> bool {
	let code = code.trim_start();
	let code = code.strip_prefix("Some(").unwrap_or(code);
	let Some((name, _)) = code.strip_prefix('"').and_then(|text| text.split_once('"')) else {
		return false;
	};
	name.starts_with(|first: char| first.is_ascii_alphabetic())
		&& name
			.chars()
			.all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '_' | '-'))
}

#[cfg(test)]
mod tests {
	use super::Comparisons;

	fn lines(code: &str) -> Vec<usize> {
		let found = Comparisons::of_text("a.rs", code).of("state");
		found.into_iter().flat_map(|file| file.lines).collect()
	}

	#[test]
	fn a_field_is_compared_with_the_name_of_a_value() {
		for code in [
			"if job.state == \"done\" {",
			"job.state\n\t.as_str()\n\t!= \"not-done\"",
			"job.state.as_deref() == Some(\"done\")",
			"matches!(find(1).state.as_str(), \"done\" | \"failed\")",
			"matches!(\n\tjob.state.as_ref(),\n\t\"done\"\n)",
			"let next = match job.state.as_str() {\n\t\"done\" => 1,",
			"match find(&job).state.as_deref() {\n\tNone => {\n\t\t1\n\t}\n\tSome(\"done\") => 2,",
			"#[cfg(test)]\nmod tests {\n\t1\n}\njob.state == \"done\"",
		] {
			assert_eq!(lines(code).len(), 1, "{code}");
		}
	}

	#[test]
	fn other_uses_are_no_comparisons() {
		for code in [
			"job.state == other",
			"job.states == \"done\"",
			"job.state() == \"done\"",
			"state == \"done\"",
			"job.state == \"\"",
			"job.state == \"a sentence\"",
			"find(job.state.as_str(), \"done\")",
			"json!({\"state\": job.state, \"kind\": \"done\"})",
			"match job.state.as_str() {\n\tother => {\n\t\t\"done\"\n\t}\n}\nif x {\n\"done\"",
			"// job.state == \"done\"",
			"#[cfg(test)]\nmod tests {\n\tjob.state == \"done\"\n}",
			"#[cfg(test)]\npub(crate) mod fixtures {\n\tjob.state == \"done\"\n}",
		] {
			assert_eq!(lines(code), Vec::<usize>::new(), "{code}");
		}
	}

	#[test]
	fn a_field_named_like_a_keyword_is_found() {
		let found = Comparisons::of_text("a.rs", "job.r#type == \"done\"").of("type");
		assert_eq!(found.len(), 1);
	}

	#[test]
	fn a_comparison_has_the_line_of_its_field() {
		assert_eq!(
			lines("// one\nuse a::b;\n\nif a\n\t|| job.state == \"done\" {"),
			[5]
		);
	}
}
