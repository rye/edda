//! The private read of the fines and bounties that the commander owes.
use crate::read_models::Position;
use crate::unsold_data::{page_json, rows};
use edd_commander_state::crime_debts::{CrimeDebts, DebtKind, LIMITS, Standing};
use edd_domain::query::{CrimeDebtsQuery as Query, CrimeDebtsView as View};
use serde_json::{Value, json};

/// `None` when the requested page size is out of range.
pub(crate) fn view(data: &CrimeDebts, query: &Query, position: Position) -> Option<Value> {
	let limit = query.rows()?;
	let offset = query.offset;
	let page = match query.view {
		View::Debts => rows(data.debts().into_iter(), offset, limit),
		View::Crimes => rows(data.crimes().into_iter(), offset, limit),
	};
	let (bounty_standing, bounties) = totals(data, DebtKind::Bounty, position);
	let (fine_standing, fines) = totals(data, DebtKind::Fine, position);
	let outdated = [&bounties, &fines]
		.into_iter()
		.any(|totals| totals["may_be_outdated"] == true);
	Some(json!({
		"schema_version": 1,
		"standing": bounty_standing.max(fine_standing),
		"bounties": bounties,
		"fines": fines,
		"last_death": data.last_death(),
		"page": page_json(query.view, offset, limit, page),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"debts_may_be_outdated": outdated,
			"omitted": data.omissions(),
		},
		"limits": {
			"page_rows": Query::MAX_ROWS,
			"debt_rows": LIMITS.debts,
			"crimes_per_debt": LIMITS.crimes,
		},
		"caveat": "Debts that the commander owes, not vouchers earned. Amounts are the crimes in the journal minus the payments; no event lists what is owed. no_known_debt is not a clean record: older debts and missed crimes are unknown. null is unknown, not zero. No event says when an unconfirmed crime is dropped or what a death paid, so those debts stay listed.",
	}))
}

/// The totals of one kind, with every reason to doubt them.
fn totals(data: &CrimeDebts, kind: DebtKind, position: Position) -> (Standing, Value) {
	let totals = data.totals(kind, position.is_behind());
	// Records after a gap wait, and any of them can be a crime or a payment.
	let behind = [
		(position.transport_gap, "transport_gap"),
		(
			position.processed_through < position.received_through,
			"events_not_yet_processed",
		),
	];
	let reasons: Vec<_> = behind
		.into_iter()
		.filter(|(applies, _)| *applies)
		.map(|(_, reason)| json!(reason))
		.chain(totals.doubts.iter().map(|doubt| json!(doubt)))
		.collect();
	let mut view = json!(totals);
	view["may_be_outdated"] = json!(!reasons.is_empty());
	view["reasons"] = json!(reasons);
	(totals.standing, view)
}
