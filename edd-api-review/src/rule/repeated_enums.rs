//! Reports enums of plain names that have the names of another one.
//!
//! Two types for the same values need code between them, and can drift apart.
use super::{Finding, docs::Inventory};
use rustdoc_types::{Crate, Item, ItemEnum, VariantKind};
use std::collections::BTreeSet;

/// The enums of plain names in all reviewed libraries, by path.
#[derive(Default)]
pub(crate) struct Enums(Vec<(String, BTreeSet<String>)>);

impl Enums {
	pub(crate) fn add(&mut self, inventory: &Inventory<'_>) {
		let enums = enums(inventory);
		self.0
			.extend(enums.map(|(finding, names)| (finding.subject, names)));
	}
}

/// Reports each pair once, at the enum with the later path. A pair has the same subject
/// whatever else is reviewed.
pub(super) fn check<'a>(inventory: &Inventory<'a>, all: &Enums) -> Vec<Finding<'a>> {
	let mut findings = Vec::new();
	for (finding, names) in enums(inventory) {
		let earlier = all.0.iter().filter(|(path, _)| *path < finding.subject);
		for (path, _) in earlier.filter(|(_, others)| are_alike(&names, others)) {
			let mut finding = inventory.finding(finding.scope, finding.item.id);
			finding.subject = format!("{} (like {path})", finding.subject);
			findings.push(finding);
		}
	}
	findings
}

/// Whether one has all names of the other, and at most twice as many.
fn are_alike(a: &BTreeSet<String>, b: &BTreeSet<String>) -> bool {
	let (few, many) = if a.len() < b.len() { (a, b) } else { (b, a) };
	few.len() >= 2 && many.len() <= 2 * few.len() && few.is_subset(many)
}

fn enums<'a>(inventory: &Inventory<'a>) -> impl Iterator<Item = (Finding<'a>, BTreeSet<String>)> {
	inventory.authored().filter_map(|authored| {
		let names = names(authored.description, authored.item)?;
		Some((inventory.finding(authored.scope, authored.item.id), names))
	})
}

/// The variants of an enum, if none of them has data.
pub(super) fn names(description: &Crate, item: &Item) -> Option<BTreeSet<String>> {
	let ItemEnum::Enum(kind) = &item.inner else {
		return None;
	};
	let names = kind.variants.iter().map(|id| {
		let variant = description.index.get(id)?;
		match &variant.inner {
			ItemEnum::Variant(plain) if matches!(plain.kind, VariantKind::Plain) => {
				variant.name.clone()
			}
			_ => None,
		}
	});
	names.collect()
}

#[cfg(test)]
mod tests {
	use super::are_alike;

	#[test]
	fn alike_enums_share_all_names_of_one() {
		let set = |names: &str| names.split(' ').map(str::to_owned).collect();
		for (a, b, expected) in [
			("Raw Encoded", "Encoded Raw", true),
			("Raw Encoded Other", "Encoded Raw", true),
			("A B C D", "A B", true),
			("A B C D E", "A B", false),
			("A B C", "A B D", false),
			("A", "A", false),
		] {
			assert_eq!(are_alike(&set(a), &set(b)), expected, "{a} and {b}");
			assert_eq!(are_alike(&set(b), &set(a)), expected, "{b} and {a}");
		}
	}
}
