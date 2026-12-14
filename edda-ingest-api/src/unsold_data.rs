//! The private read of data that the commander holds and has not sold.
use edda_commander::unsold_data::{LIMITS, UnsoldData};
use edda_domain::query::{UnsoldDataQuery as Query, UnsoldDataView as View};
use serde::Serialize;
use serde_json::{Value, json};

/// `None` when the requested page size is out of range.
pub(crate) fn view(
	data: &UnsoldData,
	query: &Query,
	processed_through: u64,
	received_through: u64,
	gap: bool,
) -> Option<Value> {
	let limit = query.rows()?;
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
	Some(json!({
		"schema_version": 1,
		"unsold": {
			"estimated_credits": estimated_credits,
			"oldest": oldest,
			"exploration": exploration,
			"exobiology": exobiology,
		},
		"page": page(data, query, limit),
		"coverage": {
			"processed_through": processed_through.to_string(),
			"received_through": received_through.to_string(),
			"transport_gap": gap,
			"truncated": omissions.truncated(),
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
			"discovery_scan_credit",
			"full_system_bonuses",
			"first_logged_bonus",
		],
		"caveat": "Estimates from the commander's own journal, not guaranteed payouts. Unvalued items are counted, never priced at zero.",
	}))
}

fn page(data: &UnsoldData, query: &Query, limit: usize) -> Value {
	let offset = query.offset;
	let (total, rows) = match query.view {
		View::Systems => rows(data.systems().into_iter(), offset, limit),
		View::Organisms => rows(data.organisms().into_iter(), offset, limit),
		View::Sales => rows(data.sales(), offset, limit),
		View::Losses => rows(data.losses().into_iter(), offset, limit),
		View::LostSystems => rows(data.lost_systems().into_iter(), offset, limit),
		View::LostOrganisms => rows(data.lost_organisms().into_iter(), offset, limit),
	};
	let next = offset.saturating_add(limit);
	json!({
		"view": query.view,
		"offset": offset,
		"total": total,
		"next_offset": (next < total).then_some(next),
		"rows": rows,
	})
}

fn rows<T: Serialize>(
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
