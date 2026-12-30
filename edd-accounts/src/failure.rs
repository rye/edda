//! What a request is told when it fails. Causes go to the log without secrets.
use axum::{
	Json,
	http::{HeaderValue, StatusCode, header},
	response::{IntoResponse, Response},
};
use serde_json::json;
use std::fmt;

/// Why a request about accounts failed. Its text is the code that clients receive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Failure {
	/// No session, or one that has ended.
	SignedOut,
	/// The passkey, its answer or the ceremony is not acceptable. It doesn't say why.
	Refused,
	/// The change needs a passkey check in the last few minutes.
	VerifyAgain,
	/// The link is unknown, used, replaced or too old.
	LinkInvalid,
	AdminRequired,
	AddressTaken,
	/// Too many messages in a short time.
	TooSoon,
	/// The settings have no mail server.
	MailOff,
	/// The mail server did not accept a message.
	MailFailed,
	LastPasskey,
	/// Administrators can't lock themselves out.
	OwnAccount,
	AlreadyRegistered,
	/// The code of a collector is wrong, too old or already answered.
	CodeInvalid,
	/// The credential of a collector was revoked or never existed.
	CollectorRefused,
	/// A collector reports more commanders than one PC has.
	TooManyCommanders,
	/// The account would have more bookmarks than one may keep.
	TooManyBookmarks,
	/// The account would have more colony plans than one may keep.
	TooManyColonyPlans,
	/// The commander would support and oppose more names than the list may have.
	TooManyStances,
	/// Somebody else has signed in since the page was loaded.
	OtherAccount,
	/// The value that a change starts from is not there anymore.
	ChangedElsewhere,
	NotFound,
	Invalid,
	WrongOrigin,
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
