use anyhow::Result;
use edda_galaxy_contract::*;
use serde_json::Value;
use std::collections::BTreeMap;

pub fn observation(fixture: &Value, row: &Value) -> Result<MarketObservation> {
	let commodities = if row["empty"] == true {
		BTreeMap::new()
	} else {
		[(
			"gold".into(),
			CommodityValues {
				stock: row["stock"].as_u64(),
				demand: None,
				buy_price: Some(100),
				sell_price: Some(90),
				extensions: Default::default(),
			},
		)]
		.into()
	};
	Ok(MarketObservation {
		key: MarketKey {
			world: World::Live,
			market_id: serde_json::from_value(fixture["market_id"].clone())?,
		},
		location: SystemKey {
			world: World::Live,
			address: serde_json::from_value(fixture["system_address"].clone())?,
		},
		station_name: Some("Synthetic Port".into()),
		snapshot: Fact {
			value: CommoditySnapshot {
				commodities,
				extensions: Default::default(),
			},
			observed_at: row["at"].as_str().map(str::to_owned),
			support: [Support {
				source: row["source"].as_str().unwrap().into(),
				source_schema: "synthetic-market-v1".into(),
				transformation: VERSION.into(),
				artifact_sha256: None,
				record_sha256: "a".repeat(64),
				record_digest_scope: RecordDigestScope::CanonicalSourceJson,
				source_path: "/commodities".into(),
				original_timestamp: row["at"].as_str().map(str::to_owned),
			}]
			.into(),
		},
	})
}
