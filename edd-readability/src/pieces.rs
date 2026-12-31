//! Finds a part of a function that could be a function of its own.
//!
//! A good part has variables that nothing outside of it uses. The reader of the rest then
//! has fewer to remember. What the part needs from outside would be its arguments, and what
//! others need from it would be its result, so both should be few.
use crate::{Place, macros, names::Variable};
use proc_macro2::{TokenStream, TokenTree};
use serde::Serialize;
use syn::{
	Block, Expr, ExprAsync, ExprBreak, ExprClosure, ExprContinue, ExprForLoop, ExprLoop,
	ExprReturn, ExprWhile, Item, Macro, Stmt,
	spanned::Spanned,
	visit::{self, Visit},
};

/// Neighboring statements that could move into a function.
#[derive(Debug, Serialize)]
pub(crate) struct Piece {
	pub(crate) first_line: usize,
	pub(crate) last_line: usize,
	/// Variables that would be out of the way, because only this part uses them.
	pub(crate) own: Vec<String>,
	/// What the new function would need.
	pub(crate) needs: Vec<String>,
	/// What the rest of the function uses or changes together with it.
	pub(crate) gives: Vec<String>,
}

/// A shorter part is not worth a name, and one with fewer variables hides too little.
const FEWEST_LINES: usize = 10;
const FEWEST_OWN: usize = 3;
/// With more than these, the new function is as hard to follow as the old one.
const MOST_NEEDS: usize = 6;
const MOST_GIVES: usize = 2;
/// How many pieces to name.
const MOST_PIECES: usize = 3;

/// The best pieces of a function that don't overlap, best first.
pub(crate) fn pieces(body: &Block, variables: &[Variable]) -> Vec<Piece> {
	let mut blocks = Blocks(Vec::new());
	visit::visit_block(&mut blocks, body);
	blocks.0.insert(0, body.stmts.clone());

	// A larger part would only move the problem to another function.
	let most_lines = (body.span().end().line - body.span().start().line) / 2;
	let mut found: Vec<Piece> = Vec::new();
	for statements in &blocks.0 {
		for first in 0..statements.len() {
			for last in first..statements.len() {
				found.extend(piece(&statements[first..=last], variables, most_lines));
			}
		}
	}
	found.sort_by_key(|piece| (std::cmp::Reverse(piece.worth()), piece.lines()));

	let mut best: Vec<Piece> = Vec::new();
	for piece in found {
		if best.len() == MOST_PIECES {
			break;
		}
		if best.iter().all(|other| !other.overlaps(&piece)) {
			best.push(piece);
		}
	}
	best
}

impl Piece {
	fn lines(&self) -> usize {
		self.last_line - self.first_line + 1
	}

	/// What the reader of the rest no longer has to remember, against what the call adds.
	fn worth(&self) -> isize {
		let hidden = 2 * self.own.len();
		let added = self.needs.len() + 2 * self.gives.len();
		hidden.cast_signed() - added.cast_signed()
	}

	fn overlaps(&self, other: &Self) -> bool {
		self.first_line <= other.last_line && other.first_line <= self.last_line
	}
}

fn piece(statements: &[Stmt], variables: &[Variable], most_lines: usize) -> Option<Piece> {
	let start: Place = statements.first()?.span().start().into();
	let end: Place = statements.last()?.span().end().into();
	if !(FEWEST_LINES..=most_lines).contains(&(end.line - start.line + 1)) {
		return None;
	}
	let inside = |place: &Place| (start..end).contains(place);
	let mut piece = Piece {
		first_line: start.line,
		last_line: end.line,
		own: Vec::new(),
		needs: Vec::new(),
		gives: Vec::new(),
	};
	for variable in variables {
		if inside(&variable.defined) {
			if variable.last_use() < end {
				piece.own.push(variable.name.clone());
			} else {
				piece.gives.push(variable.name.clone());
			}
		} else if variable.uses.iter().any(inside) {
			if variable.assigned.iter().any(inside) {
				piece.gives.push(variable.name.clone());
			}
			piece.needs.push(variable.name.clone());
		}
	}
	if let Some(Stmt::Expr(value, None)) = statements.last()
		&& !returns_nothing(value)
	{
		piece.gives.push("its last value".into());
	}
	let fits = piece.own.len() >= FEWEST_OWN
		&& piece.needs.len() <= MOST_NEEDS
		&& piece.gives.len() <= MOST_GIVES
		&& piece.worth() > 0
		&& !leaves(statements);
	fits.then_some(piece)
}

/// Whether an expression without a semicolon is probably there for what it does.
fn returns_nothing(value: &Expr) -> bool {
	matches!(value, Expr::ForLoop(_) | Expr::While(_) | Expr::If(_))
}

/// Whether the statements can end something around them, which a function could not do for
/// its caller. A `?` is fine, because the call can have one too.
fn leaves(statements: &[Stmt]) -> bool {
	let mut exits = Exits {
		found: false,
		loops: 0,
	};
	for statement in statements {
		exits.visit_stmt(statement);
	}
	exits.found
}

struct Exits {
	found: bool,
	/// Loops around this place that began inside the statements.
	loops: usize,
}
impl Exits {
	fn in_loop(&mut self, inner: impl FnOnce(&mut Self)) {
		self.loops += 1;
		inner(self);
		self.loops -= 1;
	}

	fn search(&mut self, tokens: TokenStream) {
		for token in tokens {
			match token {
				TokenTree::Group(group) => self.search(group.stream()),
				TokenTree::Ident(word) => {
					let word = word.to_string();
					self.found |= word == "return"
						|| (self.loops == 0 && (word == "break" || word == "continue"));
				}
				TokenTree::Punct(_) | TokenTree::Literal(_) => {}
			}
		}
	}
}
impl<'ast> Visit<'ast> for Exits {
	fn visit_expr_return(&mut self, _: &'ast ExprReturn) {
		self.found = true;
	}

	fn visit_expr_break(&mut self, exit: &'ast ExprBreak) {
		self.found |= self.loops == 0 || exit.label.is_some();
		visit::visit_expr_break(self, exit);
	}

	fn visit_expr_continue(&mut self, exit: &'ast ExprContinue) {
		self.found |= self.loops == 0 || exit.label.is_some();
	}

	fn visit_expr_loop(&mut self, repeat: &'ast ExprLoop) {
		self.in_loop(|exits| visit::visit_expr_loop(exits, repeat));
	}

	fn visit_expr_while(&mut self, repeat: &'ast ExprWhile) {
		self.in_loop(|exits| visit::visit_expr_while(exits, repeat));
	}

	fn visit_expr_for_loop(&mut self, repeat: &'ast ExprForLoop) {
		self.in_loop(|exits| visit::visit_expr_for_loop(exits, repeat));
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

	/// These have ends of their own.
	fn visit_expr_closure(&mut self, _: &'ast ExprClosure) {}
	fn visit_expr_async(&mut self, _: &'ast ExprAsync) {}
	fn visit_item(&mut self, _: &'ast Item) {}
}

/// The statements of each block below the one of the function.
struct Blocks(Vec<Vec<Stmt>>);
impl<'ast> Visit<'ast> for Blocks {
	fn visit_block(&mut self, block: &'ast Block) {
		self.0.push(block.stmts.clone());
		visit::visit_block(self, block);
	}

	fn visit_item(&mut self, _: &'ast Item) {}
}
