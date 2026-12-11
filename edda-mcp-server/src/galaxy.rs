//! Local validation before forwarding commodity requests to HTTP.
use edda_domain::query::CommodityQuery;

pub(crate) fn validate(query: &CommodityQuery) -> anyhow::Result<()> {
	anyhow::ensure!(
		!query.commodity.trim().is_empty()
			&& query.commodity.len() <= 128
			&& !query.commodity.chars().any(char::is_control)
			&& query.commodity.bytes().any(|b| b.is_ascii_alphanumeric())
			&& query.radius_ly.is_finite()
			&& (0.0..=100_000.0).contains(&query.radius_ly)
			&& (1..=100).contains(&query.limit)
			&& query.min_stock <= i64::MAX as u64
			&& query.max_age_seconds.is_none_or(|n| n <= i64::MAX as u64)
			&& query
				.center
				.is_none_or(|p| p.iter().all(|n| n.is_finite() && n.abs() <= 1e7)),
		"invalid_commodity_query"
	);
	Ok(())
}
