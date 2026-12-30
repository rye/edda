//! Authored documentation inventory, independent of design-rule traversal.
use super::{Finding, Rule, Undocumented};
use crate::api::Api;
use rustdoc_types::{
	Attribute, Crate, Id, Item, ItemEnum, Span, StructKind, VariantKind, Visibility,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// An authored item, with the paths that a report gives for it.
struct Entry<'a> {
	item: &'a Item,
	kind: &'static str,
	/// The path where it is written, such as `crate::private::Type::method`.
	definition: String,
	/// Its shortest path.
	subject: String,
	/// Public paths, or the definition of an internal item.
	paths: Vec<String>,
	/// The type or trait that has this item as a part.
	owner: Option<Id>,
}

impl<'a> Entry<'a> {
	/// Equal for one item in two descriptions of the same crate.
	fn key(&self) -> (&str, &'static str, Option<&Span>) {
		(&self.definition, self.kind, self.item.span.as_ref())
	}

	/// Its path below the type or trait that has it.
	fn name_below(&self, owner: &Self) -> String {
		let prefix = format!("{}::", owner.definition);
		let name = self.definition.strip_prefix(&prefix);
		name.unwrap_or(&self.definition).to_owned()
	}

	fn finding(&self, scope: &'static str) -> Finding<'a> {
		let mut finding = Finding::new(self.subject.clone(), self.item);
		finding.paths.clone_from(&self.paths);
		finding.kind = Some(self.kind);
		finding.scope = scope;
		finding
	}
}

pub(super) fn kind(item: &Item, root: bool) -> Option<&'static str> {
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

/// Where a walk is.
struct Position<'p> {
	id: Id,
	/// Where the item is written, if the compiler does not say.
	definition: String,
	/// Shortest first.
	paths: &'p [String],
	owner: Option<Id>,
}

/// Records an item and its authored children.
fn walk<'a>(
	krate: &'a Crate,
	position: Position<'_>,
	internal: bool,
	entries: &mut BTreeMap<Id, Entry<'a>>,
) {
	let Position {
		id,
		definition,
		paths,
		owner,
	} = position;
	let Some(item) = krate.index.get(&id).filter(|i| authored(i)) else {
		return;
	};
	let Some(kind) = kind(item, id == krate.root) else {
		return;
	};
	let definition = krate
		.paths
		.get(&id)
		.map_or(definition, |summary| summary.path.join("::"));
	let entry = entries.entry(id).or_insert_with(|| Entry {
		item,
		kind,
		definition: definition.clone(),
		subject: paths.first().cloned().unwrap_or_default(),
		paths: Vec::new(),
		owner,
	});
	// A variant can be exported alone as well as with its enum.
	entry.owner = entry.owner.or(owner);
	if let Some(path) = paths.first()
		&& path.split("::").count() < entry.subject.split("::").count()
	{
		entry.subject.clone_from(path);
	}
	entry.paths.extend_from_slice(paths);
	let owner = match &item.inner {
		ItemEnum::Struct(_) | ItemEnum::Union(_) | ItemEnum::Enum(_) | ItemEnum::Trait(_) => {
			Some(id)
		}
		_ => owner,
	};
	for id in children(krate, item, internal) {
		let Some(name) = krate.index.get(&id).and_then(|i| i.name.as_deref()) else {
			continue;
		};
		let paths = paths
			.iter()
			.map(|path| format!("{path}::{name}"))
			.collect::<Vec<_>>();
		let definition = format!("{definition}::{name}");
		let position = Position {
			id,
			definition,
			paths: &paths,
			owner,
		};
		walk(krate, position, internal, entries);
	}
}

/// An item that the crate's authors wrote.
pub(crate) struct Authored<'a> {
	pub(crate) item: &'a Item,
	pub(crate) scope: &'static str,
	/// The description that the item is from. Item IDs mean nothing in another one.
	pub(crate) description: &'a Crate,
	/// The type or trait that has it as a part, and its path below that one.
	pub(crate) owner: Option<(Id, String)>,
}

/// The authored items of a crate, separated by whether its users can reach them.
pub(crate) struct Inventory<'a> {
	public: BTreeMap<Id, Entry<'a>>,
	/// Every item of a description that has private items, or empty.
	all: BTreeMap<Id, Entry<'a>>,
	/// Those of them that callers cannot reach.
	internal: BTreeSet<Id>,
	description: &'a Crate,
	/// The one that has private items.
	private: Option<&'a Crate>,
}

impl<'a> Inventory<'a> {
	pub(crate) fn new(api: &'a Api, private: Option<&'a Crate>) -> Self {
		let mut public = BTreeMap::new();
		for (path, item) in api.items() {
			let position = Position {
				id: item.id,
				definition: path.to_owned(),
				paths: api.paths(item.id),
				owner: None,
			};
			walk(api.description(), position, false, &mut public);
		}
		let mut all = BTreeMap::new();
		let mut internal = BTreeSet::new();
		if let Some(krate) = private
			&& let Some(root) = krate.index.get(&krate.root).and_then(|i| i.name.clone())
		{
			let paths = [root.clone()];
			let position = Position {
				id: krate.root,
				definition: root,
				paths: &paths,
				owner: None,
			};
			walk(krate, position, true, &mut all);
			// Item IDs belong to one description, so compare definitions. A span
			// is not enough: all items of one macro call have the same.
			let known = public.values().map(Entry::key).collect::<HashSet<_>>();
			let unknown = all
				.iter()
				.filter(|(_, entry)| !known.contains(&entry.key()));
			internal.extend(unknown.map(|(id, _)| *id));
		}
		Self {
			public,
			all,
			internal,
			description: api.description(),
			private,
		}
	}

	/// Where a public item is written, which can be in a private module.
	pub(crate) fn definition(&self, id: Id) -> Option<&str> {
		self.public.get(&id).map(|entry| entry.definition.as_str())
	}

	pub(crate) fn internal_items(&self) -> impl Iterator<Item = &Item> {
		self.internal.iter().map(|id| self.all[id].item)
	}

	/// The items of both scopes. Internal ones are there if the crate has a description of
	/// its private items.
	pub(crate) fn authored(&self) -> impl Iterator<Item = Authored<'a>> {
		let public = self.public.values();
		let public = public.map(|entry| (entry, "public", self.description));
		let internal = self.internal.iter().filter_map(|id| {
			let private = self.private?;
			Some((&self.all[id], "internal", private))
		});
		public
			.chain(internal)
			.map(|(entry, scope, description)| Authored {
				item: entry.item,
				scope,
				description,
				owner: entry.owner.map(|owner| {
					let name = entry.name_below(&self.entries(scope)[&owner]);
					(owner, name)
				}),
			})
	}

	fn entries(&self, scope: &str) -> &BTreeMap<Id, Entry<'a>> {
		if scope == "public" {
			&self.public
		} else {
			&self.all
		}
	}

	/// A finding about a type or trait in one of the two scopes.
	pub(crate) fn finding(&self, scope: &'static str, id: Id) -> Finding<'a> {
		self.entries(scope)[&id].finding(scope)
	}

	/// Missing documentation in both scopes, or missing public summaries or examples.
	/// A type or trait has one finding in each scope for itself and all its parts.
	pub(crate) fn check(&self, rule: Rule) -> Vec<Finding<'a>> {
		let mut findings = group(rule, &self.public, self.public.keys(), "public");
		if rule == Rule::MissingDocs {
			findings.extend(group(rule, &self.all, &self.internal, "internal"));
		}
		findings
	}
}

/// Whether a crate has a module, public or private, that is written at `path`.
pub(crate) fn has_module(krate: &Crate, path: &str) -> bool {
	krate.index.values().any(|item| {
		item.crate_id == 0
			&& matches!(item.inner, ItemEnum::Module(_))
			&& krate
				.paths
				.get(&item.id)
				.is_some_and(|summary| summary.path.join("::") == path)
	})
}

/// Whether rustdoc compiles a fence with these tags as an example that works.
fn is_doctest(tags: &[&str]) -> bool {
	let rust = |tag: &str| {
		matches!(
			tag,
			"rust" | "no_run" | "should_panic" | "standalone_crate" | "test_harness"
		) || tag.starts_with("edition")
	};
	let skipped = |tag: &str| tag.starts_with("ignore") || tag == "compile_fail";
	!tags.iter().any(|tag| skipped(tag))
		&& (tags.first().is_none_or(|tag| rust(tag)) || tags.contains(&"rust"))
}

/// Does a doc string contain text outside a fenced code block, and a nonempty
/// Rust fence eligible for doctest compilation? This is intentionally a
/// presence heuristic, not a Markdown renderer or prose-quality check.
pub(crate) fn coverage(docs: &str) -> (bool, bool) {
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
		// A line such as "```code``` is text" has inline code, not a fence.
		} else if count >= 3 && !(marker == Some('`') && line[count..].contains('`')) {
			let tags = line[count..]
				.split([',', ' ', '\t'])
				.filter(|s| !s.is_empty())
				.collect::<Vec<_>>();
			let rust = is_doctest(&tags);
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

/// Whether a doc string has text for lists of items to show, short enough for a function.
/// Clippy measures the text of other items, but leaves out methods. Like [`coverage`], this
/// only looks at how lines start.
pub(crate) fn has_summary(docs: &str, kind: &str) -> bool {
	const LONG: usize = 200;
	let mut lines = docs.lines().skip_while(|line| line.trim().is_empty());
	let Some(first) = lines.next().filter(|line| !line.starts_with("    ")) else {
		return false;
	};
	let paragraph = std::iter::once(first)
		.chain(lines)
		.map(str::trim)
		.take_while(|line| !line.is_empty() && !starts_block(line))
		.collect::<Vec<_>>()
		.join(" ");
	!paragraph.is_empty() && (kind != "function" || paragraph.chars().count() <= LONG)
}

/// Whether a line starts a heading, a list, a quote, a table, a code block, a comment or an
/// image, which end a paragraph before them.
fn starts_block(line: &str) -> bool {
	let is_heading = |line: &str| {
		let rest = line.trim_start_matches('#');
		(1..=6).contains(&(line.len() - rest.len())) && (rest.is_empty() || rest.starts_with(' '))
	};
	let is_numbered = |line: &str| {
		let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
		rest.len() < line.len() && (rest.starts_with(". ") || rest.starts_with(") "))
	};
	// A line such as "```code``` is text" has inline code, not a fence.
	let is_fence = line.starts_with("~~~")
		|| line
			.strip_prefix("```")
			.is_some_and(|rest| !rest.trim_start_matches('`').contains('`'));
	let marks = ["- ", "* ", "+ ", "> ", "| ", "|-", "<!--", "![", "[!["];
	is_heading(line)
		|| is_numbered(line)
		|| is_fence
		|| marks.iter().any(|mark| line.starts_with(mark))
}

fn missing(rule: Rule, entry: &Entry<'_>) -> bool {
	let docs = entry.item.docs.as_deref().unwrap_or_default();
	let (text, example) = coverage(docs);
	match rule {
		Rule::MissingSummaries => !docs.trim().is_empty() && !has_summary(docs, entry.kind),
		Rule::MissingDocs => !text,
		Rule::MissingExamples => examples_relevant(entry.kind) && !example,
		_ => false,
	}
}

/// The chosen entries that lack something, by the type or trait they belong to.
fn group<'a, 'i>(
	rule: Rule,
	entries: &BTreeMap<Id, Entry<'a>>,
	chosen: impl IntoIterator<Item = &'i Id>,
	scope: &'static str,
) -> Vec<Finding<'a>> {
	let mut groups = BTreeMap::<Id, Vec<Undocumented<'a>>>::new();
	for id in chosen {
		let entry = &entries[id];
		if !missing(rule, entry) {
			continue;
		}
		let owner = entry.owner.unwrap_or(*id);
		let mut paths = entry.paths.clone();
		paths.sort();
		paths.dedup();
		let name = (owner != *id).then(|| entry.name_below(&entries[&owner]));
		groups.entry(owner).or_default().push(Undocumented {
			item: entry.item,
			kind: entry.kind,
			name,
			paths,
		});
	}
	let findings = groups.into_iter().map(|(owner, mut items)| {
		let owner = &entries[&owner];
		let line = |item: &Item| item.span.as_ref().map(|span| span.begin);
		items.sort_by(|a, b| {
			let key = |part: &Undocumented<'_>| (part.name.is_some(), line(part.item));
			key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
		});
		let mut finding = owner.finding(scope);
		finding.items = items;
		finding
	});
	findings.collect()
}
