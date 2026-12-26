//! Private immutable market observations, independent of the public catalog.
use crate::construction_haul::{MarketEvidence, shortlist};
use anyhow::{Context, Result, ensure};
use edd_journal_protocol::{CompanionSnapshot, MAX_BATCH_BYTES};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	collections::BTreeMap,
	fs::{self, File, OpenOptions},
	io::{Read, Write},
	path::{Path, PathBuf},
};

const MAX_COUNT: usize = 4096;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) fn valid_id(id: &str) -> bool {
	id.len() == 64
		&& id
			.bytes()
			.all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(crate) fn canonical_market_id(id: &str) -> bool {
	id.parse::<u64>().is_ok_and(|v| v.to_string() == id)
}

/// Listing order: newest reported game timestamp first, ties by snapshot ID.
fn listing_order(a: &Value, b: &Value) -> std::cmp::Ordering {
	b["observed_at"]
		.as_str()
		.cmp(&a["observed_at"].as_str())
		.then_with(|| a["snapshot_id"].as_str().cmp(&b["snapshot_id"].as_str()))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Query {
	pub market_id: Option<String>,
	pub offset: Option<usize>,
	pub limit: Option<usize>,
}

pub(crate) struct History {
	root: PathBuf,
	entries: BTreeMap<String, Value>,
	bytes: u64,
}

fn summary(value: &Value) -> Result<Option<Value>> {
	let snapshot: CompanionSnapshot = serde_json::from_value(value["snapshot"].clone())?;
	ensure!(snapshot.valid(), "invalid archived snapshot");
	if snapshot.name != "Market.json" {
		return Ok(None);
	}
	let data: Value = serde_json::from_str(&snapshot.content)?;
	let market_id = data
		.get("MarketID")
		.and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
	let Some(market_id) = market_id else {
		return Ok(None);
	};
	let label = |key: &str| {
		data.get(key)
			.and_then(Value::as_str)
			.map(|s| s.chars().take(200).collect::<String>())
	};
	Ok(Some(
		json!({"snapshot_id":snapshot.sha256,"market_id":market_id.to_string(),"station_name":label("StationName"),"star_system":label("StarSystem"),"observed_at":label("timestamp"),"captured_at_unix":snapshot.captured_at_unix,"received_at_unix":value["received_at_unix"],"commodity_rows":data.get("Items").and_then(Value::as_array).map(Vec::len)}),
	))
}

fn sync_directory(path: &Path) -> Result<()> {
	#[cfg(unix)]
	{
		File::open(path)?.sync_all()?;
	}
	Ok(())
}

pub(crate) fn load(path: &Path) -> Result<Value> {
	let meta = fs::symlink_metadata(path)?;
	ensure!(
		meta.is_file() && meta.len() <= MAX_BATCH_BYTES as u64,
		"invalid archived file"
	);
	let mut bytes = Vec::new();
	File::open(path)?
		.take(MAX_BATCH_BYTES as u64 + 1)
		.read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() <= MAX_BATCH_BYTES,
		"archived file grew beyond bound"
	);
	Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) fn load_candidate(root: &Path, id: &str) -> Result<Value> {
	ensure!(valid_id(id), "invalid snapshot id");
	let mut value = load(&root.join(format!("{id}.json")))?;
	let snapshot: CompanionSnapshot = serde_json::from_value(value["snapshot"].take())?;
	ensure!(
		snapshot.name == "Market.json" && snapshot.sha256 == id && snapshot.valid(),
		"market snapshot identity mismatch"
	);
	Ok(serde_json::from_str(&snapshot.content)?)
}

impl History {
	pub(crate) fn open(root: PathBuf) -> Result<Self> {
		fs::create_dir_all(&root)?;
		if let Some(parent) = root.parent() {
			sync_directory(parent)?;
		}
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
		}
		let mut history = Self {
			root,
			entries: BTreeMap::new(),
			bytes: 0,
		};
		for (index, entry) in fs::read_dir(&history.root)?.enumerate() {
			ensure!(
				index < MAX_COUNT + 1,
				"market snapshot directory capacity exceeded"
			);
			let path = entry?.path();
			if path.file_name().and_then(|s| s.to_str()) == Some(".incoming") {
				continue;
			}
			let id = path
				.file_stem()
				.and_then(|s| s.to_str())
				.context("invalid market snapshot filename")?;
			ensure!(
				path.extension().is_some_and(|s| s == "json") && valid_id(id),
				"invalid market snapshot filename"
			);
			let value = load(&path)?;
			let metadata = summary(&value)?.context("market snapshot missing identity")?;
			ensure!(
				metadata["snapshot_id"] == id,
				"market snapshot identity mismatch"
			);
			history.bytes += fs::metadata(&path)?.len();
			history.entries.insert(id.into(), metadata);
		}
		ensure!(
			history.entries.len() <= MAX_COUNT && history.bytes <= MAX_BYTES,
			"market snapshot quota exceeded"
		);
		Ok(history)
	}

	pub(crate) fn capture(&mut self, source: &Value) -> Result<()> {
		let Some(metadata) = summary(source)? else {
			return Ok(());
		};
		let id = metadata["snapshot_id"]
			.as_str()
			.context("missing market snapshot identity")?
			.to_owned();
		if self.entries.contains_key(&id) {
			sync_directory(&self.root)?;
			return Ok(());
		}
		let mut value = source.clone();
		value["retention"] = json!("immutable_market_snapshot");
		let bytes = serde_json::to_vec(&value)?;
		ensure!(
			self.entries.len() < MAX_COUNT && self.bytes + bytes.len() as u64 <= MAX_BYTES,
			"market snapshot quota reached; pending observation must be retained"
		);
		let path = self.root.join(format!("{id}.json"));
		// A previous uncertain publication may exist without an in-memory entry.
		if path.exists() {
			let old = load(&path)?;
			let retained = summary(&old)?.context("invalid retained market snapshot")?;
			ensure!(retained["snapshot_id"] == id, "market snapshot conflict");
			self.bytes += fs::metadata(&path)?.len();
			self.entries.insert(id, retained);
			sync_directory(&self.root)?;
			return Ok(());
		}
		let temp = self.root.join(".incoming");
		let mut options = OpenOptions::new();
		options.write(true).create(true).truncate(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
		}
		let mut file = options.open(&temp)?;
		file.write_all(&bytes)?;
		file.sync_all()?;
		edd_files::publish_new(&temp, &path)?;
		sync_directory(&self.root)?;
		self.bytes += bytes.len() as u64;
		self.entries.insert(id, metadata);
		Ok(())
	}

	pub(crate) fn list(&self, query: &Query) -> Result<Value> {
		let limit = query.limit.unwrap_or(25);
		let offset = query.offset.unwrap_or(0);
		ensure!((1..=100).contains(&limit), "limit must be 1..100");
		if let Some(id) = &query.market_id {
			ensure!(
				canonical_market_id(id),
				"market_id must be a canonical decimal string"
			);
		}
		let mut rows: Vec<_> = self
			.entries
			.values()
			.filter(|v| {
				query
					.market_id
					.as_ref()
					.is_none_or(|id| v["market_id"].as_str() == Some(id))
			})
			.cloned()
			.collect();
		rows.sort_by(listing_order);
		let total = rows.len();
		let rows: Vec<_> = rows.into_iter().skip(offset).take(limit).collect();
		Ok(
			json!({"snapshots":rows,"total":total,"offset":offset,"has_more":offset.saturating_add(rows.len()) < total,"retention":"immutable_market_snapshots","max_snapshots":MAX_COUNT,"max_bytes":MAX_BYTES,"caveat":"Only observed market files are retained. Original game timestamps, market IDs and station/system labels describe each observation; receipt time does not establish freshness."}),
		)
	}

	pub(crate) fn haul_candidates(&self) -> (PathBuf, Vec<MarketEvidence>, bool) {
		let observations = self
			.entries
			.values()
			.filter_map(|value| MarketEvidence::deserialize(value).ok())
			.collect();
		let (markets, truncated) = shortlist(observations);
		(self.root.clone(), markets, truncated)
	}

	/// Listing metadata of one retained snapshot.
	pub(crate) fn entry(&self, id: &str) -> Option<&Value> {
		self.entries.get(id)
	}

	/// Retained snapshots of one market in listing order.
	pub(crate) fn ordered(&self, market_id: &str) -> Vec<&Value> {
		let mut rows: Vec<_> = self
			.entries
			.values()
			.filter(|v| v["market_id"].as_str() == Some(market_id))
			.collect();
		rows.sort_by(|a, b| listing_order(a, b));
		rows
	}

	/// The parsed Market.json content of one retained snapshot.
	pub(crate) fn content(&self, id: &str) -> Result<Value> {
		ensure!(self.entries.contains_key(id), "unknown snapshot id");
		load_candidate(&self.root, id)
	}

	pub(crate) fn read(&self, id: &str) -> Result<Option<Value>> {
		ensure!(valid_id(id), "invalid snapshot id");
		if !self.entries.contains_key(id) {
			return Ok(None);
		}
		Ok(Some(load(&self.root.join(format!("{id}.json")))?))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use sha2::{Digest, Sha256};
	fn observation(market_id: u64, timestamp: &str, price: u64) -> Value {
		let content = json!({"MarketID":market_id,"StationName":format!("Station {market_id}"),"StarSystem":"Example","timestamp":timestamp,"Items":[{"Name":"platinum","SellPrice":price}]}).to_string();
		let snapshot = CompanionSnapshot {
			schema_version: 1,
			collector_id: "fixture".into(),
			name: "Market.json".into(),
			captured_at_unix: 100,
			sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
			content,
		};
		json!({"snapshot":snapshot,"received_at_unix":200})
	}
	#[test]
	fn haul_candidates_drop_invalid_market_ids_before_ranking() {
		let mut history = History {
			root: PathBuf::new(),
			entries: BTreeMap::new(),
			bytes: 0,
		};
		for (id, snapshot) in [
			("not-a-number", "invalid"),
			("01", "leading-zero"),
			("18446744073709551616", "overflow"),
			("18446744073709551615", "valid"),
		] {
			history.entries.insert(
				snapshot.into(),
				json!({
					"market_id": id, "snapshot_id": snapshot, "observed_at": "2026-10-31T22:00:00Z"
				}),
			);
		}
		let (_, markets, truncated) = history.haul_candidates();
		assert!(!truncated);
		assert_eq!(markets.len(), 1);
		assert_eq!(markets[0].snapshot_id, "valid");
	}

	#[test]
	fn stations_versions_deduplication_paging_and_restart_preserve_exact_observations() {
		let root =
			std::env::temp_dir().join(format!("edd-market-history-{}", uuid::Uuid::new_v4()));
		let a = observation(u64::MAX, "2026-10-31T22:00:00Z", 10);
		let b = observation(2, "2026-10-31T22:01:00Z", 20);
		let a2 = observation(u64::MAX, "2026-10-31T22:02:00Z", 30);
		let mut history = History::open(root.clone()).unwrap();
		for value in [&a, &b, &a2, &a] {
			history.capture(value).unwrap();
		}
		let query = Query {
			market_id: Some(u64::MAX.to_string()),
			offset: None,
			limit: Some(1),
		};
		let page = history.list(&query).unwrap();
		assert_eq!(page["total"], 2);
		assert_eq!(page["has_more"], true);
		assert_eq!(page["snapshots"][0]["observed_at"], "2026-10-31T22:02:00Z");
		let id = a["snapshot"]["sha256"].as_str().unwrap();
		let original = fs::read(root.join(format!("{id}.json"))).unwrap();
		let mut retry = a.clone();
		retry["received_at_unix"] = json!(999);
		history.capture(&retry).unwrap();
		assert_eq!(fs::read(root.join(format!("{id}.json"))).unwrap(), original);
		drop(history);
		let mut history = History::open(root.clone()).unwrap();
		assert_eq!(history.list(&Query::default()).unwrap()["total"], 3);
		assert_eq!(
			history.read(id).unwrap().unwrap()["snapshot"],
			a["snapshot"]
		);
		assert!(history.read("../secret").is_err());
		history.bytes = MAX_BYTES;
		assert!(
			history
				.capture(&observation(3, "2026-10-31T22:03:00Z", 40))
				.is_err()
		);
		assert_eq!(history.entries.len(), 3);
		fs::remove_dir_all(root).unwrap();
	}
}
