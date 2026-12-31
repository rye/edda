//! Finds code that `rustfmt` left alone.
//!
//! `rustfmt` gives up on a whole statement without a word if a part of it can't fit on a
//! line, such as a long string, and it never changes most macro bodies. `cargo fmt --check`
//! then passes, whatever the code looks like. Formatted code always has a space after a
//! comma and around `=`, so a place without them shows it.
use proc_macro2::{Delimiter, LineColumn, Spacing, TokenStream, TokenTree};
use std::collections::BTreeSet;

struct Token {
	text: String,
	start: LineColumn,
	end: LineColumn,
	/// Whether it is the first sign of a longer one, such as `==`.
	joint: bool,
	/// Whether it is in a macro that has a style of its own, such as `json!`.
	free: bool,
}

/// The lines of a file that are not formatted.
pub(crate) fn unformatted(text: &str, tokens: TokenStream) -> BTreeSet<usize> {
	let mut flat = Vec::new();
	flatten(tokens, false, &mut flat);
	let mut lines: BTreeSet<usize> = flat
		.array_windows()
		.filter(|window| skipped(window))
		.map(|[_, token, _]| token.start.line)
		.collect();

	// In a file with tabs, spaces before the first word are from somebody's editor.
	let text: Vec<&str> = text.lines().collect();
	if text.iter().any(|line| line.starts_with('\t')) {
		let code = flat.iter().filter(|token| !token.free);
		lines.extend(code.map(|token| token.start).filter_map(|start| {
			let indent = text[start.line - 1].get(..start.column)?;
			(indent.starts_with(' ') && indent.trim().is_empty()).then_some(start.line)
		}));
	}
	lines
}

fn skipped([before, token, after]: &[Token; 3]) -> bool {
	if token.free {
		return false;
	}
	let touches_before = before.end == token.start;
	let touches_after = token.end == after.start;
	let word_follows = after
		.text
		.starts_with(|c: char| c.is_alphanumeric() || "_\"&*(|[{'".contains(c));
	match token.text.as_str() {
		"," => touches_after && word_follows,
		"=" => {
			let part_of_another = before.joint || token.joint;
			touches_before && touches_after && word_follows && !part_of_another
		}
		"{" => touches_before && [")", "else"].contains(&before.text.as_str()),
		_ => false,
	}
}

fn flatten(tokens: TokenStream, free: bool, flat: &mut Vec<Token>) {
	let mut called: Option<String> = None;
	for token in tokens {
		let (start, end) = (token.span().start(), token.span().end());
		let mut push = |text: String, joint: bool| {
			flat.push(Token {
				text,
				start,
				end,
				joint,
				free,
			});
		};
		match token {
			TokenTree::Ident(word) => {
				let word = word.to_string();
				push(word.clone(), false);
				// In `macro_rules! name { ... }`, the body comes after a second word.
				if called.as_deref() != Some("macro_rules") {
					called = Some(word);
				}
			}
			TokenTree::Punct(sign) => {
				push(sign.to_string(), sign.spacing() == Spacing::Joint);
				if sign.as_char() != '!' {
					called = None;
				}
			}
			TokenTree::Literal(value) => {
				push(value.to_string(), false);
				called = None;
			}
			TokenTree::Group(group) => {
				let own_style = called
					.as_deref()
					.is_some_and(|name| ["json", "macro_rules"].contains(&name));
				called = None;
				let (open, close) = match group.delimiter() {
					Delimiter::Brace => ("{", "}"),
					Delimiter::Parenthesis => ("(", ")"),
					Delimiter::Bracket => ("[", "]"),
					Delimiter::None => continue,
				};
				let edge = |text: &str, span: proc_macro2::Span, flat: &mut Vec<Token>| {
					flat.push(Token {
						text: text.into(),
						start: span.start(),
						end: span.end(),
						joint: false,
						free,
					});
				};
				edge(open, group.span_open(), flat);
				flatten(group.stream(), free || own_style, flat);
				edge(close, group.span_close(), flat);
			}
		}
	}
}
