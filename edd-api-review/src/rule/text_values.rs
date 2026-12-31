//! Reports text arguments and fields that may stand for one of a few values.
//!
//! With text, a caller can misspell a value or forget a case.
use super::{Finding, docs::Inventory};
use crate::{
	api::{Api, is_text},
	callers::Caller,
	comparisons::Comparisons,
};
use rustdoc_types::{Id, ItemEnum};
use std::collections::BTreeMap;

/// Names that promise a small set of values. Others need a comparison as evidence.
const NAMES: [&str; 6] = ["kind", "mode", "outcome", "phase", "state", "status"];

pub(super) fn check<'a>(
	api: &'a Api,
	inventory: &Inventory<'a>,
	comparisons: &Comparisons,
) -> Vec<Finding<'a>> {
	let functions = api.functions().filter_map(|public| {
		let inputs = public.function.sig.inputs.iter();
		let names: Vec<_> = inputs
			.filter(|(name, kind)| is_promised(name) && api.is_text(kind))
			.map(|(name, _)| name.as_str())
			.collect();
		let subject = format!("{} ({})", public.path, names.join(", "));
		(!names.is_empty()).then(|| Finding::new(subject, public.item))
	});
	let mut findings: Vec<_> = functions.collect();
	findings.extend(types(inventory, comparisons));
	findings
}

/// A finding for each type with such fields, private ones too if the inventory has them.
fn types<'a>(inventory: &Inventory<'a>, comparisons: &Comparisons) -> Vec<Finding<'a>> {
	let mut types = BTreeMap::<(&'static str, Id), Vec<(String, Vec<Caller>)>>::new();
	for part in inventory.authored() {
		let (ItemEnum::StructField(kind), Some((owner, path))) = (&part.item.inner, part.owner)
		else {
			continue;
		};
		let name = part.item.name.as_deref().unwrap_or_default();
		// The name of a thing is any text, even if code knows one of them.
		if !is_text(part.description, kind)
			|| name == "name"
			|| name.starts_with(|first: char| first.is_ascii_digit())
		{
			continue;
		}
		let compared = comparisons.of(name);
		if is_promised(name) || !compared.is_empty() {
			let fields = types.entry((part.scope, owner)).or_default();
			fields.push((path, compared));
		}
	}
	let findings = types.into_iter().map(|((scope, owner), fields)| {
		let mut finding = inventory.finding(scope, owner);
		let names: Vec<_> = fields.iter().map(|(name, _)| name.as_str()).collect();
		finding.subject = format!("{} ({})", finding.subject, names.join(", "));
		finding.compared_in = merged(fields.into_iter().flat_map(|(_, compared)| compared));
		finding
	});
	findings.collect()
}

fn is_promised(name: &str) -> bool {
	let last = name.rsplit('_').next().unwrap_or(name);
	NAMES.contains(&last)
}

/// One entry for each file.
fn merged(places: impl Iterator<Item = Caller>) -> Vec<Caller> {
	let mut files = BTreeMap::<_, Caller>::new();
	for mut place in places {
		if let Some(known) = files.get_mut(&place.file) {
			known.lines.append(&mut place.lines);
			known.lines.sort_unstable();
			known.lines.dedup();
		} else {
			files.insert(place.file.clone(), place);
		}
	}
	files.into_values().collect()
}
