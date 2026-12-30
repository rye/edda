//! Named values, such as economies and atmospheres, as small numbers.
//!
//! A [`Vocabulary`] lists the values of one kind that the model knows. Each has a *code*,
//! which databases store, Eddington's name, and the spellings that sources use. The
//! meaning of a code never changes. The statics of this module are the vocabularies, and
//! [`ALL`] lists them.
//!
//! Game updates add values. So a spelling that a vocabulary doesn't have is not an error
//! but a [`Code::New`] with that spelling. A store gives it a code of its own, from
//! [`FIRST_NEW_CODE`] on: see
//! [`SystemReport::visit_codes`](crate::report::SystemReport::visit_codes). Such a code
//! means something only in that store, and a vocabulary has no name for it.
//!
//! Some vocabularies have the code 0 for a value that is known to be nothing, such as
//! `none` for a planet without an atmosphere. That is not the same as a missing value. In
//! others 0 is a value like any other, such as `anarchy` in [`SECURITY`].
//!
//! ```
//! use edd_galaxy_model::vocabulary::{Code, ECONOMY};
//!
//! let code = ECONOMY.code("$economy_HighTech;").expect("a known economy");
//! assert_eq!(ECONOMY.code("High Tech"), Some(code));
//! assert_eq!(ECONOMY.name_of(code), Some("high_tech"));
//! assert_eq!(ECONOMY.read("Basket weaving"), Some(Code::New("Basket weaving".into())));
//! assert_eq!(ECONOMY.read(""), None);
//! ```
use std::{borrow::Cow, collections::HashMap, sync::OnceLock};

mod lists;
pub use lists::*;

/// Codes below this belong to the model. A store assigns the others.
pub const FIRST_NEW_CODE: i16 = 10_000;

/// A value of a [`Vocabulary`] as a source reported it. The type doesn't say which
/// vocabulary it is from.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Code {
	/// The code of the value. The readers of this crate only give codes of the model.
	/// After a store has replaced its new values, it can also be a code of that store,
	/// from [`FIRST_NEW_CODE`] on.
	Known(i16),
	/// The source's spelling of a value that the model does not know, without spaces
	/// around it. Two spellings of one new value are not equal.
	New(Box<str>),
}

impl Code {
	/// The code, or `None` if the value has none yet.
	#[must_use]
	pub fn known(&self) -> Option<i16> {
		match self {
			Self::Known(code) => Some(*code),
			Self::New(_) => None,
		}
	}
}

/// One value of a [`Vocabulary`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
	/// The number that databases store. It is below [`FIRST_NEW_CODE`].
	pub code: i16,
	/// Eddington's name for the value, the same whatever the source calls it. Most are in
	/// snake case, but some are the game's own, such as the class `K` of a star.
	pub name: Cow<'static, str>,
	/// Other spellings that [`spelling_key`] does not already equate.
	pub(crate) aliases: Vec<Cow<'static, str>>,
}

/// All values of one kind that the model knows, with the spellings of the sources.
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

	/// Reads a source's spelling. `None` if it is blank.
	///
	/// Case, spaces and punctuation don't matter, and neither does a start that only
	/// names the category: `$economy_HighTech;` and `high tech` are the same economy. Any
	/// other text that the vocabulary doesn't have gives [`Code::New`].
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

	/// The code for a spelling, read as by [`Vocabulary::read`]. `None` if it is blank or
	/// not known to the model.
	///
	/// Eddington's own names work too, such as `POWER_STATE.code("stronghold")`.
	/// [`Vocabulary::terms`] lists them.
	#[must_use]
	pub fn code(&self, text: &str) -> Option<i16> {
		self.read(text)?.known()
	}

	/// Eddington's name for a code. `None` if the model doesn't have the code, for
	/// example because a store assigned it.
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
