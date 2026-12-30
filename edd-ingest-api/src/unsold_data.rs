//! The private read of data that the commander holds and has not sold.
use crate::read_models::Position;
use edd_commander_state::unsold_data::{LIMITS, UnsoldData};
use edd_domain::query::{UnsoldDataQuery as Query, UnsoldDataView as View};
use serde::Serialize;
use serde_json::{Value, json};

mod earnings;
#[cfg(test)]
mod tests;

/// `None` when the requested page size or earnings window is invalid.
pub(crate) fn view(data: &UnsoldData, query: &Query, position: Position) -> Option<Value> {
	let now_ms = std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.ok()
		.and_then(|since| i64::try_from(since.as_millis()).ok())
		.unwrap_or(i64::MAX);
	view_at(data, query, position, now_ms)
}

/// [`view`] at a read time in Unix milliseconds.
fn view_at(data: &UnsoldData, query: &Query, position: Position, now_ms: i64) -> Option<Value> {
	let limit = query.rows()?;
	let window = query.earnings_window().ok()?;
	let exploration = data.exploration();
	let exobiology = data.exobiology();
	let estimated_credits = exploration
		.estimated_credits
		.into_iter()
		.chain(exobiology.estimated_credits)
		.reduce(u64::saturating_add);
	let oldest = exploration
		.oldest
		.iter()
		.chain(&exobiology.oldest)
		.min_by_key(|first| first.sequence)
		.cloned();
	let omissions = data.omissions();
	let mut view = json!({
		"schema_version": 1,
		"unsold": {
			"estimated_credits": estimated_credits,
			"last_death": data.last_death(),
			"oldest": oldest,
			"exploration": exploration,
			"exobiology": exobiology,
			"discovery_scan_only_systems": data.discovery_scan_only_systems(),
		},
		"page": page(data, query, limit),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"truncated": omissions.truncated(),
			"holdings_may_be_overstated": position.transport_gap || data.may_overstate(),
			"omitted": omissions,
		},
		"limits": {
			"page_rows": query.view.max_rows(),
			"unsold_bodies": LIMITS.unsold_bodies,
			"unsold_organisms": LIMITS.unsold_organisms,
			"sales": LIMITS.sales,
			"losses": LIMITS.losses,
		},
		"estimate_excludes": [
			"discovery_scan_credit_above_minimum_for_unscanned_bodies",
			"full_system_bonuses_for_first_discoverer",
			"first_logged_bonus",
		],
		"caveat": "Estimates are usually lower than the real payout, mostly because unscanned bodies are credited only the minimum. Items without a value are counted, never priced at zero. After a death on foot, in an SRV or in an unclear place, exobiology data counts as lost and exploration data stays held, marked as possibly lost.",
	});
	if let (Some(window), Some(fields)) = (window, view.as_object_mut()) {
		fields.insert(
			"realized_earnings".to_owned(),
			earnings::realized(data, &window, position, now_ms),
		);
	}
	Some(view)
}

/// The totals of [`view`] alone.
pub(crate) fn without_page(mut view: Value) -> Value {
	if let Some(fields) = view.as_object_mut() {
		fields.remove("page");
		if let Some(Value::Object(limits)) = fields.get_mut("limits") {
			limits.remove("page_rows");
		}
	}
	view
}

fn page(data: &UnsoldData, query: &Query, limit: usize) -> Value {
	let offset = query.offset;
	let rows = match query.view {
		View::Systems => rows(data.systems().into_iter(), offset, limit),
		View::Organisms => rows(data.organisms().into_iter(), offset, limit),
		View::Sales => rows(data.sales(), offset, limit),
		View::Losses => rows(data.losses().into_iter(), offset, limit),
		View::LostSystems => rows(data.lost_systems().into_iter(), offset, limit),
		View::LostOrganisms => rows(data.lost_organisms().into_iter(), offset, limit),
	};
	page_json(query.view, offset, limit, rows)
}

pub(crate) fn page_json(
	view: impl Serialize,
	offset: usize,
	limit: usize,
	(total, rows): (usize, Vec<Value>),
) -> Value {
	let next = offset.saturating_add(limit);
	json!({
		"view": view,
		"offset": offset,
		"total": total,
		"next_offset": (next < total).then_some(next),
		"rows": rows,
	})
}

pub(crate) fn rows<T: Serialize>(
	rows: impl ExactSizeIterator<Item = T>,
	offset: usize,
	limit: usize,
) -> (usize, Vec<Value>) {
	let total = rows.len();
	let rows = rows
		.skip(offset)
		.take(limit)
		.map(|row| json!(row))
		.collect();
	(total, rows)
}
