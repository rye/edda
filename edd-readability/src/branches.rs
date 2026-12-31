//! Counts the ways through a function, and how hard they are to follow.
use crate::macros;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::{
	BinOp, Block, Expr, ExprBinary, ExprClosure, ExprForLoop, ExprIf, ExprLoop, ExprMatch, ExprTry,
	ExprWhile, Item, Local, Macro,
	visit::{self, Visit},
};

/// How a function branches.
#[derive(Debug, Default)]
pub(crate) struct Branches {
	/// Cyclomatic complexity: one, and one more for each place where the way divides. A
	/// `match` counts its arms, so a long but simple table has a high number.
	pub(crate) ways: usize,
	/// Cognitive complexity: a branch counts more the deeper it is nested, and a whole
	/// `match` counts like one `if`.
	pub(crate) effort: usize,
	/// The most `&&` and `||` in one condition.
	pub(crate) widest_condition: usize,
	/// How many `?` there are. They are not in the other numbers.
	pub(crate) early_errors: usize,
	/// How deep the reader is in branches, loops and closures at this moment.
	depth: usize,
}

/// Counts the branches of a function.
pub(crate) fn branches(body: &Block) -> Branches {
	let mut branches = Branches {
		ways: 1,
		..Branches::default()
	};
	branches.visit_block(body);
	branches
}

impl Branches {
	fn nested_branch(&mut self) {
		self.effort += 1 + self.depth;
	}

	fn deeper(&mut self, inner: impl FnOnce(&mut Self)) {
		self.depth += 1;
		inner(self);
		self.depth -= 1;
	}

	fn choice(&mut self, choice: &ExprIf) {
		self.ways += 1;
		self.visit_expr(&choice.cond);
		self.deeper(|branches| branches.visit_block(&choice.then_branch));
		let Some((_, otherwise)) = &choice.else_branch else {
			return;
		};
		// `else if` continues the same choice, so it does not count as nested.
		self.effort += 1;
		match &**otherwise {
			Expr::If(next) => self.choice(next),
			otherwise => self.deeper(|branches| branches.visit_expr(otherwise)),
		}
	}

	/// Counts the operators of a condition. A change between `&&` and `||` costs effort.
	fn condition(&mut self, part: &Expr, outer: Option<bool>) -> usize {
		match part {
			Expr::Paren(inner) => self.condition(&inner.expr, outer),
			Expr::Binary(ExprBinary {
				left, op, right, ..
			}) if matches!(op, BinOp::And(_) | BinOp::Or(_)) => {
				let and = matches!(op, BinOp::And(_));
				if outer != Some(and) {
					self.effort += 1;
				}
				1 + self.condition(left, Some(and)) + self.condition(right, Some(and))
			}
			other => {
				self.visit_expr(other);
				0
			}
		}
	}

	/// Goes by the words and signs in a macro that is not made of expressions.
	fn search(&mut self, tokens: TokenStream) {
		let tokens: Vec<TokenTree> = tokens.into_iter().collect();
		for (index, token) in tokens.iter().enumerate() {
			match token {
				TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => {
					self.deeper(|branches| branches.search(group.stream()));
				}
				TokenTree::Group(group) => self.search(group.stream()),
				TokenTree::Ident(word) => match word.to_string().as_str() {
					"if" | "while" | "for" => {
						self.ways += 1;
						self.nested_branch();
					}
					"match" | "loop" => self.nested_branch(),
					_ => {}
				},
				TokenTree::Punct(sign) => {
					let next = match tokens.get(index + 1) {
						Some(TokenTree::Punct(next)) => Some(next.as_char()),
						_ => None,
					};
					match (sign.as_char(), next) {
						('=', Some('>')) => self.ways += 1,
						('&', Some('&')) | ('|', Some('|')) => {
							self.ways += 1;
							self.effort += 1;
						}
						('?', _) => self.early_errors += 1,
						_ => {}
					}
				}
				TokenTree::Literal(_) => {}
			}
		}
	}
}

impl<'ast> Visit<'ast> for Branches {
	fn visit_expr_if(&mut self, choice: &'ast ExprIf) {
		self.nested_branch();
		self.choice(choice);
	}

	fn visit_expr_match(&mut self, choice: &'ast ExprMatch) {
		self.nested_branch();
		self.ways += choice.arms.len().saturating_sub(1);
		self.visit_expr(&choice.expr);
		self.deeper(|branches| {
			for arm in &choice.arms {
				if arm.guard.is_some() {
					branches.ways += 1;
					branches.effort += 1;
				}
				branches.visit_arm(arm);
			}
		});
	}

	fn visit_expr_while(&mut self, repeat: &'ast ExprWhile) {
		self.ways += 1;
		self.nested_branch();
		self.visit_expr(&repeat.cond);
		self.deeper(|branches| branches.visit_block(&repeat.body));
	}

	fn visit_expr_for_loop(&mut self, repeat: &'ast ExprForLoop) {
		self.ways += 1;
		self.nested_branch();
		self.visit_expr(&repeat.expr);
		self.deeper(|branches| branches.visit_block(&repeat.body));
	}

	fn visit_expr_loop(&mut self, repeat: &'ast ExprLoop) {
		self.nested_branch();
		self.deeper(|branches| branches.visit_block(&repeat.body));
	}

	fn visit_expr_closure(&mut self, closure: &'ast ExprClosure) {
		if matches!(*closure.body, Expr::Block(_)) {
			self.deeper(|branches| visit::visit_expr_closure(branches, closure));
		} else {
			visit::visit_expr_closure(self, closure);
		}
	}

	fn visit_expr_try(&mut self, tried: &'ast ExprTry) {
		self.early_errors += 1;
		visit::visit_expr_try(self, tried);
	}

	/// `let ... else` is a branch too.
	fn visit_local(&mut self, local: &'ast Local) {
		if local
			.init
			.as_ref()
			.is_some_and(|value| value.diverge.is_some())
		{
			self.ways += 1;
			self.nested_branch();
		}
		visit::visit_local(self, local);
	}

	fn visit_expr_binary(&mut self, binary: &'ast ExprBinary) {
		if matches!(binary.op, BinOp::And(_) | BinOp::Or(_)) {
			let operators = self.condition(&Expr::Binary(binary.clone()), None);
			self.ways += operators;
			self.widest_condition = self.widest_condition.max(operators);
		} else {
			visit::visit_expr_binary(self, binary);
		}
	}

	fn visit_macro(&mut self, called: &'ast Macro) {
		if macros::name(called) == "ensure" {
			self.ways += 1;
		}
		match macros::arguments(called) {
			Some(arguments) => {
				for argument in &arguments {
					self.visit_expr(argument);
				}
			}
			None => self.search(called.tokens.clone()),
		}
	}

	/// An item in a function has branches of its own.
	fn visit_item(&mut self, _: &'ast Item) {}
}
