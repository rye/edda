//! Finds the functions of a source file and measures them.
use crate::{
	Place,
	branches::branches,
	names::variables,
	pieces::{Piece, pieces},
	unformatted::unformatted,
};
use anyhow::{Context, Result};
use proc_macro2::TokenStream;
use serde::Serialize;
use std::{collections::BTreeSet, path::Path, str::FromStr};
use syn::{
	Attribute, Block, ImplItemFn, ItemFn, ItemImpl, ItemMod, ItemTrait, Signature, TraitItemFn,
	Type,
	spanned::Spanned,
	visit::{self, Visit},
};

/// What there is to know about one function before reading it.
#[derive(Debug, Serialize)]
pub(crate) struct Function {
	pub(crate) file: String,
	pub(crate) line: usize,
	pub(crate) last_line: usize,
	/// With the type that it belongs to, as in `Store::open`.
	pub(crate) name: String,
	/// How strongly the signals point at it. The number has no meaning beyond the order.
	pub(crate) score: f64,
	pub(crate) signals: Signals,
	pub(crate) pieces: Vec<Piece>,
}

/// What tends to make a function hard to read.
#[derive(Debug, Serialize)]
pub(crate) struct Signals {
	/// Lines with code, so without empty ones and comments.
	pub(crate) lines: usize,
	/// Variables, without the parameters.
	pub(crate) variables: usize,
	/// The most variables and parameters that are still needed at one place.
	pub(crate) at_once: usize,
	pub(crate) cyclomatic: usize,
	pub(crate) cognitive: usize,
	/// The most `&&` and `||` in one condition.
	pub(crate) widest_condition: usize,
	/// How many `?` there are.
	pub(crate) early_errors: usize,
	/// Lines that `rustfmt` left alone.
	pub(crate) unformatted: usize,
}
impl Signals {
	/// Adds up how far each signal is towards a value that only few functions reach.
	///
	/// Length and cyclomatic complexity are left out: a long table or a list of settings
	/// has much of both and is easy to read.
	fn score(&self) -> f64 {
		[
			(self.variables, 30.0),
			(self.at_once, 15.0),
			(self.cognitive, 20.0),
			(self.widest_condition, 8.0),
			(self.unformatted, 4.0),
		]
		.into_iter()
		.map(|(value, much)| f64::from(u32::try_from(value).unwrap_or(u32::MAX)) / much)
		.sum()
	}
}

/// What was found in one file.
#[derive(Debug)]
pub(crate) struct Source {
	pub(crate) functions: Vec<Function>,
	/// The lines that `rustfmt` left alone, in functions or not.
	pub(crate) unformatted: BTreeSet<usize>,
}

/// Measures the functions of a file. Those of tests are left out unless `tests` is true.
///
/// # Errors
/// Returns an error if the text is not Rust.
pub(crate) fn read(file: &Path, text: &str, tests: bool) -> Result<Source> {
	let name = file.display().to_string();
	let tree = syn::parse_file(text).with_context(|| format!("cannot read {name}"))?;
	let tokens = TokenStream::from_str(text).map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
	let mut reader = Reader {
		file: name,
		lines: text.lines().collect(),
		unformatted: unformatted(text, tokens),
		tests,
		owner: None,
		functions: Vec::new(),
	};
	if tests || !is_test(&tree.attrs) {
		reader.visit_file(&tree);
	}
	Ok(Source {
		functions: reader.functions,
		unformatted: reader.unformatted,
	})
}

struct Reader<'a> {
	file: String,
	lines: Vec<&'a str>,
	unformatted: BTreeSet<usize>,
	tests: bool,
	/// The type or trait around this place.
	owner: Option<String>,
	functions: Vec<Function>,
}
impl Reader<'_> {
	fn skips(&self, attributes: &[Attribute]) -> bool {
		!self.tests && is_test(attributes)
	}

	fn measure(&mut self, signature: &Signature, body: &Block) {
		let line = signature.span().start().line;
		let last_line = body.span().end().line;
		let variables = variables(signature, body);
		let branches = branches(body);
		let signals = Signals {
			lines: self.lines[line - 1..last_line]
				.iter()
				.map(|line| line.trim())
				.filter(|line| !line.is_empty() && !line.starts_with("//"))
				.count(),
			variables: variables.iter().filter(|name| !name.parameter).count(),
			at_once: (line..=last_line)
				.map(|line| {
					let here = Place { line, column: 0 };
					variables
						.iter()
						.filter(|name| name.defined < here && here <= name.last_use())
						.count()
				})
				.max()
				.unwrap_or(0),
			cyclomatic: branches.ways,
			cognitive: branches.effort,
			widest_condition: branches.widest_condition,
			early_errors: branches.early_errors,
			unformatted: self.unformatted.range(line..=last_line).count(),
		};
		self.functions.push(Function {
			file: self.file.clone(),
			line,
			last_line,
			name: match &self.owner {
				Some(owner) => format!("{owner}::{}", signature.ident),
				None => signature.ident.to_string(),
			},
			score: signals.score(),
			signals,
			pieces: pieces(body, &variables),
		});
	}

	fn owned_by(&mut self, owner: Option<String>, inner: impl FnOnce(&mut Self)) {
		let outer = std::mem::replace(&mut self.owner, owner);
		inner(self);
		self.owner = outer;
	}
}

impl<'ast> Visit<'ast> for Reader<'_> {
	fn visit_item_mod(&mut self, module: &'ast ItemMod) {
		if !self.skips(&module.attrs) {
			visit::visit_item_mod(self, module);
		}
	}

	fn visit_item_fn(&mut self, function: &'ast ItemFn) {
		if !self.skips(&function.attrs) {
			self.measure(&function.sig, &function.block);
			visit::visit_item_fn(self, function);
		}
	}

	fn visit_item_impl(&mut self, implementation: &'ast ItemImpl) {
		if !self.skips(&implementation.attrs) {
			let owner = type_name(&implementation.self_ty);
			self.owned_by(owner, |reader| {
				visit::visit_item_impl(reader, implementation);
			});
		}
	}

	fn visit_impl_item_fn(&mut self, function: &'ast ImplItemFn) {
		if !self.skips(&function.attrs) {
			self.measure(&function.sig, &function.block);
			visit::visit_impl_item_fn(self, function);
		}
	}

	fn visit_item_trait(&mut self, item: &'ast ItemTrait) {
		self.owned_by(Some(item.ident.to_string()), |reader| {
			visit::visit_item_trait(reader, item);
		});
	}

	fn visit_trait_item_fn(&mut self, function: &'ast TraitItemFn) {
		if let Some(body) = &function.default {
			self.measure(&function.sig, body);
			visit::visit_trait_item_fn(self, function);
		}
	}
}

fn type_name(owner: &Type) -> Option<String> {
	match owner {
		Type::Path(path) => Some(path.path.segments.last()?.ident.to_string()),
		Type::Reference(reference) => type_name(&reference.elem),
		_ => None,
	}
}

/// Whether an attribute such as `#[test]`, `#[tokio::test]` or `#[cfg(test)]` is there.
fn is_test(attributes: &[Attribute]) -> bool {
	attributes.iter().any(|attribute| {
		let path = attribute.path();
		if path.is_ident("cfg") {
			let mut test = false;
			let parsed = attribute.parse_nested_meta(|meta| {
				test |= meta.path.is_ident("test");
				Ok(())
			});
			return test && parsed.is_ok();
		}
		path.segments
			.last()
			.is_some_and(|name| name.ident == "test")
	})
}
