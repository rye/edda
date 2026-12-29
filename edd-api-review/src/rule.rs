//! The design rules, each in its own module, and the documentation rules.
pub(crate) mod docs;
mod private_fields;
mod swappable_arguments;
mod untyped_json;

use crate::api::Api;
use docs::Inventory;
use rustdoc_types::Item;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rule {
	PrivateFields,
	UntypedJson,
	SwappableArguments,
	MissingDocs,
	MissingExamples,
}

impl Rule {
	pub(crate) const ALL: [Self; 5] = [
		Self::PrivateFields,
		Self::UntypedJson,
		Self::SwappableArguments,
		Self::MissingDocs,
		Self::MissingExamples,
	];

	pub(crate) fn name(self) -> &'static str {
		match self {
			Self::PrivateFields => "private-fields",
			Self::UntypedJson => "untyped-json",
			Self::SwappableArguments => "swappable-arguments",
			Self::MissingDocs => "missing-docs",
			Self::MissingExamples => "missing-examples",
		}
	}

	/// What it reports, with the entry in the Rust API Guidelines.
	pub(crate) fn summary(self) -> &'static str {
		match self {
			Self::PrivateFields => {
				"Public fields on a type with public `&mut self` methods (C-STRUCT-PRIVATE)"
			}
			Self::UntypedJson => {
				"Public function that returns serde_json's `Value` or `Map` (C-CUSTOM-TYPE)"
			}
			Self::SwappableArguments => {
				"Neighboring arguments of the same primitive or string type (C-NEWTYPE)"
			}
			Self::MissingDocs => "Authored item has no documentation prose outside fences",
			Self::MissingExamples => "Public item has no nonempty Rust doctest fence",
		}
	}

	pub(crate) fn check(self, api: &Api, inventory: &Inventory<'_>) -> Vec<Finding> {
		match self {
			Self::PrivateFields => private_fields::check(api),
			Self::UntypedJson => untyped_json::check(api),
			Self::SwappableArguments => swappable_arguments::check(api),
			Self::MissingDocs | Self::MissingExamples => inventory.check(self),
		}
	}
}

/// One match, in the order in which a report lists them.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Finding {
	/// The path of the item, with what the rule saw there.
	pub(crate) subject: String,
	pub(crate) file: String,
	pub(crate) line: usize,
	pub(crate) item: rustdoc_types::Id,
	pub(crate) paths: Vec<String>,
	pub(crate) kind: Option<&'static str>,
	pub(crate) scope: &'static str,
}

impl Finding {
	fn new(subject: String, item: &Item) -> Self {
		let (file, line) = item.span.as_ref().map_or_else(
			|| ("(generated)".to_owned(), 0),
			|span| (span.filename.display().to_string(), span.begin.0),
		);
		Self {
			subject,
			file,
			line,
			item: item.id,
			paths: Vec::new(),
			kind: None,
			scope: "public",
		}
	}
}

impl fmt::Display for Finding {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{}:{}  {}", self.file, self.line, self.subject)
	}
}
