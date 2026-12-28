//! Authored documentation inventory, independent of design-rule traversal.
use super::{Finding, Rule};
use crate::api::Api;
use rustdoc_types::{Attribute, Crate, Id, Item, ItemEnum, StructKind, VariantKind, Visibility};
use std::collections::{BTreeMap, HashSet};

/// A public item or internal implementation item with its reachable paths.
pub(crate) struct Entry<'a> {
	item: &'a Item,
	paths: Vec<String>,
	kind: &'static str,
}

fn kind(item: &Item, root: bool) -> Option<&'static str> {
	Some(match item.inner {
		ItemEnum::Module(_) if root => "crate",
		ItemEnum::Module(_) => "module",
		ItemEnum::Struct(_) => "struct",
		ItemEnum::Union(_) => "union",
		ItemEnum::Enum(_) => "enum",
		ItemEnum::Variant(_) => "variant",
		ItemEnum::StructField(_) => "field",
		ItemEnum::Function(_) => "function",
		ItemEnum::Trait(_) => "trait",
		ItemEnum::TraitAlias(_) => "trait_alias",
		ItemEnum::AssocConst { .. } => "associated_constant",
		ItemEnum::AssocType { .. } => "associated_type",
		ItemEnum::TypeAlias(_) => "type_alias",
		ItemEnum::Constant { .. } => "constant",
		ItemEnum::Static(_) => "static",
		ItemEnum::Macro(_) | ItemEnum::ProcMacro(_) => "macro",
		ItemEnum::ExternType => "extern_type",
		_ => return None,
	})
}

fn authored(item: &Item) -> bool {
	item.crate_id == 0
		&& item.span.is_some()
		&& !item.attrs.contains(&Attribute::AutomaticallyDerived)
}

/// Traverse only authored children of the declaration, not inherited trait methods.
fn children(krate: &Crate, item: &Item, internal: bool) -> Vec<Id> {
	let fields = |fields: &[Option<Id>]| fields.iter().flatten().copied().collect();
	let (mut children, impls) = match &item.inner {
		ItemEnum::Struct(k) => (
			match &k.kind {
				StructKind::Unit => Vec::new(),
				StructKind::Tuple(f) => fields(f),
				StructKind::Plain { fields, .. } => fields.clone(),
			},
			k.impls.as_slice(),
		),
		ItemEnum::Union(k) => (k.fields.clone(), k.impls.as_slice()),
		ItemEnum::Enum(k) => (k.variants.clone(), k.impls.as_slice()),
		ItemEnum::Variant(k) => (
			match &k.kind {
				VariantKind::Plain => Vec::new(),
				VariantKind::Tuple(f) => fields(f),
				VariantKind::Struct { fields, .. } => fields.clone(),
			},
			&[][..],
		),
		ItemEnum::Trait(k) => (k.items.clone(), &[][..]),
		ItemEnum::Module(k) if internal => (k.items.clone(), &[][..]),
		_ => (Vec::new(), &[][..]),
	};
	if !internal && matches!(item.inner, ItemEnum::Struct(_) | ItemEnum::Union(_)) {
		children.retain(|id| {
			krate
				.index
				.get(id)
				.is_some_and(|i| i.visibility == Visibility::Public)
		});
	}
	for id in impls {
		if let Some(block) = krate.index.get(id)
			&& !block.attrs.contains(&Attribute::AutomaticallyDerived)
			&& let ItemEnum::Impl(k) = &block.inner
			&& k.trait_.is_none()
			&& !k.is_synthetic
		{
			children.extend(k.items.iter().copied().filter(|id| {
				internal
					|| krate
						.index
						.get(id)
						.is_some_and(|i| i.visibility == Visibility::Public)
			}));
		}
	}
	children
}

fn walk<'a>(
	krate: &'a Crate,
	id: Id,
	paths: &[String],
	internal: bool,
	entries: &mut BTreeMap<Id, Entry<'a>>,
) {
	let Some(item) = krate.index.get(&id).filter(|i| authored(i)) else {
		return;
	};
	let Some(kind) = kind(item, id == krate.root) else {
		return;
	};
	let entry = entries.entry(id).or_insert_with(|| Entry {
		item,
		paths: Vec::new(),
		kind,
	});
	entry.paths.extend_from_slice(paths);
	for id in children(krate, item, internal) {
		let Some(name) = krate.index.get(&id).and_then(|i| i.name.as_deref()) else {
			continue;
		};
		let paths = paths
			.iter()
			.map(|path| format!("{path}::{name}"))
			.collect::<Vec<_>>();
		walk(krate, id, &paths, internal, entries);
	}
}

fn public_entries(api: &Api) -> BTreeMap<Id, Entry<'_>> {
	let mut entries = BTreeMap::new();
	for (_, item) in api.items() {
		walk(
			api.description(),
			item.id,
			api.paths(item.id),
			false,
			&mut entries,
		);
	}
	entries
}

fn internal_entries<'a>(api: &'a Api, public: &BTreeMap<Id, Entry<'_>>) -> BTreeMap<Id, Entry<'a>> {
	let krate = api.description();
	// IDs are local to one compiler output. Compare authored spans and names
	// across the two passes rather than assuming they share IDs.
	let public = public
		.values()
		.map(|e| (&e.item.span, &e.item.name, e.kind))
		.collect::<HashSet<_>>();
	let mut entries = BTreeMap::new();
	if let Some(root) = krate.index.get(&krate.root).and_then(|i| i.name.clone()) {
		walk(krate, krate.root, &[root], true, &mut entries);
	}
	entries.retain(|_, entry| !public.contains(&(&entry.item.span, &entry.item.name, entry.kind)));
	entries
}

/// Does a doc string contain text outside a fenced code block, and a nonempty
/// Rust fence eligible for doctest compilation? This is intentionally a
/// presence heuristic, not a Markdown renderer or prose-quality check.
fn coverage(docs: &str) -> (bool, bool) {
	let mut text = false;
	let mut example = false;
	let mut fence: Option<(char, usize, bool, bool)> = None;
	for line in docs.lines().map(str::trim) {
		let marker = line.chars().next().filter(|c| matches!(c, '`' | '~'));
		let count = marker.map_or(0, |c| line.chars().take_while(|b| *b == c).count());
		if let Some((char, size, rust, nonempty)) = &mut fence {
			if marker == Some(*char) && count >= *size && line[count..].trim().is_empty() {
				example |= *rust && *nonempty;
				fence = None;
			} else {
				*nonempty |= !line.is_empty();
			}
		} else if count >= 3 {
			let tags = line[count..]
				.split([',', ' ', '\t'])
				.filter(|s| !s.is_empty())
				.collect::<Vec<_>>();
			let rust = tags.iter().all(|tag| {
				matches!(
					*tag,
					"rust"
						| "no_run"
						| "should_panic"
						| "edition2015"
						| "edition2018"
						| "edition2021"
						| "edition2024"
				)
			});
			if let Some(marker) = marker {
				fence = Some((marker, count, rust, false));
			}
		} else if !line.is_empty() && !line.starts_with("<!--") {
			text = true;
		}
	}
	(text, example)
}

fn examples_relevant(kind: &str) -> bool {
	matches!(
		kind,
		"crate" | "function" | "struct" | "union" | "enum" | "trait" | "macro"
	)
}

/// Public findings, plus optional internal missing-doc findings.
pub(crate) fn check(rule: Rule, public: &Api, internal: Option<&Api>) -> Vec<Finding> {
	let entries = public_entries(public);
	let mut findings = Vec::new();
	for entry in entries.values() {
		push(rule, entry, "public", &mut findings);
	}
	if let Some(api) = internal
		&& rule == Rule::MissingDocs
	{
		for entry in internal_entries(api, &entries).values() {
			push(rule, entry, "internal", &mut findings);
		}
	}
	findings
}

fn push(rule: Rule, entry: &Entry<'_>, scope: &'static str, findings: &mut Vec<Finding>) {
	let (text, example) = coverage(entry.item.docs.as_deref().unwrap_or_default());
	let missing = match rule {
		Rule::MissingDocs => !text,
		Rule::MissingExamples => examples_relevant(entry.kind) && !example,
		_ => false,
	};
	if missing {
		let mut paths = entry.paths.clone();
		paths.sort();
		paths.dedup();
		let subject = paths.first().cloned().unwrap_or_default();
		let mut finding = Finding::new(subject, entry.item);
		finding.paths = paths;
		finding.kind = Some(entry.kind);
		finding.scope = scope;
		findings.push(finding);
	}
}

/// Private module/file selectors are recognized by this inventory.
pub(crate) fn internal_scope_items<'a>(
	public: &Api,
	internal: &'a Api,
) -> Vec<(Vec<String>, &'a Item)> {
	internal_entries(internal, &public_entries(public))
		.into_values()
		.map(|entry| (entry.paths, entry.item))
		.collect()
}
