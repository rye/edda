//! SQL text without its literals.
//!
//! The collector stores and shows statement text, so every value in it must be
//! gone first. `pg_stat_statements` normally replaces constants itself, but it
//! documents cases where it returns the original text, and session text is
//! always original. This scanner follows PostgreSQL's own lexical rules. Where
//! the rules depend on a setting the collector cannot see, or a literal does
//! not end, the rest of the text is dropped instead of guessed at.
use std::iter::Peekable;

pub(super) const TEXT_BYTES: usize = 8 * 1024;
const REDACTED: &str = " [rest removed]";

/// How a backslash before a quote in a plain string is read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Quoting {
	/// `standard_conforming_strings` is known to be on: it is an ordinary character.
	Standard,
	/// Text from a session with unknown settings: both readings are possible, so
	/// scanning stops there.
	Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token<'a> {
	/// Keyword, identifier, quoted identifier, parameter or operator character.
	Text(&'a str),
	Literal,
}

struct Scanner<'a> {
	text: &'a str,
	at: usize,
	quoting: Quoting,
	/// False once the rest of the text had to be dropped.
	complete: bool,
}

impl<'a> Scanner<'a> {
	fn new(text: &'a str, quoting: Quoting) -> Self {
		Self {
			text,
			at: 0,
			quoting,
			complete: true,
		}
	}

	fn byte(&self, at: usize) -> u8 {
		self.text.as_bytes().get(at).copied().unwrap_or(0)
	}

	fn starts(&self, at: usize, pattern: &str) -> bool {
		self.text.as_bytes()[at.min(self.text.len())..].starts_with(pattern.as_bytes())
	}

	fn drop_rest(&mut self) {
		self.at = self.text.len();
		self.complete = false;
	}

	/// Skips whitespace and comments. Returns whether there were any.
	fn skip_blank(&mut self) -> bool {
		let start = self.at;
		loop {
			if is_space(self.byte(self.at)) {
				self.at += 1;
			} else if self.starts(self.at, "--") {
				self.at = self.line_end(self.at);
			} else if self.starts(self.at, "/*") {
				let Some(end) = self.comment_end(self.at) else {
					self.drop_rest();
					return true;
				};
				self.at = end;
			} else {
				return self.at > start;
			}
		}
	}

	fn line_end(&self, at: usize) -> usize {
		self.text.as_bytes()[at..]
			.iter()
			.position(|byte| matches!(byte, b'\n' | b'\r'))
			.map_or(self.text.len(), |offset| at + offset)
	}

	/// Block comments nest in PostgreSQL.
	fn comment_end(&self, mut at: usize) -> Option<usize> {
		let mut depth = 0u32;
		while at < self.text.len() {
			if self.starts(at, "/*") {
				depth += 1;
				at += 2;
			} else if self.starts(at, "*/") {
				depth -= 1;
				at += 2;
				if depth == 0 {
					return Some(at);
				}
			} else {
				at += 1;
			}
		}
		None
	}

	/// End of a quoted run whose opening quote is at `at`. `None` when it does
	/// not end, or when its end depends on an unknown setting.
	fn quoted_end(&self, mut at: usize, quote: u8, escapes: bool) -> Option<usize> {
		at += 1;
		let mut backslashes = 0u32;
		while at < self.text.len() {
			let byte = self.byte(at);
			if byte == b'\\' {
				if escapes {
					at += 2;
				} else {
					backslashes += 1;
					at += 1;
				}
				continue;
			}
			if byte != quote {
				backslashes = 0;
				at += 1;
				continue;
			}
			if quote == b'\'' && backslashes % 2 == 1 && self.quoting == Quoting::Unknown {
				return None;
			}
			backslashes = 0;
			if self.byte(at + 1) == quote {
				at += 2;
				continue;
			}
			at += 1;
			// 'a' <newline> 'b' is one literal, and the second part keeps the
			// escape rules of the first.
			match self.continuation(at) {
				Some(next) if quote == b'\'' => at = next + 1,
				_ => return Some(at),
			}
		}
		None
	}

	/// Position of a quote that continues the string literal ending at `at`.
	fn continuation(&self, mut at: usize) -> Option<usize> {
		let mut newline = false;
		loop {
			let byte = self.byte(at);
			if is_space(byte) {
				newline |= matches!(byte, b'\n' | b'\r');
				at += 1;
			} else if self.starts(at, "--") {
				at = self.line_end(at);
			} else {
				return (newline && byte == b'\'').then_some(at);
			}
		}
	}

	fn literal(&mut self, end: Option<usize>) -> Token<'a> {
		match end {
			Some(end) => self.at = end,
			None => self.drop_rest(),
		}
		Token::Literal
	}

	fn token(&mut self) -> Token<'a> {
		let start = self.at;
		let byte = self.byte(start);
		let next = self.byte(start + 1);
		match byte {
			b'\'' => {
				let end = self.quoted_end(start, b'\'', false);
				return self.literal(end);
			}
			b'e' | b'E' if next == b'\'' => {
				let end = self.quoted_end(start + 1, b'\'', true);
				return self.literal(end);
			}
			b'b' | b'B' | b'x' | b'X' | b'n' | b'N' if next == b'\'' => {
				let end = self.quoted_end(start + 1, b'\'', false);
				return self.literal(end);
			}
			b'u' | b'U' if next == b'&' && self.byte(start + 2) == b'\'' => {
				let end = self.quoted_end(start + 2, b'\'', false);
				return self.literal(end);
			}
			b'"' => return self.quoted_identifier(start),
			b'u' | b'U' if next == b'&' && self.byte(start + 2) == b'"' => {
				return self.quoted_identifier(start + 2);
			}
			b'$' => return self.dollar(),
			b'0'..=b'9' => return self.number(),
			b'.' if next.is_ascii_digit() => return self.number(),
			_ => {}
		}
		if is_identifier_start(byte) {
			while is_identifier_part(self.byte(self.at)) {
				self.at += 1;
			}
		} else {
			self.at += 1;
		}
		Token::Text(&self.text[start..self.at])
	}

	fn quoted_identifier(&mut self, quote: usize) -> Token<'a> {
		let start = self.at;
		if let Some(end) = self.quoted_end(quote, b'"', false) {
			self.at = end;
			Token::Text(&self.text[start..end])
		} else {
			self.drop_rest();
			Token::Literal
		}
	}

	/// `$1`, `$$...$$`, `$tag$...$tag$` or a stray dollar sign.
	fn dollar(&mut self) -> Token<'a> {
		let start = self.at;
		let mut at = start + 1;
		if self.byte(at).is_ascii_digit() {
			while self.byte(at).is_ascii_digit() {
				at += 1;
			}
			self.at = at;
			return Token::Text(&self.text[start..at]);
		}
		if is_identifier_start(self.byte(at)) {
			while is_identifier_part(self.byte(at)) && self.byte(at) != b'$' {
				at += 1;
			}
		}
		if self.byte(at) == b'$' {
			let tag = &self.text[start..=at];
			let end = self.text[at + 1..]
				.find(tag)
				.map(|offset| at + 1 + offset + tag.len());
			return self.literal(end);
		}
		self.at = start + 1;
		Token::Text("$")
	}

	/// Takes every character that could belong to the number, including forms
	/// PostgreSQL rejects, so no digits are left behind.
	fn number(&mut self) -> Token<'a> {
		loop {
			let byte = self.byte(self.at);
			let exponent = matches!(byte, b'e' | b'E')
				&& matches!(self.byte(self.at + 1), b'+' | b'-')
				&& self.byte(self.at + 2).is_ascii_digit();
			if exponent {
				self.at += 2;
			} else if byte == b'.' || (byte != b'$' && is_identifier_part(byte)) {
				self.at += 1;
			} else {
				return Token::Literal;
			}
		}
	}
}

/// Yields each token and whether blank space or a comment preceded it.
impl<'a> Iterator for Scanner<'a> {
	type Item = (bool, Token<'a>);

	fn next(&mut self) -> Option<Self::Item> {
		let blank = self.skip_blank();
		(self.at < self.text.len()).then(|| (blank, self.token()))
	}
}

fn is_space(byte: u8) -> bool {
	matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn is_identifier_start(byte: u8) -> bool {
	byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

fn is_identifier_part(byte: u8) -> bool {
	is_identifier_start(byte) || byte.is_ascii_digit() || byte == b'$'
}

/// Replaces every literal with `?`, drops comments, collapses blank space and
/// keeps at most `limit` bytes.
pub(super) fn scrub(text: &str, quoting: Quoting, limit: usize) -> String {
	let mut scanner = Scanner::new(text, quoting);
	let mut out = String::with_capacity(text.len().min(limit));
	while out.len() <= limit
		&& let Some((blank, token)) = scanner.next()
	{
		if blank && !out.is_empty() {
			out.push(' ');
		}
		match token {
			Token::Text(text) => out.push_str(text),
			Token::Literal => out.push('?'),
		}
	}
	if !scanner.complete {
		truncate(&mut out, limit.saturating_sub(REDACTED.len()));
		out.push_str(REDACTED);
	}
	truncate(&mut out, limit);
	out
}

/// Shortens `text` to at most `limit` bytes without splitting a character.
pub(super) fn truncate(text: &mut String, limit: usize) {
	if text.len() > limit {
		let mut end = limit;
		while !text.is_char_boundary(end) {
			end -= 1;
		}
		text.truncate(end);
	}
}

/// Whether `text` is exactly one statement that `EXPLAIN` can plan. The plan is
/// requested over the simple query protocol, which would run everything after
/// a semicolon, so this check keeps session text from executing. It holds only
/// on a connection with `standard_conforming_strings` on.
pub(super) fn is_single_plannable_statement(text: &str) -> bool {
	let mut scanner = Scanner::new(text, Quoting::Standard);
	let plannable = match scanner.next() {
		Some((_, Token::Text(word))) => ["select", "insert", "update", "delete", "merge", "with"]
			.iter()
			.any(|keyword| word.eq_ignore_ascii_case(keyword)),
		_ => false,
	};
	let mut tokens = Tokens(scanner.by_ref()).peekable();
	plannable && one_statement(&mut tokens) && {
		drop(tokens);
		scanner.complete
	}
}

struct Tokens<'a, 'b>(&'b mut Scanner<'a>);

impl<'a> Iterator for Tokens<'a, '_> {
	type Item = Token<'a>;

	fn next(&mut self) -> Option<Self::Item> {
		self.0.next().map(|(_, token)| token)
	}
}

fn one_statement<'a>(tokens: &mut Peekable<impl Iterator<Item = Token<'a>>>) -> bool {
	while let Some(token) = tokens.next() {
		if token == Token::Text(";") {
			return tokens.peek().is_none();
		}
	}
	true
}

#[cfg(test)]
mod tests {
	use super::*;

	fn clean(text: &str) -> String {
		scrub(text, Quoting::Unknown, TEXT_BYTES)
	}

	#[test]
	fn literals_become_placeholders() {
		for (text, expected) in [
			("SELECT 'secret'", "SELECT ?"),
			("SELECT 'it''s secret', 2", "SELECT ?, ?"),
			(r"SELECT E'a\'secret' , x", "SELECT ? , x"),
			(r"SELECT e'\\' , x", "SELECT ? , x"),
			("SELECT B'0101', x'1F', N'secret'", "SELECT ?, ?, ?"),
			(r"SELECT U&'\0441secret' UESCAPE '!'", "SELECT ? UESCAPE ?"),
			("SELECT $$secret$$, $1", "SELECT ?, $1"),
			("SELECT $a$ $b$ secret $$ $a$ + $12", "SELECT ? + $12"),
			("SELECT $é$secret$é$", "SELECT ?"),
			(
				"SELECT 42, 4.2, .42, 4e2, 4.2E-10, 0x2A, 0b10, 0o7, 4_200",
				"SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?",
			),
			("SELECT -42, a[1:2], 1..9", "SELECT -?, a[?:?], ?"),
			("SELECT 42secret, 42é", "SELECT ?, ?"),
			("a='x'::text and b=1", "a=?::text and b=?"),
			// One literal in PostgreSQL, and the second part keeps E rules.
			("SELECT E'a'\n 'b\\'secret' , x", "SELECT ? , x"),
			("SELECT 'a' -- note\n 'secret', x", "SELECT ?, x"),
			("SELECT 'a' 'secret'", "SELECT ? ?"),
		] {
			assert_eq!(clean(text), expected, "{text}");
		}
	}

	#[test]
	fn names_parameters_and_digits_in_names_survive() {
		for text in [
			"SELECT t1.col2, \"Odd \"\"1 name\" FROM edda_galaxy.entity WHERE id = $1",
			"SELECT U&\"d\\0061t\" FROM a$1$b",
			"SELECT data -> $1 ->> $2 FROM système",
			"SELECT e, b, x, u & v FROM n",
		] {
			assert_eq!(clean(text), text);
		}
	}

	#[test]
	fn comments_and_blank_space_collapse() {
		assert_eq!(
			clean("SELECT /* 'secret' /* nested */ 1 */ a -- secret 'x\n\t, b"),
			"SELECT a , b"
		);
		assert_eq!(clean("  SELECT\r\n\r\n a  "), "SELECT a");
		assert_eq!(clean("a--secret"), "a");
		assert_eq!(clean("a+/*secret*/b"), "a+ b");
		assert_eq!(clean(""), "");
	}

	#[test]
	fn unterminated_literals_never_leak_their_tail() {
		for text in [
			"SELECT 'secret",
			"SELECT 'x'' secret",
			r"SELECT E'x\' secret",
			r"SELECT E'secret\",
			"SELECT $$ secret",
			"SELECT $tag$ secret $ta",
			"SELECT $tag$ secret $$",
			"SELECT /* secret",
			"SELECT /* /* */ secret",
			"SELECT \"secret",
			"SELECT U&\"secret",
			"SELECT X'secret",
		] {
			let cleaned = clean(text);
			assert!(!cleaned.contains("secret"), "{text}: {cleaned}");
			assert!(cleaned.ends_with(REDACTED), "{text}: {cleaned}");
		}
	}

	#[test]
	fn a_backslash_before_a_quote_is_ambiguous_for_unknown_sessions() {
		// With standard_conforming_strings off the first literal continues, so
		// `secret` would be a value rather than an identifier.
		for text in [
			r"SELECT 'a\' secret '",
			r"SELECT 'a\'' secret '",
			r"SELECT 'a\\\' secret '",
		] {
			assert!(!clean(text).contains("secret"), "{text}");
		}
		assert_eq!(clean(r"SELECT 'a\\', b"), "SELECT ?, b");
		assert_eq!(
			scrub(r"a ~~ 'x\' AND b", Quoting::Standard, TEXT_BYTES),
			"a ~~ ? AND b"
		);
	}

	#[test]
	fn text_is_capped_on_a_character_boundary() {
		let long = "é".repeat(TEXT_BYTES);
		let cleaned = clean(&long);
		assert_eq!(cleaned.len(), TEXT_BYTES);
		assert!(cleaned.chars().all(|ch| ch == 'é'));
		let cleaned = scrub(&format!("a{long}"), Quoting::Unknown, 16);
		assert_eq!(cleaned.len(), 15);
		let cleaned = clean(&format!("{long} 'secret"));
		assert!(cleaned.len() <= TEXT_BYTES && !cleaned.contains("secret"));
	}

	#[test]
	fn only_one_plannable_statement_is_accepted() {
		for text in [
			"SELECT 1",
			" /* a; b */ select ';' ; -- done; really\n ",
			"WITH a AS (SELECT $1) SELECT * FROM a;",
			"INSERT INTO t VALUES ($$;$$, $a$;$$;$a$, E'\\';')",
			"UPDATE t SET \"a;b\" = 1",
			"DELETE FROM t",
			"MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE",
			r"SELECT 'a\' , ';'",
		] {
			assert!(is_single_plannable_statement(text), "{text}");
		}
		for text in [
			"",
			";",
			"SELECT 1; DROP TABLE t",
			"SELECT 1;;",
			"SELECT '1'; DROP TABLE t; --'",
			r"SELECT 'a\'; DROP TABLE t; --'",
			"SELECT $$a$$; DROP TABLE t; --$$",
			"SELECT $a$ $b$ $a$; DROP TABLE t",
			"SELECT /* /* */ */ 1; DROP TABLE t",
			"SELECT a$$; DROP TABLE t; --$$",
			"SELECT 1 -- a\r; DROP TABLE t",
			"SELECT E'a'\n'\\'; DROP TABLE t; --'; DROP TABLE t",
			"SELECT 'unterminated",
			"SELECT /* unterminated",
			"DROP TABLE t",
			"EXPLAIN ANALYZE DELETE FROM t",
			"CREATE TABLE t AS SELECT 1",
			"BEGIN",
			"(SELECT 1)",
			"'SELECT'",
			"\"select\" 1",
		] {
			assert!(!is_single_plannable_statement(text), "{text}");
		}
	}
}
