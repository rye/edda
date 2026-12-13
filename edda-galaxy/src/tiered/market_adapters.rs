//! Pure source adapters. Callers authorize and resolve the ORIGINAL observation
//! system using existing admission rules; no directory/transport/file access here.
use anyhow::{Context, Result, ensure};
use edda_galaxy_contract::{
	CommerceObservation, CommoditySnapshot, CommodityValues, Fact, MARKET_MAX_SNAPSHOT_BYTES,
	MarketContext, MarketKey, MarketObservation, RecordDigestScope, Support, SystemAddress,
	SystemKey, World, encoded_bytes, normalized_time,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const COMPANION_MARKET_TRANSFORMATION: &str = "edda-companion-market-v1";
pub const EDDN_MARKET_TRANSFORMATION: &str = "edda-eddn-commodity-v1";
const COMMODITY_SCHEMA: &str = "https://eddn.edcd.io/schemas/commodity/3";

/// Already parsed Market.json only, never a collector envelope or current
/// commander context. Missing/null Items emits context but no inventory snapshot.
///
/// # Errors
/// Returns an error if the companion record cannot be mapped to valid commerce observations.
pub fn companion_market(
	raw: &Value,
	location: SystemKey,
	raw_sha256: &str,
) -> Result<Vec<CommerceObservation>> {
	let object = raw.as_object().context("Market.json must be object")?;
	if let Some(event) = object.get("event").filter(|v| !v.is_null()) {
		ensure!(
			event.as_str() == Some("Market"),
			"expected Market.json event"
		);
	}
	adapt(raw, location, raw_sha256, Source::Companion)
}

/// Only production commodity/3 is admitted; test/unsupported schemas produce no
/// observations. World classification is exactly the existing EDDN classifier.
///
/// # Errors
/// Returns an error if the EDDN envelope cannot be mapped to valid commerce observations.
pub fn eddn_market(
	envelope: &Value,
	location: SystemKey,
	raw_sha256: &str,
) -> Result<Vec<CommerceObservation>> {
	if envelope
		.get("$schemaRef")
		.and_then(Value::as_str)
		.map(|s| s.trim_end_matches('#'))
		!= Some(COMMODITY_SCHEMA)
	{
		return Ok(vec![]);
	}
	encoded_bytes(envelope, MARKET_MAX_SNAPSHOT_BYTES)?;
	let classified = match crate::world(envelope) {
		"live" => World::Live,
		"legacy" => World::Legacy,
		_ => World::Unknown,
	};
	ensure!(
		classified == location.world,
		"EDDN world disagrees with resolved observation system"
	);
	adapt(
		envelope.get("message").context("EDDN message missing")?,
		location,
		raw_sha256,
		Source::Eddn,
	)
}
#[derive(Clone, Copy)]
enum Source {
	Companion,
	Eddn,
}
impl Source {
	fn name(self) -> &'static str {
		match self {
			Self::Companion => "companion-market-json",
			Self::Eddn => "eddn",
		}
	}
	fn schema(self) -> &'static str {
		match self {
			Self::Companion => "companion-Market.json",
			Self::Eddn => COMMODITY_SCHEMA,
		}
	}
	fn transformation(self) -> &'static str {
		match self {
			Self::Companion => COMPANION_MARKET_TRANSFORMATION,
			Self::Eddn => EDDN_MARKET_TRANSFORMATION,
		}
	}
	fn fields(self) -> [&'static str; 6] {
		match self {
			Self::Companion => [
				"MarketID",
				"Items",
				"Name",
				"StationName",
				"StationType",
				"CarrierDockingAccess",
			],
			Self::Eddn => [
				"marketId",
				"commodities",
				"name",
				"stationName",
				"stationType",
				"carrierDockingAccess",
			],
		}
	}
	fn path(self, field: &str) -> String {
		if field.is_empty() {
			return match self {
				Self::Companion => "",
				Self::Eddn => "/message",
			}
			.into();
		}
		format!(
			"{}{field}",
			match self {
				Self::Companion => "/",
				Self::Eddn => "/message/",
			}
		)
	}
}
fn address(raw: &Value) -> Result<SystemAddress> {
	if let Some(n) = raw.as_u64() {
		Ok(SystemAddress::new(n))
	} else {
		raw.as_str()
			.context("identity must be unsigned integer or canonical decimal string")?
			.parse()
	}
}
fn quantity(object: &Map<String, Value>, aliases: &[&str]) -> Result<Option<u64>> {
	let mut supplied: Option<Option<u64>> = None;
	for field in aliases {
		if let Some(raw) = object.get(*field) {
			let value = if raw.is_null() {
				None
			} else {
				Some(
					raw.as_u64()
						.context("quantity/price must be unsigned integer")?,
				)
			};
			if let Some(previous) = supplied {
				ensure!(
					previous == value,
					"conflicting commodity quantity/price aliases"
				);
			}
			supplied = Some(value);
		}
	}
	Ok(supplied.flatten())
}

fn private_key(key: &str) -> bool {
	let key: String = key
		.chars()
		.filter(char::is_ascii_alphanumeric)
		.flat_map(char::to_lowercase)
		.collect();
	matches!(
		key.as_str(),
		"header"
			| "headers"
			| "commander"
			| "commandername"
			| "commanderid"
			| "fid"
			| "collector"
			| "collectorid"
			| "uploaderid"
			| "credentials"
			| "credential"
			| "authorization"
			| "apikey"
			| "token"
			| "accesstoken"
			| "refreshtoken"
			| "password"
			| "sessionid"
			| "accountid"
			| "capturedat"
			| "receivedat"
			| "gatewaytimestamp"
	)
}
// Preserve unsupported market Values, removing only known private fields. Inspect
// JSON-looking strings too; do not silently retain encoded private context or
// rewrite a source string into an object. Ambiguous/malformed encoding defers.
fn public_value(value: &Value, depth: usize) -> Result<Value> {
	ensure!(depth <= 64, "market extension inspection depth exceeded");
	Ok(match value {
		Value::Object(object) => Value::Object(
			object
				.iter()
				.filter(|(k, _)| !private_key(k))
				.map(|(k, v)| Ok((k.clone(), public_value(v, depth + 1)?)))
				.collect::<Result<_>>()?,
		),
		Value::Array(array) => Value::Array(
			array
				.iter()
				.map(|v| public_value(v, depth + 1))
				.collect::<Result<_>>()?,
		),
		Value::String(text) if text.trim_start().starts_with(['{', '[']) => {
			let decoded: Value =
				serde_json::from_str(text).context("malformed encoded market extension")?;
			let public = public_value(&decoded, depth + 1)?;
			ensure!(
				public == decoded,
				"encoded private market context; defer observation"
			);
			value.clone()
		}
		_ => value.clone(),
	})
}
fn extensions(
	object: &Map<String, Value>,
	known: &[&str],
	source: Source,
) -> Result<BTreeMap<String, Value>> {
	let mut extra = Map::new();
	for (key, value) in object {
		if !known.contains(&key.as_str()) && !private_key(key) {
			extra.insert(key.clone(), public_value(value, 0)?);
		}
	}
	Ok(if extra.is_empty() {
		BTreeMap::new()
	} else {
		[(source.name().into(), Value::Object(extra))].into()
	})
}
fn commodity_values(
	items: &Value,
	name: &str,
	source: Source,
) -> Result<BTreeMap<String, CommodityValues>> {
	let mut commodities = BTreeMap::new();
	for item in items.as_array().context("market list must be array")? {
		let item = item.as_object().context("commodity must be object")?;
		let symbol = crate::symbol(
			item.get(name)
				.and_then(Value::as_str)
				.context("commodity name missing")?,
		);
		ensure!(!symbol.is_empty(), "empty normalized commodity symbol");
		let value = CommodityValues {
			stock: quantity(item, &["stock", "supply", "Stock"])?,
			demand: quantity(item, &["demand", "Demand"])?,
			buy_price: quantity(item, &["buyPrice", "BuyPrice"])?,
			sell_price: quantity(item, &["sellPrice", "SellPrice"])?,
			extensions: extensions(
				item,
				&[
					name,
					"stock",
					"supply",
					"Stock",
					"demand",
					"Demand",
					"buyPrice",
					"BuyPrice",
					"sellPrice",
					"SellPrice",
				],
				source,
			)?,
		};
		ensure!(
			commodities.insert(symbol, value).is_none(),
			"duplicate normalized commodity name"
		);
	}
	Ok(commodities)
}
fn snapshot_extensions(
	object: &Map<String, Value>,
	market_id: &str,
	list: &str,
	source: Source,
) -> Result<BTreeMap<String, Value>> {
	extensions(
		object,
		&[
			market_id,
			list,
			"timestamp",
			"event",
			"SystemAddress",
			"systemAddress",
			"StarSystem",
			"systemName",
			"SystemName",
			"StationName",
			"stationName",
			"StationType",
			"stationType",
			"CarrierDockingAccess",
			"carrierDockingAccess",
		],
		source,
	)
}
fn adapt(
	raw: &Value,
	location: SystemKey,
	digest: &str,
	source: Source,
) -> Result<Vec<CommerceObservation>> {
	// Bound input and output; raw bytes are a caller witness, never a semantic
	// reserialization mislabeled as the original file/envelope.
	encoded_bytes(raw, MARKET_MAX_SNAPSHOT_BYTES)?;
	let object = raw
		.as_object()
		.context("supported market payload must be object")?;
	let [market_id, list, name, station_name, station_type, access] = source.fields();
	let key = MarketKey {
		world: location.world,
		market_id: address(object.get(market_id).context("market identity missing")?)?,
	};
	for field in ["SystemAddress", "systemAddress"] {
		if let Some(value) = object.get(field).filter(|v| !v.is_null()) {
			ensure!(
				address(value)? == location.address,
				"source system address disagrees with original observation location"
			);
		}
	}
	let original = object
		.get("timestamp")
		.filter(|v| !v.is_null())
		.map(|v| v.as_str().context("market timestamp must be string"))
		.transpose()?;
	let observed_at = normalized_time(original)?;
	let support = |field: &str| -> Result<_> {
		let support = Fact {
			value: (),
			observed_at: observed_at.clone(),
			support: [Support {
				source: source.name().into(),
				source_schema: source.schema().into(),
				transformation: source.transformation().into(),
				artifact_sha256: None,
				record_sha256: digest.into(),
				record_digest_scope: RecordDigestScope::RawRecordBytes,
				source_path: source.path(field),
				original_timestamp: original.map(str::to_owned),
			}]
			.into(),
		};
		support.validate()?;
		Ok(support.support)
	};
	let text_fact = |field: &str| -> Result<Option<Fact<String>>> {
		object
			.get(field)
			.filter(|v| !v.is_null())
			.map(|v| {
				Ok(Fact {
					value: v
						.as_str()
						.context("market display metadata must be string")?
						.into(),
					observed_at: observed_at.clone(),
					support: support(field)?,
				})
			})
			.transpose()
	};
	let context = MarketContext {
		key,
		name: text_fact(station_name)?,
		station_type: text_fact(station_type)?,
		carrier_docking_access: text_fact(access)?,
		location: Some(Fact {
			value: location,
			observed_at: observed_at.clone(),
			support: support(
				["SystemAddress", "systemAddress", "StarSystem", "systemName"]
					.into_iter()
					.find(|f| object.get(*f).is_some_and(|v| !v.is_null()))
					.unwrap_or(""),
			)?,
		}),
	};
	context.validate()?;
	let mut result = vec![CommerceObservation::Context(context)];
	if let Some(items) = object.get(list).filter(|v| !v.is_null()) {
		let commodities = commodity_values(items, name, source)?;
		let snapshot = Fact {
			value: CommoditySnapshot {
				commodities,
				extensions: snapshot_extensions(object, market_id, list, source)?,
			},
			observed_at: observed_at.clone(),
			support: support(list)?,
		};
		snapshot.validate()?;
		result.push(CommerceObservation::Commodity(MarketObservation {
			key,
			location,
			snapshot,
		}));
	}
	encoded_bytes(&result, MARKET_MAX_SNAPSHOT_BYTES)?;
	Ok(result)
}

#[cfg(test)]
#[path = "market_adapter_tests.rs"]
mod tests;
