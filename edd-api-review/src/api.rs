//! The public API of one crate, from the compiler's description of it.
mod fields;
mod mentions;

use anyhow::{Context, Result, ensure};
use rustdoc_types::{
	Attribute, Crate, FORMAT_VERSION, Function, Id, Impl, Item, ItemEnum, Path, Type, Visibility,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Deserialize)]
struct Format {
	format_version: u32,
}

pub(crate) struct Api {
	description: Crate,
	/// Public items with the shortest path that reaches each one.
	items: Vec<(String, Id)>,
	/// Every recorded path of these items and their methods.
	aliases: HashMap<Id, Vec<String>>,
}

/// A public function, or a public method of a public type.
pub(crate) struct PublicFunction<'a> {
	pub(crate) path: String,
	pub(crate) item: &'a Item,
	pub(crate) function: &'a Function,
	/// The type of a method.
	pub(crate) owner: Option<Id>,
}

/// Reads the compiler's description of a crate.
pub(crate) fn read(path: &std::path::Path) -> Result<Crate> {
	let text = std::fs::read(path).with_context(|| format!("no {}", path.display()))?;
	parse(&text)
}

pub(crate) fn parse(text: &[u8]) -> Result<Crate> {
	// Read alone first: another format may not match the types at all.
	let Format { format_version } = serde_json::from_slice(text)?;
	ensure!(
		format_version == FORMAT_VERSION,
		"expected rustdoc JSON format {FORMAT_VERSION}, got {format_version}; \
		 rustdoc-types has to match the Rust toolchain"
	);
	Ok(serde_json::from_slice(text)?)
}

impl Api {
	pub(crate) fn new(description: Crate) -> Result<Self> {
		let root = local(&description, description.root).context("no root module")?;
		let found = reachable(&description, description.root, name(root).to_owned());
		let mut seen = HashSet::new();
		let items = found.iter().filter(|(_, id)| seen.insert(*id));
		let items = items.cloned().collect();
		let mut api = Self {
			description,
			items,
			aliases: HashMap::new(),
		};
		api.record(found);
		Ok(api)
	}

	/// Records paths to items, and to the methods of the types among them.
	fn record(&mut self, found: Vec<(String, Id)>) {
		for (path, id) in found {
			let methods = self.methods(&self.description.index[&id]);
			let mut paths: Vec<_> = methods
				.map(|(method, _)| (format!("{path}::{}", name(method)), method.id))
				.collect();
			paths.push((path, id));
			for (path, id) in paths {
				let known = self.aliases.entry(id).or_default();
				if !known.contains(&path) {
					known.push(path);
				}
			}
		}
	}

	pub(crate) fn description(&self) -> &Crate {
		&self.description
	}

	/// Selects a public module by any of its paths, and records the paths that
	/// its items have below that one. False if there is no such module.
	pub(crate) fn select(&mut self, module: &str) -> bool {
		let description = &self.description;
		let mut names = module.split("::");
		if names.next() != description.index[&description.root].name.as_deref() {
			return false;
		}
		let mut modules = HashSet::from([description.root]);
		for wanted in names {
			modules = modules
				.into_iter()
				.flat_map(|module| exports(description, module))
				.filter(|(name, id)| *name == wanted && is_module(description, *id))
				.map(|(_, id)| id)
				.collect();
		}
		let found: Vec<_> = modules
			.iter()
			.flat_map(|id| reachable(description, *id, module.to_owned()))
			.collect();
		self.record(found);
		!modules.is_empty()
	}

	/// Public paths of an item: one for each module and name that export it, and
	/// those below the selected modules.
	pub(crate) fn paths(&self, id: Id) -> &[String] {
		self.aliases.get(&id).map_or(&[], Vec::as_slice)
	}

	pub(crate) fn source_items(&self) -> impl Iterator<Item = &Item> {
		self.aliases
			.keys()
			.filter_map(|id| self.description.index.get(id))
	}

	pub(crate) fn items(&self) -> impl Iterator<Item = (&str, &Item)> {
		self.items
			.iter()
			.map(|(path, id)| (path.as_str(), &self.description.index[id]))
	}

	pub(crate) fn functions(&self) -> impl Iterator<Item = PublicFunction<'_>> {
		self.items().flat_map(|(path, item)| {
			let own = match &item.inner {
				ItemEnum::Function(function) => Some(PublicFunction {
					path: path.to_owned(),
					item,
					function,
					owner: None,
				}),
				_ => None,
			};
			own.into_iter()
				.chain(
					self.methods(item)
						.map(move |(method, function)| PublicFunction {
							path: format!("{path}::{}", name(method)),
							item: method,
							function,
							owner: Some(item.id),
						}),
				)
		})
	}

	/// The public methods of a type outside of traits. None for other items.
	pub(crate) fn methods(&self, item: &Item) -> impl Iterator<Item = (&Item, &Function)> {
		impls(item)
			.iter()
			.filter_map(|id| match &self.description.index.get(id)?.inner {
				ItemEnum::Impl(block) if block.trait_.is_none() => Some(&block.items),
				_ => None,
			})
			.flatten()
			.filter_map(|id| {
				let method = self.description.index.get(id)?;
				match &method.inner {
					ItemEnum::Function(function) if method.visibility == Visibility::Public => {
						Some((method, function))
					}
					_ => None,
				}
			})
	}

	/// The methods that a trait declares. None for other items.
	pub(crate) fn trait_methods(&self, item: &Item) -> impl Iterator<Item = (&Item, &Function)> {
		let items: &[Id] = match &item.inner {
			ItemEnum::Trait(declared) => &declared.items,
			_ => &[],
		};
		items.iter().filter_map(|id| {
			let method = self.description.index.get(id)?;
			match &method.inner {
				ItemEnum::Function(function) => Some((method, function)),
				_ => None,
			}
		})
	}

	/// The fields of a type that its callers can read, by name, such as `rows` or
	/// `Variant::0`. An alias has one without a name: the type that it stands for.
	pub(crate) fn public_fields<'a>(&'a self, item: &'a Item) -> Vec<(String, &'a Type)> {
		fields::public(&self.description, item)
	}

	/// Where a type is defined, such as `alloc::string::String`.
	pub(crate) fn definition(&self, path: &Path) -> String {
		definition(&self.description, path)
	}

	/// Whether a type is text of any owner, or an `Option` of it.
	pub(crate) fn is_text(&self, kind: &Type) -> bool {
		is_text(&self.description, kind)
	}

	/// The type inside of an `Option`, or the type itself.
	pub(crate) fn some<'t>(&self, kind: &'t Type) -> &'t Type {
		match kind {
			Type::ResolvedPath(path) if self.definition(path) == "core::option::Option" => {
				mentions::arguments(path).next().unwrap_or(kind)
			}
			_ => kind,
		}
	}

	/// Whether a type of this crate implements a trait, by where the trait is defined.
	pub(crate) fn implements(&self, item: &Item, wanted: &str) -> bool {
		self.implementation(item, wanted)
			.is_some_and(|block| !block.is_negative)
	}

	/// Whether a type of this crate can't have an automatic trait, such as `Send`, because of
	/// a part that lacks it.
	pub(crate) fn refuses(&self, item: &Item, wanted: &str) -> bool {
		self.implementation(item, wanted)
			.is_some_and(|block| block.is_negative)
	}

	fn implementation(&self, item: &Item, wanted: &str) -> Option<&Impl> {
		impls(item).iter().find_map(|id| {
			let ItemEnum::Impl(block) = &self.description.index.get(id)?.inner else {
				return None;
			};
			let path = block.trait_.as_ref()?;
			(self.definition(path) == wanted).then_some(block)
		})
	}

	/// Whether a type is one of `definitions`, or has one in its arguments.
	pub(crate) fn mentions(&self, kind: &Type, definitions: &[&str]) -> bool {
		let path = |path: &Path| definitions.contains(&self.definition(path).as_str());
		mentions::in_type(
			kind,
			mentions::Test {
				path: &path,
				own: false,
				tuple: &|_| false,
			},
		)
	}
}

/// Whether a type is a tuple with such parts, or has one in its arguments.
pub(crate) fn has_tuple(kind: &Type, wanted: &dyn Fn(&[Type]) -> bool) -> bool {
	mentions::in_type(
		kind,
		mentions::Test {
			path: &|_| false,
			own: false,
			tuple: wanted,
		},
	)
}

/// The traits that a type of this description implements: the name of each, and whether a
/// derive wrote the implementation.
pub(crate) fn traits<'a>(
	description: &'a Crate,
	item: &'a Item,
) -> impl Iterator<Item = (&'a str, bool)> {
	impls(item).iter().filter_map(|id| {
		let block = description.index.get(id)?;
		let ItemEnum::Impl(Impl {
			trait_: Some(path), ..
		}) = &block.inner
		else {
			return None;
		};
		let name = path.path.rsplit("::").next()?;
		let derived = block.attrs.contains(&Attribute::AutomaticallyDerived);
		Some((name, derived))
	})
}

/// The `impl` blocks of a type. None for other items.
fn impls(item: &Item) -> &[Id] {
	match &item.inner {
		ItemEnum::Struct(kind) => &kind.impls,
		ItemEnum::Enum(kind) => &kind.impls,
		ItemEnum::Union(kind) => &kind.impls,
		_ => &[],
	}
}

fn definition(description: &Crate, path: &Path) -> String {
	let summary = description.paths.get(&path.id);
	summary.map_or_else(|| path.path.clone(), |summary| summary.path.join("::"))
}

/// See [`Api::is_text`]. The type has to be from this description.
pub(crate) fn is_text(description: &Crate, kind: &Type) -> bool {
	const OWNERS: [&str; 5] = [
		"alloc::borrow::Cow",
		"alloc::boxed::Box",
		"alloc::rc::Rc",
		"alloc::sync::Arc",
		"core::option::Option",
	];
	match kind {
		Type::Primitive(name) => name == "str",
		Type::BorrowedRef { type_, .. } => is_text(description, type_),
		Type::ResolvedPath(path) => {
			let definition = definition(description, path);
			definition == "alloc::string::String"
				|| (OWNERS.contains(&definition.as_str())
					&& mentions::arguments(path).any(|kind| is_text(description, kind)))
		}
		_ => false,
	}
}

/// Whether a type is one of these items of its crate, or has one in its
/// arguments. `owner` is what `Self` stands for.
pub(crate) fn mentions_item(kind: &Type, owner: Option<Id>, items: &HashSet<Id>) -> bool {
	mentions::in_type(
		kind,
		mentions::Test {
			path: &|path| items.contains(&path.id),
			own: owner.is_some_and(|owner| items.contains(&owner)),
			tuple: &|_| false,
		},
	)
}

/// Public paths to a module and the items below it, shortest first.
///
/// Each module is expanded once, at its shortest path. An item therefore has one
/// path for each module and name that export it. Following every route instead
/// takes factorial time when modules reexport each other's contents.
fn reachable(description: &Crate, start: Id, prefix: String) -> Vec<(String, Id)> {
	let mut found = vec![(prefix.clone(), start)];
	let mut expanded = HashSet::from([start]);
	let mut waiting = VecDeque::from([(prefix, start, vec![start])]);
	while let Some((prefix, module, ancestors)) = waiting.pop_front() {
		for (name, id) in exports(description, module) {
			// A glob of a parent module also exports the module it is in.
			if ancestors.contains(&id) {
				continue;
			}
			let path = format!("{prefix}::{name}");
			if is_module(description, id) && expanded.insert(id) {
				let mut ancestors = ancestors.clone();
				ancestors.push(id);
				waiting.push_back((path.clone(), id, ancestors));
			}
			found.push((path, id));
		}
	}
	found
}

/// The names that a module exports, with its reexports followed.
fn exports(description: &Crate, module: Id) -> Vec<(&str, Id)> {
	let mut found = Vec::new();
	let mut seen = HashSet::new();
	let mut globs = HashSet::from([module]);
	let mut waiting = VecDeque::from([module]);
	while let Some(module) = waiting.pop_front() {
		let Some(ItemEnum::Module(module)) = description.index.get(&module).map(|i| &i.inner)
		else {
			continue;
		};
		for child in &module.items {
			let Some(item) = local(description, *child) else {
				continue;
			};
			let export = match &item.inner {
				ItemEnum::Use(reexport) if reexport.is_glob => {
					waiting.extend(reexport.id.filter(|target| globs.insert(*target)));
					continue;
				}
				ItemEnum::Use(reexport) => reexport
					.id
					.filter(|target| local(description, *target).is_some())
					.map(|target| (reexport.name.as_str(), target)),
				_ => Some((name(item), *child)),
			};
			found.extend(export.filter(|export| seen.insert(*export)));
		}
	}
	found
}

/// An item of this crate. Others are in the description of their own crate.
fn local(description: &Crate, id: Id) -> Option<&Item> {
	description.index.get(&id).filter(|item| item.crate_id == 0)
}

fn is_module(description: &Crate, id: Id) -> bool {
	local(description, id).is_some_and(|item| matches!(item.inner, ItemEnum::Module(_)))
}

fn name(item: &Item) -> &str {
	item.name.as_deref().unwrap_or_default()
}
