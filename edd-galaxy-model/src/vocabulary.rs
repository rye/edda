//! Named values, such as economies and atmospheres, stored as small codes.
//!
//! A vocabulary lists the values the model knows: a code that databases store,
//! Eddington's name for it, and the spellings that sources use. Sources add values
//! over time, so an unfamiliar spelling is a [`Code::New`] value rather than an
//! error. A store gives it a code from [`FIRST_NEW_CODE`] on.
use std::{borrow::Cow, collections::HashMap, sync::OnceLock};

mod lists;
pub use lists::*;

/// Codes below this belong to the model. A store assigns the others.
pub const FIRST_NEW_CODE: i16 = 10_000;

/// A value as a source reported it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Code {
	Known(i16),
	/// The source's spelling of a value that the model does not know.
	New(Box<str>),
}

impl Code {
	#[must_use]
	pub fn known(&self) -> Option<i16> {
		match self {
			Self::Known(code) => Some(*code),
			Self::New(_) => None,
		}
	}
}

/// One value of a vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
	pub code: i16,
	pub name: Cow<'static, str>,
	/// Other spellings that [`spelling_key`] does not already equate.
	pub(crate) aliases: Vec<Cow<'static, str>>,
}

/// A list of values.
pub struct Vocabulary {
	/// The name by which a store groups the codes.
	pub name: &'static str,
	/// Start of a source's symbol that names the category and not the value.
	prefixes: &'static [&'static str],
	terms: fn() -> Vec<Term>,
	index: OnceLock<Index>,
}

impl std::fmt::Debug for Vocabulary {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Vocabulary")
			.field("name", &self.name)
			.finish_non_exhaustive()
	}
}

struct Index {
	terms: Vec<Term>,
	codes: HashMap<String, i16>,
}

/// A spelling without the differences in case, spacing and punctuation:
/// `$economy_HighTech;` and `Economy high-tech` agree.
fn spelling_key(text: &str) -> String {
	text.chars()
		.filter(|c| c.is_alphanumeric())
		.flat_map(char::to_lowercase)
		.collect()
}

impl Vocabulary {
	const fn new(
		name: &'static str,
		prefixes: &'static [&'static str],
		terms: fn() -> Vec<Term>,
	) -> Self {
		Self {
			name,
			prefixes,
			terms,
			index: OnceLock::new(),
		}
	}

	fn index(&self) -> &Index {
		self.index.get_or_init(|| {
			let terms = (self.terms)();
			let codes = terms
				.iter()
				.flat_map(|term| {
					std::iter::once(&term.name)
						.chain(&term.aliases)
						.map(|spelling| (spelling_key(spelling), term.code))
				})
				.collect();
			Index { terms, codes }
		})
	}

	/// The values that the model knows, in the order of their codes.
	pub fn terms(&self) -> &[Term] {
		&self.index().terms
	}

	/// Reads a source's spelling. `None` means that it is blank.
	#[must_use]
	pub fn read(&self, text: &str) -> Option<Code> {
		let key = spelling_key(text);
		if key.is_empty() {
			return None;
		}
		let codes = &self.index().codes;
		let code = codes.get(&key).or_else(|| {
			self.prefixes
				.iter()
				.filter_map(|prefix| key.strip_prefix(prefix))
				.find_map(|rest| codes.get(rest))
		});
		Some(code.map_or_else(|| Code::New(text.trim().into()), |&code| Code::Known(code)))
	}

	/// The code of a value that the model knows.
	#[must_use]
	pub fn code(&self, text: &str) -> Option<i16> {
		self.read(text)?.known()
	}

	/// Eddington's name for a code of the model.
	#[must_use]
	pub fn name_of(&self, code: i16) -> Option<&str> {
		let terms = self.terms();
		terms
			.binary_search_by_key(&code, |term| term.code)
			.ok()
			.map(|found| &*terms[found].name)
	}
}

#[cfg(test)]
mod tests;
