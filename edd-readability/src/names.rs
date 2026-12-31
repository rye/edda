//! Finds the variables of a function, and where each is used.
//!
//! It follows the scopes of Rust, so two variables with one name stay apart. A macro whose
//! arguments are not Rust expressions is searched for the names that exist there.
use crate::{Place, macros};
use proc_macro2::{Span, TokenStream, TokenTree};
use std::collections::HashMap;
use syn::{
	Arm, BinOp, Block, Expr, ExprAssign, ExprBinary, ExprClosure, ExprForLoop, ExprIf, ExprPath,
	ExprWhile, Item, Local, Macro, PatIdent, Signature,
	visit::{self, Visit},
};

/// One variable or parameter of a function.
#[derive(Debug)]
pub(crate) struct Variable {
	pub(crate) name: String,
	/// Where it gets its name.
	pub(crate) defined: Place,
	/// Where it is read or changed, in the order of the source.
	pub(crate) uses: Vec<Place>,
	/// Where it gets another value. These places are in `uses` too.
	pub(crate) assigned: Vec<Place>,
	pub(crate) parameter: bool,
}
impl Variable {
	/// The place after which nothing needs it any more.
	pub(crate) fn last_use(&self) -> Place {
		self.uses.last().copied().unwrap_or(self.defined)
	}
}

/// All variables of a function, parameters and `self` first.
pub(crate) fn variables(signature: &Signature, body: &Block) -> Vec<Variable> {
	let mut names = Names {
		variables: Vec::new(),
		scopes: vec![HashMap::new()],
	};
	for input in &signature.inputs {
		match input {
			syn::FnArg::Receiver(receiver) => {
				names.define("self".into(), receiver.self_token.span);
			}
			syn::FnArg::Typed(input) => names.visit_pat(&input.pat),
		}
	}
	for variable in &mut names.variables {
		variable.parameter = true;
	}
	names.visit_block(body);
	names.variables
}

struct Names {
	variables: Vec<Variable>,
	/// The names that exist here, the innermost scope last, as places in `variables`.
	scopes: Vec<HashMap<String, usize>>,
}
impl Names {
	fn define(&mut self, name: String, at: Span) {
		let scope = self.scopes.last_mut().expect("a function has a scope");
		scope.insert(name.clone(), self.variables.len());
		self.variables.push(Variable {
			name,
			defined: at.start().into(),
			uses: Vec::new(),
			assigned: Vec::new(),
			parameter: false,
		});
	}

	fn find(&mut self, name: &str) -> Option<&mut Variable> {
		let index = *self.scopes.iter().rev().find_map(|scope| scope.get(name))?;
		self.variables.get_mut(index)
	}

	fn used(&mut self, name: &str, at: Span) {
		if let Some(variable) = self.find(name) {
			variable.uses.push(at.start().into());
		}
	}

	fn scoped(&mut self, inner: impl FnOnce(&mut Self)) {
		self.scopes.push(HashMap::new());
		inner(self);
		self.scopes.pop();
	}

	fn assigned(&mut self, target: &Expr) {
		if let Expr::Path(path) = target
			&& let Some(name) = path.path.get_ident()
			&& let Some(variable) = self.find(&name.to_string())
		{
			variable.assigned.push(name.span().start().into());
		}
	}

	/// Notes the names in a macro that is not made of expressions, such as `select!`.
	fn search(&mut self, tokens: TokenStream) {
		for token in tokens {
			match token {
				TokenTree::Group(group) => self.search(group.stream()),
				TokenTree::Ident(name) => self.used(&name.to_string(), name.span()),
				TokenTree::Literal(text) => self.search_text(&text),
				TokenTree::Punct(_) => {}
			}
		}
	}

	/// Notes the names in the braces of a format string.
	fn search_text(&mut self, literal: &proc_macro2::Literal) {
		let text = literal.to_string();
		if !text.contains('"') {
			return;
		}
		for part in text.split('{').skip(1) {
			let name = part
				.split(|c: char| !c.is_alphanumeric() && c != '_')
				.next()
				.unwrap_or_default();
			self.used(name, literal.span());
		}
	}
}

impl<'ast> Visit<'ast> for Names {
	fn visit_block(&mut self, block: &'ast Block) {
		self.scoped(|names| visit::visit_block(names, block));
	}

	fn visit_local(&mut self, local: &'ast Local) {
		// The value can't use the new name yet.
		if let Some(value) = &local.init {
			self.visit_expr(&value.expr);
			if let Some((_, otherwise)) = &value.diverge {
				self.visit_expr(otherwise);
			}
		}
		self.visit_pat(&local.pat);
	}

	fn visit_expr_if(&mut self, choice: &'ast ExprIf) {
		self.scoped(|names| {
			names.visit_expr(&choice.cond);
			names.visit_block(&choice.then_branch);
		});
		if let Some((_, otherwise)) = &choice.else_branch {
			self.visit_expr(otherwise);
		}
	}

	fn visit_expr_while(&mut self, repeat: &'ast ExprWhile) {
		self.scoped(|names| visit::visit_expr_while(names, repeat));
	}

	fn visit_expr_for_loop(&mut self, repeat: &'ast ExprForLoop) {
		self.visit_expr(&repeat.expr);
		self.scoped(|names| {
			names.visit_pat(&repeat.pat);
			names.visit_block(&repeat.body);
		});
	}

	fn visit_expr_closure(&mut self, closure: &'ast ExprClosure) {
		self.scoped(|names| visit::visit_expr_closure(names, closure));
	}

	fn visit_arm(&mut self, arm: &'ast Arm) {
		self.scoped(|names| visit::visit_arm(names, arm));
	}

	fn visit_pat_ident(&mut self, pattern: &'ast PatIdent) {
		let name = pattern.ident.to_string();
		// A capital letter means a constant or a variant, which the pattern compares with.
		if !name.starts_with(char::is_uppercase) {
			self.define(name, pattern.ident.span());
		}
		visit::visit_pat_ident(self, pattern);
	}

	fn visit_expr_path(&mut self, path: &'ast ExprPath) {
		if let Some(name) = path.path.get_ident() {
			self.used(&name.to_string(), name.span());
		}
	}

	fn visit_expr_assign(&mut self, assign: &'ast ExprAssign) {
		self.assigned(&assign.left);
		visit::visit_expr_assign(self, assign);
	}

	fn visit_expr_binary(&mut self, binary: &'ast ExprBinary) {
		if changes_its_left_side(&binary.op) {
			self.assigned(&binary.left);
		}
		visit::visit_expr_binary(self, binary);
	}

	fn visit_macro(&mut self, called: &'ast Macro) {
		match macros::arguments(called) {
			Some(arguments) => {
				for argument in &arguments {
					self.visit_expr(argument);
				}
			}
			None => self.search(called.tokens.clone()),
		}
	}

	fn visit_lit_str(&mut self, text: &'ast syn::LitStr) {
		self.search_text(&text.token());
	}

	/// An item in a function has names of its own.
	fn visit_item(&mut self, _: &'ast Item) {}
}

fn changes_its_left_side(operator: &BinOp) -> bool {
	matches!(
		operator,
		BinOp::AddAssign(_)
			| BinOp::SubAssign(_)
			| BinOp::MulAssign(_)
			| BinOp::DivAssign(_)
			| BinOp::RemAssign(_)
			| BinOp::BitXorAssign(_)
			| BinOp::BitAndAssign(_)
			| BinOp::BitOrAssign(_)
			| BinOp::ShlAssign(_)
			| BinOp::ShrAssign(_)
	)
}
