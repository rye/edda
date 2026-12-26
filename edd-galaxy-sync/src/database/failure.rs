/// Why a database call failed, as far as callers tell causes apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
	/// The connection broke, or the server stops or starts.
	Unreachable,
	/// TLS or the protocol failed, so the connection is of no more use.
	Protocol,
	TooManyConnections,
	/// The server has no disk space or memory left.
	OutOfResources,
	/// It stopped the statement, usually at the statement timeout.
	Canceled,
	/// A lock timeout, a deadlock or a serialization failure.
	Contended,
	MissingTable,
	/// The login lacks a grant.
	NotPermitted,
	/// The value cannot be sent, has the wrong form or breaks a constraint.
	RejectedValue,
	Other,
}

impl Cause {
	/// None when the error does not come from the database.
	pub(crate) fn of(error: &anyhow::Error) -> Option<Self> {
		error
			.chain()
			.find_map(|cause| cause.downcast_ref::<sqlx::Error>())
			.map(Self::from)
	}
}

impl From<&sqlx::Error> for Cause {
	fn from(error: &sqlx::Error) -> Self {
		let code = match error {
			sqlx::Error::Io(_) => return Self::Unreachable,
			sqlx::Error::Tls(_) | sqlx::Error::Protocol(_) => return Self::Protocol,
			sqlx::Error::Encode(_) => return Self::RejectedValue,
			sqlx::Error::Database(error) => error.code().unwrap_or_default(),
			_ => return Self::Other,
		};
		match &*code {
			"57P01" | "57P02" | "57P03" => Self::Unreachable,
			"53300" => Self::TooManyConnections,
			"57014" => Self::Canceled,
			"55P03" | "40P01" | "40001" => Self::Contended,
			"42P01" => Self::MissingTable,
			"42501" => Self::NotPermitted,
			code => match code.get(..2) {
				Some("08") => Self::Unreachable,
				Some("53") => Self::OutOfResources,
				Some("22" | "23") => Self::RejectedValue,
				_ => Self::Other,
			},
		}
	}
}
