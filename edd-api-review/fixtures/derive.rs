//! Stands in for `serde_derive`, whose derive also permits the `serde` attributes.
extern crate proc_macro;
use proc_macro::{TokenStream, TokenTree};

#[proc_macro_derive(Deserialize, attributes(serde))]
pub fn deserialize(item: TokenStream) -> TokenStream {
	let mut words = item.into_iter().filter_map(|token| match token {
		TokenTree::Ident(word) => Some(word.to_string()),
		_ => None,
	});
	words.find(|word| word == "enum");
	let name = words.next().unwrap();
	let code = format!("#[automatically_derived] impl Deserialize for {name} {{}}");
	code.parse().unwrap()
}
