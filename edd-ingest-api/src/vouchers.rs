//! The private read of bounty vouchers and combat bonds that are not redeemed.
use crate::read_models::Position;
use crate::unsold_data::{page_json, rows};
use edd_commander_state::vouchers::{LIMITS, VoucherKind, Vouchers};
use edd_domain::query::{VouchersQuery as Query, VouchersView as View};
use serde_json::{Value, json};

/// `None` when the requested page size is out of range.
pub(crate) fn view(data: &Vouchers, query: &Query, position: Position) -> Option<Value> {
	let limit = query.rows()?;
	let offset = query.offset;
	let page = match query.view {
		View::Held => rows(data.held().into_iter(), offset, limit),
		View::Lost => rows(data.lost().into_iter(), offset, limit),
	};
	let bounties = totals(data, VoucherKind::Bounty, position);
	let combat_bonds = totals(data, VoucherKind::CombatBond, position);
	let outdated = [&bounties, &combat_bonds]
		.into_iter()
		.any(|totals| totals["may_be_outdated"] == true);
	Some(json!({
		"schema_version": 1,
		"bounties": bounties,
		"combat_bonds": combat_bonds,
		"last_death": data.last_death(),
		"page": page_json(query.view, offset, limit, page),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"vouchers_may_be_outdated": outdated,
			"omitted": data.omissions(),
		},
		"limits": {
			"page_rows": Query::MAX_ROWS,
			"held_rows": LIMITS.held,
			"losses": LIMITS.losses,
			"lost_rows": LIMITS.lost,
		},
		"caveat": "Amounts are what the game awarded minus what was redeemed; no event lists the vouchers held. null is unknown, not zero, and known_credits is the part that is known. Rows subtract what a voucher was worth, before a broker's cut. The game never says what a death cost: loss_is_certain follows player reports and is true only for bounties when the ship was lost.",
	}))
}

/// The totals of one kind, with every reason to doubt them.
fn totals(data: &Vouchers, kind: VoucherKind, position: Position) -> Value {
	let totals = data.totals(kind, position.is_behind());
	// Records after a gap wait, and any of them can be about a voucher.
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
	view
}
