//! What the source says an item is, without its implementation.
use rustdoc_types::{Item, ItemEnum, Span};
use std::path::Path;

/// The declaration of a function or type, as written: a type with its fields
/// or variants, a function without its body.
///
/// `None` for other items, and for an item that a macro wrote: its span has the
/// macro call instead.
pub(crate) fn read(file: &Path, item: &Item) -> Option<String> {
	let keyword = match &item.inner {
		ItemEnum::Function(_) => "fn",
		ItemEnum::Struct(_) => "struct",
		ItemEnum::Enum(_) => "enum",
		ItemEnum::Union(_) => "union",
		ItemEnum::Trait(_) => "trait",
		ItemEnum::TypeAlias(_) => "type",
		_ => return None,
	};
	let source = std::fs::read_to_string(file).ok()?;
	let text = extract(&source, item.span.as_ref()?)?;
	if !declares(&text, keyword, item.name.as_deref()?) {
		return None;
	}
	Some(match item.inner {
		ItemEnum::Function(_) => signature(&text).to_owned(),
		_ => text,
	})
}

/// The text of a span, without the indentation of its first line.
fn extract(source: &str, span: &Span) -> Option<String> {
	let (first, start) = span.begin;
	let (last, end) = span.end;
	let count = last.checked_sub(first)? + 1;
	let mut lines: Vec<&str> = source
		.lines()
		.skip(first.checked_sub(1)?)
		.take(count)
		.collect();
	if lines.len() != count {
		return None;
	}
	// Cut the end first, because the start is on the same line in a short item.
	let line = lines.last_mut()?;
	*line = &line[..offset(line, end)];
	let line = lines.first_mut()?;
	let indent = &line[..line.len() - line.trim_start().len()];
	*line = line.get(offset(line, start.checked_sub(1)?)..)?;
	let lines: Vec<_> = lines
		.iter()
		.map(|line| line.strip_prefix(indent).unwrap_or(line))
		.collect();
	Some(lines.join("\n"))
}

/// The byte offset after a number of characters.
fn offset(line: &str, characters: usize) -> usize {
	line.char_indices()
		.nth(characters)
		.map_or(line.len(), |(offset, _)| offset)
}

fn declares(text: &str, keyword: &str, name: &str) -> bool {
	let words: Vec<_> = text
		.split(|c: char| !c.is_alphanumeric() && c != '_')
		.filter(|word| !word.is_empty())
		.collect();
	words.windows(2).any(|pair| pair == [keyword, name])
}

/// A function up to its body: the first brace outside of other brackets.
fn signature(text: &str) -> &str {
	let mut depth = 0_usize;
	for (offset, character) in text.char_indices() {
		match character {
			'(' | '[' => depth += 1,
			')' | ']' => depth = depth.saturating_sub(1),
			'{' if depth == 0 => return text[..offset].trim_end(),
			_ => {}
		}
	}
	text
}

#[cfg(test)]
mod tests {
	use super::{declares, extract, signature};
	use rustdoc_types::Span;

	#[test]
	fn a_declaration_is_dedented_and_has_no_body() {
		let source = "mod a {\n\timpl B {\n\t\tpub fn c(\n\t\t\td: [u8; { 1 }],\n\t\t) -> é {\n\t\t\te()\n\t\t}\n\t}\n}\n";
		let span = Span {
			filename: "a.rs".into(),
			begin: (3, 3),
			end: (7, 3),
		};
		let text = extract(source, &span).expect("text");
		assert_eq!(text, "pub fn c(\n\td: [u8; { 1 }],\n) -> é {\n\te()\n}");
		assert_eq!(signature(&text), "pub fn c(\n\td: [u8; { 1 }],\n) -> é");
		assert!(declares(&text, "fn", "c"));
		assert!(!declares("ids!(pub Open)", "struct", "Open"));
	}

	#[test]
	fn a_span_outside_the_source_has_no_text() {
		let span = Span {
			filename: "a.rs".into(),
			begin: (1, 1),
			end: (3, 1),
		};
		assert_eq!(extract("fn a() {}\n", &span), None);
	}
}
