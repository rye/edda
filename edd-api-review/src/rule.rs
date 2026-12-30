//! The design rules, each in its own module, and the documentation rules.
pub(crate) mod docs;
mod private_fields;
mod swappable_arguments;
mod untyped_json;

use crate::api::Api;
use docs::Inventory;
use rustdoc_types::Item;
use std::path::Path;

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

	/// Whether it runs when no rule is selected. The documentation rules report
	/// most of a crate, which would bury the few design leads.
	pub(crate) fn runs_by_default(self) -> bool {
		!matches!(self, Self::MissingDocs | Self::MissingExamples)
	}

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
				"Public function that returns serde_json's `Value` or `Map`, or a type with one in a \
				 public field (C-CUSTOM-TYPE)"
			}
			Self::SwappableArguments => {
				"Neighboring arguments of the same primitive or string type (C-NEWTYPE)"
			}
			Self::MissingDocs => "Authored item has no documentation prose outside fences",
			Self::MissingExamples => "Public item has no nonempty Rust doctest fence",
		}
	}

	pub(crate) fn check<'a>(self, api: &'a Api, inventory: &Inventory<'a>) -> Vec<Finding<'a>> {
		match self {
			Self::PrivateFields => private_fields::check(api),
			Self::UntypedJson => untyped_json::check(api),
			Self::SwappableArguments => swappable_arguments::check(api),
			Self::MissingDocs | Self::MissingExamples => inventory.check(self),
		}
	}
}

/// One match.
pub(crate) struct Finding<'a> {
	/// The path of the item, with what the rule saw there.
	pub(crate) subject: String,
	pub(crate) item: &'a Item,
	/// Empty for the public paths of the item.
	pub(crate) paths: Vec<String>,
	pub(crate) kind: Option<&'static str>,
	pub(crate) scope: &'static str,
	/// Public functions that return the type, if that is why it matches.
	pub(crate) returned_by: Vec<String>,
	/// What lacks documentation: the item itself, or parts of it. Empty for the
	/// design rules.
	pub(crate) items: Vec<Undocumented<'a>>,
}

pub(crate) struct Undocumented<'a> {
	pub(crate) item: &'a Item,
	pub(crate) kind: &'static str,
	/// Its path below the subject. `None` for the subject itself.
	pub(crate) name: Option<String>,
	pub(crate) paths: Vec<String>,
}

impl<'a> Finding<'a> {
	fn new(subject: String, item: &'a Item) -> Self {
		Self {
			subject,
			item,
			paths: Vec::new(),
			kind: docs::kind(item, false),
			scope: "public",
			returned_by: Vec::new(),
			items: Vec::new(),
		}
	}
}

/// Where an item is, for a report.
pub(crate) fn source(item: &Item) -> Option<(&Path, usize)> {
	let span = item.span.as_ref()?;
	Some((&span.filename, span.begin.0))
}
