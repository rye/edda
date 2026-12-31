/// How far a journal was read, by which parser version, and what could not be understood.
///
/// It belongs to a [`Journal`](crate::Journal) or a [`Checkpoint`](crate::Checkpoint).
/// The counts and the warnings are about the whole journal. A new commander does not
/// reset them.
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

	/// Which [parser version](crate#parser-versions) reads the journal.
	#[must_use]
	pub fn parser_version(&self) -> u32 {
		self.parser_version
	}

	/// The sequence of the last record read; 0 before the first.
	#[must_use]
	pub fn processed_through(&self) -> u64 {
		self.processed_through
	}

	/// How many events had a kind that the parser version does not know.
	///
	/// Each may have changed the materials. Other parts of the
	/// [`Commander`](crate::Commander) may know the event all the same.
	#[must_use]
	pub fn unknown_events(&self) -> u64 {
		self.unknown_events
	}

	/// How many records were not JSON, or had no text in their field `event`.
	#[must_use]
	pub fn malformed_events(&self) -> u64 {
		self.malformed_events
	}

	/// Codes for what may be wrong with the [`Situation`](crate::Situation) because of
	/// what was read, such as `UNSUPPORTED_JOURNAL_EVENTS` or
	/// `LOCATION_WITHOUT_VALID_POSITION`.
	///
	/// Each code is there once, in the order in which they first came up. A code stays,
	/// also when a later event sets the matter right.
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
