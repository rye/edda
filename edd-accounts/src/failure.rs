//! What a request is told when it fails. Causes go to the log without secrets.
use axum::{
	Json,
	http::{HeaderValue, StatusCode, header},
	response::{IntoResponse, Response},
};
use serde_json::json;
use std::fmt;

/// Why a request about accounts failed.
///
/// As a response it has a suitable status, and the JSON `{"error": "<code>"}`, for
/// example `{"error": "signed_out"}` with status 401. [`Display`](fmt::Display) gives the
/// same code. What went wrong in the server is written to its log and not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Failure {
	/// Nobody is signed in: there is no session, it has ended, or the account was
	/// disabled.
	SignedOut,
	/// The passkey, or the browser's answer with it, is not acceptable.
	///
	/// It doesn't say why, because that would help an attacker. An answer that comes too
	/// late is refused too.
	Refused,
	/// The change needs a check with the passkey in the last five minutes. Ask for one,
	/// and try again.
	VerifyAgain,
	/// The link is unknown, used, replaced or too old, or its account is disabled.
	LinkInvalid,
	/// The account may not do this.
	///
	/// Mostly it is something for administrators. It is also the answer if somebody else
	/// has paired this collector before.
	AdminRequired,
	/// Another account has this email address.
	AddressTaken,
	/// Too many attempts in a short time.
	///
	/// This limits messages to a new email address, and wrong codes of collectors.
	TooSoon,
	/// An email would be needed, but the settings have no mail server.
	MailOff,
	/// The mail server did not accept a message.
	MailFailed,
	/// Without this passkey the account could not sign in any more, so it can't be
	/// removed.
	LastPasskey,
	/// Administrators can't change this about their own account.
	///
	/// So they can't lock themselves out by mistake.
	OwnAccount,
	/// The passkey is stored already.
	AlreadyRegistered,
	/// The code of a collector is wrong, too old or already answered.
	CodeInvalid,
	/// The credential of a collector is missing, wrong or revoked, or the account that
	/// approved the collector is disabled.
	CollectorRefused,
	/// The collector has reported 64 commanders already, which is more than one PC should
	/// have.
	TooManyCommanders,
	/// The account would have more than [`MOST_BOOKMARKS`](crate::MOST_BOOKMARKS).
	TooManyBookmarks,
	/// The account would have more than [`MOST_COLONY_PLANS`](crate::MOST_COLONY_PLANS).
	TooManyColonyPlans,
	/// The commander's list would have more than [`MOST_STANCES`](crate::MOST_STANCES).
	TooManyStances,
	/// The change names another account than the one that is signed in.
	///
	/// This happens when somebody else has signed in since the page was loaded, for
	/// example in another tab.
	OtherAccount,
	/// What the change starts from is no longer what is stored.
	///
	/// Another device or tab has changed it. Load it again, and let the user decide. For
	/// colony plans there is [`Saved::ChangedElsewhere`](crate::Saved::ChangedElsewhere)
	/// instead.
	ChangedElsewhere,
	/// It does not exist, or the account may not know about it.
	NotFound,
	/// The request can't be read, is too large or came too slowly, or a value is outside
	/// its limits.
	Invalid,
	/// The request does not come from the page where people sign in.
	///
	/// A request that changes something or opens a WebSocket must have an `Origin` header
	/// with an address from the [settings](crate::Config). The requests of collectors
	/// don't need one.
	WrongOrigin,
	/// The server could not do it, mostly because the database did not answer. Trying
	/// again can help.
	Unavailable,
}

impl Failure {
	fn parts(self) -> (StatusCode, &'static str) {
		match self {
			Self::SignedOut => (StatusCode::UNAUTHORIZED, "signed_out"),
			Self::Refused => (StatusCode::FORBIDDEN, "passkey_refused"),
			Self::VerifyAgain => (StatusCode::FORBIDDEN, "verify_again"),
			Self::LinkInvalid => (StatusCode::GONE, "link_invalid"),
			Self::AdminRequired => (StatusCode::FORBIDDEN, "admin_required"),
			Self::AddressTaken => (StatusCode::CONFLICT, "address_taken"),
			Self::TooSoon => (StatusCode::TOO_MANY_REQUESTS, "too_soon"),
			Self::MailOff => (StatusCode::CONFLICT, "mail_off"),
			Self::MailFailed => (StatusCode::BAD_GATEWAY, "mail_failed"),
			Self::LastPasskey => (StatusCode::CONFLICT, "last_passkey"),
			Self::OwnAccount => (StatusCode::CONFLICT, "own_account"),
			Self::AlreadyRegistered => (StatusCode::CONFLICT, "already_registered"),
			Self::CodeInvalid => (StatusCode::NOT_FOUND, "code_invalid"),
			Self::CollectorRefused => (StatusCode::UNAUTHORIZED, "collector_refused"),
			Self::TooManyCommanders => (StatusCode::CONFLICT, "too_many_commanders"),
			Self::TooManyBookmarks => (StatusCode::CONFLICT, "too_many_bookmarks"),
			Self::TooManyColonyPlans => (StatusCode::CONFLICT, "too_many_colony_plans"),
			Self::TooManyStances => (StatusCode::CONFLICT, "too_many_stances"),
			Self::OtherAccount => (StatusCode::CONFLICT, "other_account"),
			Self::ChangedElsewhere => (StatusCode::CONFLICT, "changed_elsewhere"),
			Self::NotFound => (StatusCode::NOT_FOUND, "not_found"),
			Self::Invalid => (StatusCode::BAD_REQUEST, "invalid_request"),
			Self::WrongOrigin => (StatusCode::FORBIDDEN, "wrong_origin"),
			Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "accounts_unavailable"),
		}
	}
}

impl fmt::Display for Failure {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.parts().1)
	}
}

impl std::error::Error for Failure {}

impl IntoResponse for Failure {
	fn into_response(self) -> Response {
		let (status, code) = self.parts();
		let mut response = (status, Json(json!({ "error": code }))).into_response();
		response
			.headers_mut()
			.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
		response
	}
}
