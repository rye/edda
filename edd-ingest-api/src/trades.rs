//! The private read of what the commander traded, and what the cargo aboard cost.
use crate::read_models::Position;
use crate::unsold_data::{page_json, rows};
use edd_commander_state::trades::{LIMITS, Range, Trades};
use edd_domain::query::{TradesQuery as Query, TradesView as View};
use serde::Serialize;
use serde_json::{Value, json};

/// `None` when the page size or the time range is not usable.
pub(crate) fn view(data: &Trades, query: &Query, position: Position) -> Option<Value> {
	let limit = query.rows()?;
	let offset = query.offset;
	let (from, to) = query.range().ok()?;
	let pending = position.is_behind();
	let ledger = data.ledger(
		Range {
			from: from.map(|time| time.to_utc()),
			to: to.map(|time| time.to_utc()),
		},
		pending,
	);
	let page = match query.view {
		View::Trades => rows(ledger.trades.iter(), offset, limit),
		View::Cargo => rows(data.cargo(pending).into_iter(), offset, limit),
	};
	let trades = doubted(
		json!({
			"from": query.from,
			"to": query.to,
			"sales": ledger.sales,
			"purchases": ledger.purchases,
		}),
		&ledger.doubts,
		position,
	);
	let totals = data.cargo_totals(pending);
	let cargo = doubted(json!(totals), &totals.doubts, position);
	Some(json!({
		"schema_version": 1,
		"trades": trades,
		"cargo": cargo,
		"last_death": data.last_death(),
		"page": page_json(query.view, offset, limit, page),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"omitted": data.omissions(),
		},
		"limits": {
			"page_rows": Query::MAX_ROWS,
			"trades": LIMITS.trades,
			"cargo_rows": LIMITS.cargo,
		},
		"caveat": "When trades.may_be_outdated is true, totals cover only captured trades. Missing sales could raise or lower profit. A sale earns the credits received minus units times AvgPricePaid. Where that is 0 (without_price_paid), all of the sale counts as profit, whatever the goods took to get. The cost of the cargo aboard is rebuilt from purchases and is null when cargo came aboard without a price or something may have been missed. null is unknown, not zero. Fuel, repairs, limpets, fines and carrier running costs are not counted.",
	}))
}

/// Adds every reason to doubt a part of the answer.
fn doubted(mut view: Value, doubts: &[impl Serialize], position: Position) -> Value {
	// Records after a gap wait, and any of them can be a trade.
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
		.chain(doubts.iter().map(|doubt| json!(doubt)))
		.collect();
	view["may_be_outdated"] = json!(!reasons.is_empty());
	view["reasons"] = json!(reasons);
	view
}
