//! The checkpoint of one build, stored in the scratch directory.
use super::{format::Format, nodes::NodeCounts, options::check_name, stop::Stop};
use crate::database::tiles as stored;
use anyhow::{Result, ensure};
use chrono::NaiveDate;
use edd_eddn::storage::load;
use edd_galaxy::explorer::{AgeEdges, Manifest, ScanStats, TileCounts, YRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

pub(super) const STATE: &str = "state.json";
pub(super) const STATE_VERSION: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
	Scan,
	Dedupe,
	Summarize,
	Partitions,
	Top,
	Publish,
	Prune,
	Done,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct PartitionState {
	/// Checkpointed length of the spatial partition, before and after sorting.
	#[serde(default)]
	pub(super) raw_bytes: u64,
	/// Systems after duplicate removal, set by the summarize phase.
	#[serde(default)]
	pub(super) systems: Option<u64>,
	#[serde(default)]
	pub(super) populated: u64,
	#[serde(default)]
	pub(super) population_unknown: u64,
	#[serde(default)]
	pub(super) unscanned: u64,
	#[serde(default)]
	pub(super) summary_digest: [u8; 32],
	pub(super) tile_digest: [u8; 32],
	/// Length of the level-5 summary file.
	#[serde(default)]
	pub(super) summary_bytes: u64,
	#[serde(default)]
	pub(super) min_y: Option<f32>,
	#[serde(default)]
	pub(super) max_y: Option<f32>,
	/// Every tile of this partition's subtree is committed.
	#[serde(default)]
	pub(super) written: bool,
	#[serde(default)]
	pub(super) tiles: TileCounts,
	#[serde(default)]
	pub(super) payload_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct State {
	pub(super) codec: Format,
	pub(super) raw: BTreeMap<u16, u64>,
	pub(super) next_bucket: u16,
	pub(super) duplicates: u64,
	pub(super) without_coordinates: u64,
	pub(super) version: u32,
	pub(super) generation: i64,
	pub(super) started_at: String,
	pub(super) midnight: NaiveDate,
	pub(super) leaf_cap: usize,
	pub(super) block_size: u64,
	pub(super) end_block: u64,
	pub(super) next_block: u64,
	pub(super) phase: Phase,
	pub(super) rows: u64,
	pub(super) outside: u64,
	pub(super) invalid_keys: u64,
	pub(super) scan_seconds: f64,
	/// Blocks per range, if a slow disk brought them below what was asked for.
	#[serde(default)]
	pub(super) range_blocks: Option<u64>,
	pub(super) partitions: BTreeMap<u16, PartitionState>,
	#[serde(default)]
	pub(super) top_tiles: TileCounts,
	pub(super) top_digest: [u8; 32],
	#[serde(default)]
	pub(super) top_payload_bytes: u64,
	#[serde(default)]
	pub(super) completed_at: Option<String>,
}

impl State {
	pub(super) fn stored(&self) -> stored::Generation {
		stored::Generation {
			number: self.generation,
			format: self.codec.number,
			started_at: self.started_at.clone(),
			midnight: self.midnight,
		}
	}

	pub(super) fn tiles(&self) -> TileCounts {
		self.partitions
			.values()
			.fold(self.top_tiles, |total, p| TileCounts {
				aggregate: total.aggregate + p.tiles.aggregate,
				leaf: total.leaf + p.tiles.leaf,
			})
	}

	pub(super) fn payload_bytes(&self) -> u64 {
		self.top_payload_bytes
			+ self
				.partitions
				.values()
				.map(|p| p.payload_bytes)
				.sum::<u64>()
	}

	pub(super) fn systems(&self) -> u64 {
		self.partitions.values().filter_map(|p| p.systems).sum()
	}

	pub(super) fn manifest(&self) -> Result<Manifest> {
		let mut manifest = Manifest::new(&AgeEdges::new(self.midnight)?);
		manifest.leaf_cap = u32::try_from(self.leaf_cap)?;
		manifest.systems = self.systems().to_string();
		manifest.without_coordinates = self.without_coordinates.to_string();
		manifest.outside = self.outside.to_string();
		let min = self
			.partitions
			.values()
			.filter_map(|p| p.min_y)
			.reduce(f32::min);
		let max = self
			.partitions
			.values()
			.filter_map(|p| p.max_y)
			.reduce(f32::max);
		manifest.y = YRange {
			min: min.map_or(0., f64::from),
			max: max.map_or(0., f64::from),
		};
		manifest.tiles = self.tiles();
		manifest.payload_bytes = self.payload_bytes().to_string();
		manifest.scan = ScanStats {
			rows: self.rows.to_string(),
			duplicates: self.duplicates.to_string(),
			invalid_keys: self.invalid_keys.to_string(),
			blocks: self.end_block.to_string(),
		};
		Ok(manifest)
	}

	/// How far this phase is, from 0 to 1, if it can be counted.
	#[expect(clippy::cast_precision_loss, reason = "approximate progress")]
	pub(super) fn part(&self) -> Option<f64> {
		let (done, all) = match self.phase {
			Phase::Scan => (self.next_block, self.end_block),
			Phase::Dedupe => (u64::from(self.next_bucket), 256),
			Phase::Summarize => (
				self.partitions
					.values()
					.filter(|p| p.systems.is_some())
					.count() as u64,
				self.partitions.len() as u64,
			),
			Phase::Partitions => (
				self.partitions.values().filter(|p| p.written).count() as u64,
				NodeCounts::new(self).roots(self.leaf_cap).len() as u64,
			),
			Phase::Top | Phase::Publish | Phase::Prune | Phase::Done => return None,
		};
		(all > 0).then(|| (done as f64 / all as f64).min(1.))
	}

	pub(super) fn unscanned(&self) -> u64 {
		self.partitions.values().map(|p| p.unscanned).sum()
	}

	/// The manifest as the generation's row gets it.
	pub(super) fn stored_manifest(&self) -> Result<Value> {
		self.codec
			.manifest(self.manifest()?, self.unscanned(), self.midnight)
	}

	pub(super) fn report(&self) -> Value {
		#[expect(clippy::cast_precision_loss, reason = "approximate progress")]
		let percent = if self.end_block == 0 {
			100.
		} else {
			100. * self.next_block as f64 / self.end_block as f64
		};
		let count =
			|f: fn(&PartitionState) -> bool| self.partitions.values().filter(|p| f(p)).count();
		let mut report = json!({
			"format": self.codec.number, "without_coordinates": self.without_coordinates, "duplicates": self.duplicates,
			"generation": self.generation.to_string(), "phase": self.phase,
			"started_at": self.started_at,
			"completed_at": self.completed_at, "midnight": self.midnight,
			"next_block": self.next_block, "end_block": self.end_block, "scan_percent": percent,
			"heap_bytes": self.end_block * self.block_size, "rows": self.rows, "outside": self.outside,
			"invalid_keys": self.invalid_keys, "scan_seconds": self.scan_seconds,
			"partitions": self.partitions.len(), "partitions_deduped": count(|p| p.systems.is_some()),
			"partitions_written": count(|p| p.written), "systems": self.systems(),
			"tiles": self.tiles(), "payload_bytes": self.payload_bytes(),
		});
		if let Some(check) = self.codec.unscanned_check() {
			report["unscanned_check"] = json!(check_name(check));
			// Counted with the systems, in the summarize phase.
			if self.phase > Phase::Summarize {
				let (unscanned, systems) = (self.unscanned(), self.systems());
				report["unscanned"] = json!(unscanned);
				report["unscanned_percent"] = json!(share(unscanned, systems));
				report["unscanned_warning"] = json!(unscanned_warning(unscanned, systems));
			}
		}
		report
	}
}

#[expect(clippy::cast_precision_loss, reason = "a share to read")]
fn share(part: u64, whole: u64) -> Option<f64> {
	(whole > 0).then(|| 100. * part as f64 / whole as f64)
}

/// What is wrong with a count that no real galaxy has.
fn unscanned_warning(unscanned: u64, systems: u64) -> Option<&'static str> {
	match unscanned {
		_ if systems == 0 => None,
		0 => Some(
			"No system is without a scan. Check that body counts and bodies are complete before you publish.",
		),
		n if n == systems => Some(
			"Every system is without a scan. Check that body counts and bodies were imported before you publish.",
		),
		_ => None,
	}
}

// Serialize once. Writing each JSON token separately is expensive for thousands of partitions.
pub(super) fn save_state(scratch: &Path, state: &State) -> Result<()> {
	edd_eddn::storage::atomic_raw(&scratch.join(STATE), &serde_json::to_vec(state)?)
}

/// The checkpoint at `path`, whatever its version.
pub(super) fn stored_state(path: &Path) -> Result<Option<Value>> {
	path.try_exists()?.then(|| load(path)).transpose()
}

pub(super) fn current_state(stored: Value) -> Result<State> {
	ensure!(
		stored["version"] == json!(STATE_VERSION),
		Stop::unusable(format!(
			"scratch checkpoint version {} is not {STATE_VERSION}; pass --restart",
			stored["version"]
		))
	);
	let state: State = serde_json::from_value(stored)?;
	ensure!(
		state.codec.is_current()?,
		Stop::unusable("scratch height edges changed")
	);
	Ok(state)
}
