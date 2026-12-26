/// The part of a commodity name that its symbol and its English name share:
/// `$Steel_name;`, `steel` and `Steel` all give `steel`.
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
