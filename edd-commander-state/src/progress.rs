/// How far a journal has been read, by which parser, and what that parser
/// could not make sense of. One journal has one position, however many
/// commanders it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
	pub(crate) parser_version: u32,
	pub(crate) processed_through: u64,
	pub(crate) unknown_events: u64,
	pub(crate) malformed_events: u64,
	pub(crate) warnings: Vec<String>,
}

impl Progress {
	pub(crate) fn new(parser_version: u32) -> Self {
		Self {
			parser_version,
			processed_through: 0,
			unknown_events: 0,
			malformed_events: 0,
			warnings: Vec::new(),
		}
	}

	#[must_use]
	pub fn parser_version(&self) -> u32 {
		self.parser_version
	}

	/// Sequence of the last record read; 0 before the first.
	#[must_use]
	pub fn processed_through(&self) -> u64 {
		self.processed_through
	}

	/// Events of a kind that no rule covers.
	#[must_use]
	pub fn unknown_events(&self) -> u64 {
		self.unknown_events
	}

	/// Records that were not readable as an event.
	#[must_use]
	pub fn malformed_events(&self) -> u64 {
		self.malformed_events
	}

	/// Each warning code once, in the order they first came up.
	#[must_use]
	pub fn warnings(&self) -> &[String] {
		&self.warnings
	}

	pub(crate) fn warn(&mut self, code: &str) {
		if !self.warnings.iter().any(|known| known == code) {
			self.warnings.push(code.into());
		}
	}
}
