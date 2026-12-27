//! Checks of what people write, before PostgreSQL sees it.

/// A number as the game's IDs are written, without a sign or leading zeros.
pub(crate) fn is_id<T: std::str::FromStr + ToString>(text: &str) -> bool {
	text.parse::<T>().is_ok_and(|id| id.to_string() == text)
}

/// Text on one line, without anything that only controls a terminal. PostgreSQL can't keep NUL.
pub(crate) fn is_line(text: &str) -> bool {
	!text.contains(char::is_control)
}

/// As [`is_line`], with any number of lines.
pub(crate) fn is_lines(text: &str) -> bool {
	text.split('\n').all(is_line)
}
