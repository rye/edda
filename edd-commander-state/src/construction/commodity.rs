/// Turns a commodity's symbol or English name into one key, to compare them.
///
/// The key is in lower case and has only ASCII letters and digits: `$Steel_name;`, `steel`
/// and `Steel` all give `steel`. It does not match if the game's symbol is another word
/// than the name: limpets are `drones`. A name in another language gives another key, or
/// an empty one.
///
/// ```
/// use edd_commander_state::construction::commodity_key;
///
/// assert_eq!(commodity_key("$CeramicComposites_name;"), "ceramiccomposites");
/// assert_eq!(commodity_key("Ceramic Composites"), "ceramiccomposites");
/// ```
#[must_use]
pub fn commodity_key(name: &str) -> String {
	name.to_ascii_lowercase()
		.trim_start_matches('$')
		.trim_end_matches(';')
		.trim_end_matches("_name")
		.chars()
		.filter(char::is_ascii_alphanumeric)
		.collect()
}

#[cfg(test)]
mod tests {
	use super::commodity_key;

	#[test]
	fn case_is_ignored_in_the_name_and_the_suffix() {
		for name in ["$Steel_name;", "$steel_name;", "$STEEL_NAME;", "Steel"] {
			assert_eq!(commodity_key(name), "steel", "{name}");
		}
	}
}
