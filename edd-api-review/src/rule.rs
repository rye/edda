//! The design rules, each in its own module, and the documentation rules.
mod closed_values;
pub(crate) mod docs;
mod enum_traits;
mod foreign_reexports;
mod glob_reexports;
mod not_send;
mod plain_durations;
mod private_fields;
pub(crate) mod repeated_enums;
mod several_paths;
mod swappable_arguments;
mod switch_arguments;
mod text_values;
mod unnamed_parts;
mod untyped_json;
mod unused_items;
mod weak_errors;

use crate::{api::Api, callers::Caller, comparisons::Comparisons, uses::Uses};
use docs::Inventory;
use repeated_enums::Enums;
use rustdoc_types::{Item, Type};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rule {
	PrivateFields,
	UntypedJson,
	SwappableArguments,
	SwitchArguments,
	TextValues,
	ClosedValues,
	RepeatedEnums,
	EnumTraits,
	PlainDurations,
	UnnamedParts,
	WeakErrors,
	GlobReexports,
	ForeignReexports,
	SeveralPaths,
	NotSend,
	UnusedItems,
	MissingSummaries,
	MissingDocs,
	MissingExamples,
}

impl Rule {
	pub(crate) const ALL: [Self; 19] = [
		Self::PrivateFields,
		Self::UntypedJson,
		Self::SwappableArguments,
		Self::SwitchArguments,
		Self::TextValues,
		Self::ClosedValues,
		Self::RepeatedEnums,
		Self::EnumTraits,
		Self::PlainDurations,
		Self::UnnamedParts,
		Self::WeakErrors,
		Self::GlobReexports,
		Self::ForeignReexports,
		Self::SeveralPaths,
		Self::NotSend,
		Self::UnusedItems,
		Self::MissingSummaries,
		Self::MissingDocs,
		Self::MissingExamples,
	];

	pub(crate) fn named(name: &str) -> Option<Self> {
		Self::ALL.into_iter().find(|rule| rule.name() == name)
	}

	/// Whether it runs when no rule is selected. The rules for missing documentation
	/// report most of a crate, which would bury the few design leads.
	pub(crate) fn runs_by_default(self) -> bool {
		!matches!(self, Self::MissingDocs | Self::MissingExamples)
	}

	pub(crate) fn name(self) -> &'static str {
		match self {
			Self::PrivateFields => "private-fields",
			Self::UntypedJson => "untyped-json",
			Self::SwappableArguments => "swappable-arguments",
			Self::SwitchArguments => "switch-arguments",
			Self::TextValues => "text-values",
			Self::ClosedValues => "closed-values",
			Self::RepeatedEnums => "repeated-enums",
			Self::EnumTraits => "enum-traits",
			Self::PlainDurations => "plain-durations",
			Self::UnnamedParts => "unnamed-parts",
			Self::WeakErrors => "weak-errors",
			Self::GlobReexports => "glob-reexports",
			Self::ForeignReexports => "foreign-reexports",
			Self::SeveralPaths => "several-paths",
			Self::NotSend => "not-send",
			Self::UnusedItems => "unused-items",
			Self::MissingSummaries => "missing-summaries",
			Self::MissingDocs => "missing-docs",
			Self::MissingExamples => "missing-examples",
		}
	}

	/// What it reports, with the guideline that asks for it, if there is one.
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
			Self::SwitchArguments => {
				"`bool` argument of a public function, which may choose between two functions \
				 (C-CUSTOM-TYPE)"
			}
			Self::TextValues => {
				"Text that may stand for one of a few values, by its name or by comparisons with \
				 literals (C-CUSTOM-TYPE)"
			}
			Self::ClosedValues => {
				"Enum whose derived `Deserialize` refuses a name that it does not know"
			}
			Self::RepeatedEnums => "Enum with the same names as another one",
			Self::EnumTraits => {
				"Enum of plain names that is not `Copy` or not `Eq` (C-COMMON-TRAITS)"
			}
			Self::PlainDurations => {
				"Number argument with a unit of time in its name (C-NEWTYPE, M-STRONG-TYPES)"
			}
			Self::UnnamedParts => {
				"Tuple of numbers, of two equal types or of more than two parts in a signature or \
				 public field (C-CUSTOM-TYPE)"
			}
			Self::WeakErrors => {
				"Public function whose error does not implement `Error` (C-GOOD-ERR)"
			}
			Self::GlobReexports => {
				"Reexport of everything in a module of the crate (M-NO-GLOB-REEXPORTS)"
			}
			Self::ForeignReexports => {
				"Public reexport of another crate's item (M-FOREIGN-REEXPORTS)"
			}
			Self::SeveralPaths => {
				"Item of the crate that callers reach through several public paths \
				 (M-SINGLE-ITEM-PATH)"
			}
			Self::NotSend => {
				"Public type that cannot move to another thread (C-SEND-SYNC, M-TYPES-SEND)"
			}
			Self::UnusedItems => {
				"Public item that no code in the workspace names, or only its tests"
			}
			Self::MissingSummaries => {
				"Public item whose documentation does not start with text, or function whose \
				 first paragraph is long (M-FIRST-DOC-SENTENCE)"
			}
			Self::MissingDocs => "Authored item has no documentation prose outside fences",
			Self::MissingExamples => "Public item has no nonempty Rust doctest fence",
		}
	}

	/// Whether `--internal` adds items that callers cannot reach to it.
	pub(crate) fn has_internal_items(self) -> bool {
		matches!(
			self,
			Self::TextValues | Self::ClosedValues | Self::RepeatedEnums | Self::MissingDocs
		)
	}

	/// Whether it needs more than one library, so that a review of some of them finds less.
	pub(crate) fn compares_libraries(self) -> bool {
		self == Self::RepeatedEnums
	}

	pub(crate) fn check<'a>(self, library: &Library<'_, 'a>) -> Vec<Finding<'a>> {
		let Library {
			api,
			inventory,
			comparisons,
			uses,
			enums,
		} = *library;
		match self {
			Self::PrivateFields => private_fields::check(api),
			Self::UntypedJson => untyped_json::check(api),
			Self::SwappableArguments => swappable_arguments::check(api),
			Self::SwitchArguments => switch_arguments::check(api),
			Self::TextValues => text_values::check(api, inventory, comparisons),
			Self::ClosedValues => closed_values::check(inventory),
			Self::RepeatedEnums => repeated_enums::check(inventory, enums),
			Self::EnumTraits => enum_traits::check(api),
			Self::PlainDurations => plain_durations::check(api),
			Self::UnnamedParts => unnamed_parts::check(api),
			Self::WeakErrors => weak_errors::check(api),
			Self::GlobReexports => glob_reexports::check(api),
			Self::ForeignReexports => foreign_reexports::check(api),
			Self::SeveralPaths => several_paths::check(api),
			Self::NotSend => not_send::check(api),
			Self::UnusedItems => unused_items::check(api, uses),
			Self::MissingSummaries | Self::MissingDocs | Self::MissingExamples => {
				inventory.check(self)
			}
		}
	}
}

/// What the rules know about a library.
pub(crate) struct Library<'l, 'a> {
	pub(crate) api: &'a Api,
	pub(crate) inventory: &'l Inventory<'a>,
	pub(crate) comparisons: &'l Comparisons,
	pub(crate) uses: &'l Uses,
	/// Of all reviewed libraries.
	pub(crate) enums: &'l Enums,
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
	/// Where code compares the text with literals, if that is why it matches.
	pub(crate) compared_in: Vec<Caller>,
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
			compared_in: Vec::new(),
			items: Vec::new(),
		}
	}
}

/// Whether a type is one of the language for numbers.
fn is_number(kind: &Type) -> bool {
	const NUMBERS: [&str; 14] = [
		"u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
		"f32", "f64",
	];
	matches!(kind, Type::Primitive(name) if NUMBERS.contains(&name.as_str()))
}

/// Where an item is, for a report.
pub(crate) fn source(item: &Item) -> Option<(&Path, usize)> {
	let span = item.span.as_ref()?;
	Some((&span.filename, span.begin.0))
}
