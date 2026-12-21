//! Arguments and request shape for comparing private market snapshots.
use anyhow::{Result, ensure};
use reqwest::StatusCode;
use rmcp::schemars;
use serde::Deserialize;

/// Refusal codes the API may return for a comparison, relayed verbatim.
pub(crate) const CODES: [(StatusCode, &str); 6] = [
	(StatusCode::BAD_REQUEST, "invalid_market_diff_query"),
	(StatusCode::NOT_FOUND, "market_snapshot_not_found"),
	(StatusCode::CONFLICT, "different_markets"),
	(
		StatusCode::UNPROCESSABLE_ENTITY,
		"market_snapshot_unreadable",
	),
	(StatusCode::UNAUTHORIZED, "unauthorized"),
	(StatusCode::TOO_MANY_REQUESTS, "market_reads_busy"),
];

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Args {
	/// Exact market ID as a decimal string. Required unless `to` or `from` is given.
	pub market_id: Option<String>,
	/// Starting snapshot ID from `list_market_snapshots`. Defaults to the next older snapshot relative to `to`.
	pub from: Option<String>,
	/// Ending snapshot ID. Defaults to the latest by game time. Changes are `to` minus `from` even for reversed IDs.
	pub to: Option<String>,
	/// Up to 64 commodity names, matched case-insensitively against the symbol (for example `platinum`), `Name` or `Name_Localised`.
	pub commodities: Option<Vec<String>>,
	/// Omit changed rows whose largest stock, demand or price change is smaller. Added and removed commodities are always reported.
	pub min_change: Option<u64>,
	/// Also report commodities whose stock, demand and prices did not change. Defaults to false.
	pub include_unchanged: Option<bool>,
	/// Number of matching commodity rows to skip. Defaults to zero.
	pub offset: Option<usize>,
	/// At most 100 commodity rows; defaults to 50, ordered by commodity name.
	pub limit: Option<usize>,
}

fn snapshot_id(id: &str) -> bool {
	id.len() == 64
		&& id
			.bytes()
			.all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Adds validated arguments to the comparison endpoint URL.
pub(crate) fn url(mut url: reqwest::Url, args: &Args) -> Result<reqwest::Url> {
	ensure!(
		args.market_id.is_some() || args.from.is_some() || args.to.is_some(),
		"market_id, from or to is required"
	);
	let mut query = url.query_pairs_mut();
	if let Some(id) = &args.market_id {
		ensure!(
			id.parse::<u64>().is_ok_and(|v| v.to_string() == *id),
			"invalid market_id"
		);
		query.append_pair("market_id", id);
	}
	for (name, id) in [("from", &args.from), ("to", &args.to)] {
		if let Some(id) = id {
			ensure!(snapshot_id(id), "invalid {name} snapshot ID");
			query.append_pair(name, id);
		}
	}
	if let Some(names) = &args.commodities {
		ensure!(
			(1..=64).contains(&names.len())
				&& names.iter().all(|name| {
					let name = name.trim();
					!name.is_empty() && name.chars().count() <= 100 && !name.contains(',')
				}),
			"commodities must list 1–64 names of up to 100 characters without commas"
		);
		query.append_pair("commodities", &names.join(","));
	}
	if let Some(minimum) = args.min_change {
		query.append_pair("min_change", &minimum.to_string());
	}
	if let Some(include) = args.include_unchanged {
		query.append_pair("include_unchanged", &include.to_string());
	}
	if let Some(offset) = args.offset {
		query.append_pair("offset", &offset.to_string());
	}
	if let Some(limit) = args.limit {
		ensure!((1..=100).contains(&limit), "limit must be 1..100");
		query.append_pair("limit", &limit.to_string());
	}
	drop(query);
	Ok(url)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn base() -> reqwest::Url {
		reqwest::Url::parse("http://fixture/v1/commander/market-snapshots/diff").unwrap()
	}

	#[test]
	fn arguments_map_to_an_encoded_bounded_query() {
		let args = Args {
			market_id: Some(u64::MAX.to_string()),
			from: Some("a".repeat(64)),
			commodities: Some(vec!["Low Temperature Diamonds".into(), "gold".into()]),
			min_change: Some(5),
			include_unchanged: Some(true),
			limit: Some(10),
			..Args::default()
		};
		let url = url(base(), &args).unwrap();
		let pairs: Vec<_> = url.query_pairs().into_owned().collect();
		assert_eq!(
			pairs,
			[
				("market_id".into(), u64::MAX.to_string()),
				("from".into(), "a".repeat(64)),
				("commodities".into(), "Low Temperature Diamonds,gold".into()),
				("min_change".into(), "5".into()),
				("include_unchanged".into(), "true".into()),
				("limit".into(), "10".into()),
			]
		);
	}

	#[test]
	fn invalid_arguments_are_refused_before_any_request() {
		let refused = [
			Args::default(),
			Args {
				market_id: Some("01".into()),
				..Args::default()
			},
			Args {
				to: Some("../secret".into()),
				..Args::default()
			},
			Args {
				market_id: Some("1".into()),
				commodities: Some(vec!["gold,silver".into()]),
				..Args::default()
			},
			Args {
				market_id: Some("1".into()),
				commodities: Some(Vec::new()),
				..Args::default()
			},
			Args {
				market_id: Some("1".into()),
				limit: Some(0),
				..Args::default()
			},
		];
		for args in &refused {
			assert!(url(base(), args).is_err());
		}
	}
}
