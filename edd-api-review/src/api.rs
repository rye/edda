//! The public API of one crate, from the compiler's description of it.
mod mentions;

use anyhow::{Context, Result, ensure};
use rustdoc_types::{
	Crate, FORMAT_VERSION, Function, Id, Item, ItemEnum, Path, Struct, StructKind, Type, Visibility,
};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
struct Format {
	format_version: u32,
}

pub(crate) struct Api {
	description: Crate,
	/// Public items with the first path that reaches each one.
	items: Vec<(String, Id)>,
}

/// A public function, or a public method of a public type.
pub(crate) struct PublicFunction<'a> {
	pub(crate) path: String,
	pub(crate) item: &'a Item,
	pub(crate) function: &'a Function,
}

impl Api {
	pub(crate) fn read(path: &std::path::Path) -> Result<Self> {
		let text = std::fs::read(path).with_context(|| format!("no {}", path.display()))?;
		Self::parse(&text)
	}

	pub(crate) fn parse(text: &[u8]) -> Result<Self> {
		// Read alone first: another format may not match the types at all.
		let Format { format_version } = serde_json::from_slice(text)?;
		ensure!(
			format_version == FORMAT_VERSION,
			"expected rustdoc JSON format {FORMAT_VERSION}, got {format_version}; \
			 rustdoc-types has to match the Rust toolchain"
		);
		let description: Crate = serde_json::from_slice(text)?;
		let mut items = Vec::new();
		let mut seen = HashSet::new();
		visit(
			&description,
			description.root,
			None,
			None,
			&mut seen,
			&mut items,
		);
		Ok(Self { description, items })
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
						}),
				)
		})
	}

	/// The public methods of a type outside of traits. None for other items.
	pub(crate) fn methods(&self, item: &Item) -> impl Iterator<Item = (&Item, &Function)> {
		let blocks: &[Id] = match &item.inner {
			ItemEnum::Struct(kind) => &kind.impls,
			ItemEnum::Enum(kind) => &kind.impls,
			ItemEnum::Union(kind) => &kind.impls,
			_ => &[],
		};
		blocks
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

	pub(crate) fn public_fields(&self, kind: &Struct) -> Vec<&str> {
		let fields: Vec<Id> = match &kind.kind {
			StructKind::Unit => Vec::new(),
			// A private tuple field is `None`. A private named field is left out.
			StructKind::Tuple(fields) => fields.iter().copied().flatten().collect(),
			StructKind::Plain { fields, .. } => fields.clone(),
		};
		fields
			.iter()
			.filter_map(|id| self.description.index.get(id))
			.filter(|field| field.visibility == Visibility::Public)
			.map(name)
			.collect()
	}

	/// Where a type is defined, such as `alloc::string::String`.
	pub(crate) fn definition(&self, path: &Path) -> String {
		self.description
			.paths
			.get(&path.id)
			.map_or_else(|| path.path.clone(), |summary| summary.path.join("::"))
	}

	/// Whether a type is one of `definitions`, or has one in its arguments.
	pub(crate) fn mentions(&self, kind: &Type, definitions: &[&str]) -> bool {
		mentions::in_type(kind, &|path| {
			definitions.contains(&self.definition(path).as_str())
		})
	}
}

/// Follows modules and reexports from the root of the crate.
fn visit(
	description: &Crate,
	id: Id,
	prefix: Option<&str>,
	alias: Option<&str>,
	seen: &mut HashSet<Id>,
	items: &mut Vec<(String, Id)>,
) {
	// Items of other crates are in the description of their own crate.
	let Some(item) = description.index.get(&id).filter(|item| item.crate_id == 0) else {
		return;
	};
	if !seen.insert(id) {
		return;
	}
	if let ItemEnum::Use(reexport) = &item.inner {
		let Some(target) = reexport.id else {
			return;
		};
		if !reexport.is_glob {
			visit(
				description,
				target,
				prefix,
				Some(&reexport.name),
				seen,
				items,
			);
		} else if let Some(ItemEnum::Module(module)) =
			description.index.get(&target).map(|target| &target.inner)
		{
			for child in &module.items {
				visit(description, *child, prefix, None, seen, items);
			}
		}
		return;
	}
	let own = alias.unwrap_or_else(|| name(item));
	let path = prefix.map_or_else(|| own.to_owned(), |prefix| format!("{prefix}::{own}"));
	if let ItemEnum::Module(module) = &item.inner {
		for child in &module.items {
			visit(description, *child, Some(&path), None, seen, items);
		}
	}
	items.push((path, id));
}

fn name(item: &Item) -> &str {
	item.name.as_deref().unwrap_or_default()
}
