//! Reads the arguments of macros.
use syn::{Expr, Macro, Token, punctuated::Punctuated};

/// The arguments, if they are Rust expressions with commas between them, as in `format!` or
/// `ensure!`. The bodies of `select!` and `json!` are not.
pub(crate) fn arguments(called: &Macro) -> Option<Punctuated<Expr, Token![,]>> {
	called.parse_body_with(Punctuated::parse_terminated).ok()
}

/// The last part of the name, so `tokio::select!` is `select`.
pub(crate) fn name(called: &Macro) -> String {
	called
		.path
		.segments
		.last()
		.map_or_else(String::new, |part| part.ident.to_string())
}
