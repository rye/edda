/// Why PostgreSQL did not do what was asked, as far as callers tell causes apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
	/// It stopped the statement, usually at the statement timeout.
	Canceled,
	/// Other requests hold every connection.
	Busy,
	/// The login lacks a grant, which no retry will fix.
	NotPermitted,
	Other,
}

impl From<&anyhow::Error> for Cause {
	fn from(failure: &anyhow::Error) -> Self {
		let Some(error) = failure
			.chain()
			.find_map(|cause| cause.downcast_ref::<sqlx::Error>())
		else {
			return Self::Other;
		};
		if matches!(error, sqlx::Error::PoolTimedOut) {
			return Self::Busy;
		}
		let code = error
			.as_database_error()
			.and_then(sqlx::error::DatabaseError::code);
		match code.as_deref() {
			Some("57014") => Self::Canceled,
			Some("42501") => Self::NotPermitted,
			_ => Self::Other,
		}
	}
}
