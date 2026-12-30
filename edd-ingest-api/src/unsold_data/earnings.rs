//! Realized credits from the commander's own retained sales over a window.
use crate::read_models::Position;
use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use edd_commander_state::unsold_data::{Sale, SaleDetail, UnsoldData};
use edd_domain::query::EarningsWindow;
use serde_json::{Value, json};

/// Credits that one kind of sale reported in the window.
#[derive(Default)]
struct Kind {
	sales: u64,
	credits: u64,
	unknown_amount_sales: u64,
	overflowed: bool,
}

impl Kind {
	fn add(&mut self, amount: Option<u64>) {
		self.sales += 1;
		match amount {
			None => self.unknown_amount_sales += 1,
			Some(amount) => match self.credits.checked_add(amount) {
				Some(total) => self.credits = total,
				None => self.overflowed = true,
			},
		}
	}

	/// Unknown when every amount is missing or the sum overflows.
	fn credits(&self) -> Option<u64> {
		(!self.overflowed && (self.sales == 0 || self.unknown_amount_sales < self.sales))
			.then_some(self.credits)
	}

	fn json(&self) -> Value {
		json!({
			"sales": self.sales,
			"credits": self.credits(),
			"unknown_amount_sales": self.unknown_amount_sales,
		})
	}
}

/// What the game reported paying: `TotalEarnings` for exploration data and
/// `Value + Bonus` for samples. Never an estimate or a reference price.
fn proceeds(sale: &Sale) -> Option<u64> {
	match sale.detail {
		SaleDetail::Exploration(_) => sale.reported.total_earnings,
		SaleDetail::Exobiology(_) => sale.reported.value,
	}
}

fn time(sale: &Sale) -> Option<DateTime<FixedOffset>> {
	DateTime::parse_from_rfc3339(sale.evidence.observed_at.as_deref()?).ok()
}

fn utc(time: &DateTime<FixedOffset>) -> String {
	time.with_timezone(&Utc)
		.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

/// Every retained sale in `window`, independent of the page. `now_ms` is the
/// read time in Unix milliseconds.
pub(super) fn realized(
	data: &UnsoldData,
	window: &EarningsWindow,
	position: Position,
	now_ms: i64,
) -> Value {
	let mut total = Kind::default();
	let mut exploration = Kind::default();
	let mut exobiology = Kind::default();
	let mut untimed_sales = 0_u64;
	let mut first: Option<DateTime<FixedOffset>> = None;
	let mut last: Option<DateTime<FixedOffset>> = None;
	for sale in data.sales() {
		let Some(at) = time(sale) else {
			untimed_sales += 1;
			continue;
		};
		if !window.contains(&at) {
			continue;
		}
		first = Some(first.map_or(at, |old| old.min(at)));
		last = Some(last.map_or(at, |old| old.max(at)));
		let amount = proceeds(sale);
		total.add(amount);
		match sale.detail {
			SaleDetail::Exploration(_) => exploration.add(amount),
			SaleDetail::Exobiology(_) => exobiology.add(amount),
		}
	}

	let omissions = data.omissions();
	let mut reasons = Vec::new();
	if position.transport_gap {
		reasons.push("transport_gap");
	}
	if position.processed_through < position.received_through {
		reasons.push("events_not_yet_processed");
	}
	if omissions.sales > 0
		&& data
			.latest_omitted_sale()
			.is_none_or(|at| window.from <= at)
	{
		reasons.push("sale_retention_limit");
	}
	if untimed_sales > 0 {
		reasons.push("sales_without_a_valid_time");
	}
	if omissions.invalid_sales > 0 {
		reasons.push("malformed_sales");
	}
	if omissions.unreadable_lines > 0 {
		reasons.push("unreadable_journal_lines");
	}
	let sales_may_be_missing = !reasons.is_empty();
	let credits = total.credits();
	let credits_per_hour = credits.and_then(|credits| {
		let nanos = (window.to - window.from).to_std().ok()?.as_nanos();
		u64::try_from(u128::from(credits) * 3_600_000_000_000 / nanos).ok()
	});
	json!({
		"window": {
			"from": utc(&window.from),
			"to": utc(&window.to),
			"interval": "from_inclusive_to_exclusive",
			"elapsed_milliseconds": window.elapsed_milliseconds(),
			"elapsed_meaning": "wall_clock_length_of_the_requested_window",
			"ends_after_read_time": window.to.timestamp_millis() > now_ms,
		},
		"credits": credits,
		"credits_per_hour": credits_per_hour,
		"credits_overflowed": total.overflowed,
		"rate_overflowed": credits.is_some() && credits_per_hour.is_none(),
		"credits_are_lower_bound": sales_may_be_missing || total.unknown_amount_sales > 0,
		"sales": total.sales,
		"unknown_amount_sales": total.unknown_amount_sales,
		"first_sale_at": first.as_ref().map(utc),
		"last_sale_at": last.as_ref().map(utc),
		"exploration": exploration.json(),
		"exobiology": exobiology.json(),
		"coverage": {
			"sales_may_be_missing": sales_may_be_missing,
			"reasons": reasons,
			"sales_without_a_valid_time": untimed_sales,
			"latest_omitted_sale_at": data.latest_omitted_sale().as_ref().map(utc),
		},
		"source": "Reported proceeds of the commander's own retained sales: TotalEarnings for exploration data, Value plus Bonus for samples. No estimates or reference prices.",
		"caveat": "Credits per hour divide by the whole window, including time not playing or not captured in the journal. Sales made while no journal was captured are unknown. A sale without a reported amount is counted in unknown_amount_sales, never as zero.",
	})
}
