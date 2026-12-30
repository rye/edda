//! Reports enums of plain names that refuse any other name when they are read.
//!
//! If another program can extend the list, its next release turns into an error.
use super::{Finding, docs::Inventory};
use crate::api::traits;
use rustdoc_types::{Attribute, Crate, Item, ItemEnum, VariantKind};

/// Traits of a type that names choices for a caller. An unknown choice is the caller's
/// mistake, so that refusing it is right.
const CHOICES: [&str; 2] = ["JsonSchema", "ValueEnum"];

pub(super) fn check<'a>(inventory: &Inventory<'a>) -> Vec<Finding<'a>> {
	inventory
		.authored()
		.filter(|authored| is_closed(authored.description, authored.item))
		.map(|authored| inventory.finding(authored.scope, authored.item.id))
		.collect()
}

/// Whether it is an enum of plain names whose derived `Deserialize` knows only those.
fn is_closed(description: &Crate, item: &Item) -> bool {
	let ItemEnum::Enum(kind) = &item.inner else {
		return false;
	};
	let derived = traits(description, item).any(|found| found == ("Deserialize", true));
	let choice = traits(description, item).any(|(name, _)| CHOICES.contains(&name));
	// `from` leaves the decision to another type.
	let converted = has_option(item, "from") || has_option(item, "try_from");
	derived
		&& !choice
		&& !converted
		&& kind.variants.iter().all(|id| {
			description.index.get(id).is_some_and(|variant| {
				let plain = matches!(
					&variant.inner,
					ItemEnum::Variant(variant) if matches!(variant.kind, VariantKind::Plain)
				);
				plain && !has_option(variant, "other")
			})
		})
}

/// Whether an item has an option such as `other` in one of its `serde` attributes.
fn has_option(item: &Item, option: &str) -> bool {
	item.attrs.iter().any(|attribute| {
		let Attribute::Other(text) = attribute else {
			return false;
		};
		let options = text
			.strip_prefix("#[serde(")
			.and_then(|text| text.strip_suffix(")]"));
		options.is_some_and(|options| {
			options
				.split(',')
				.any(|part| part.split('=').next().unwrap_or(part).trim() == option)
		})
	})
}
