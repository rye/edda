//! What the server's storage did in one window, from `pg_stat_io` and
//! `pg_stat_checkpointer`.
//!
//! These counters cover the whole server, and a backend adds its own only when
//! its transaction ends. They give context for a window; they must not be used
//! to attribute reads or writes to a statement that is still running.
use anyhow::Result;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, Row};

const COUNTS: [&str; 6] = [
	"relation_writes",
	"relation_extends",
	"relation_fsyncs",
	"wal_writes",
	"wal_fsyncs",
	"checkpoints",
];
const TIMES: [&str; 7] = [
	"relation_write_ms",
	"relation_extend_ms",
	"relation_fsync_ms",
	"wal_write_ms",
	"wal_fsync_ms",
	"checkpoint_write_ms",
	"checkpoint_sync_ms",
];

/// Which times the server measures. Unmeasured ones read as zero.
#[derive(Clone, Copy)]
pub(super) struct Timed {
	pub(super) relation: bool,
	pub(super) wal: bool,
}

/// Cumulative counters, or their change within a window. `None` when the
/// server does not report one, or it was reset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Storage {
	counts: [Option<i64>; COUNTS.len()],
	times: [Option<f64>; TIMES.len()],
}

impl Storage {
	pub(super) async fn read(db: &mut PgConnection, timed: Timed) -> Result<Self> {
		let row = sqlx::query(include_str!("storage.sql"))
			.fetch_one(db)
			.await?;
		let mut storage = Self::default();
		for (slot, name) in storage.counts.iter_mut().zip(COUNTS) {
			*slot = row.try_get(name)?;
		}
		for (slot, name) in storage.times.iter_mut().zip(TIMES) {
			let measured = match name.split_once('_') {
				Some(("relation", _)) => timed.relation,
				Some(("wal", _)) => timed.wal,
				// Checkpoint phases are always timed.
				_ => true,
			};
			if measured {
				*slot = row.try_get(name)?;
			}
		}
		Ok(storage)
	}

	pub(super) fn since(&self, earlier: &Self) -> Self {
		Self {
			counts: std::array::from_fn(|index| {
				let delta = self.counts[index]?.checked_sub(earlier.counts[index]?)?;
				(delta >= 0).then_some(delta)
			}),
			times: std::array::from_fn(|index| {
				let delta = self.times[index]? - earlier.times[index]?;
				(delta >= 0.).then_some(delta)
			}),
		}
	}

	/// Column names and values of the stored window row.
	pub(super) fn columns(&self) -> Map<String, Value> {
		let counts = COUNTS
			.into_iter()
			.zip(self.counts.map(|value| json!(value)));
		let times = TIMES.into_iter().zip(self.times.map(|value| json!(value)));
		counts
			.chain(times)
			.map(|(name, value)| (name.to_owned(), value))
			.collect()
	}

	pub(super) fn count(&self, name: &str) -> Option<i64> {
		self.counts[COUNTS.iter().position(|known| *known == name)?]
	}

	pub(super) fn time(&self, name: &str) -> Option<f64> {
		self.times[TIMES.iter().position(|known| *known == name)?]
	}
}

#[cfg(test)]
impl Storage {
	pub(super) fn with(mut self, name: &str, value: i32) -> Self {
		if let Some(index) = COUNTS.iter().position(|known| *known == name) {
			self.counts[index] = Some(i64::from(value));
		} else {
			let index = TIMES.iter().position(|known| *known == name).unwrap();
			self.times[index] = Some(f64::from(value));
		}
		self
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn deltas_skip_resets_and_unreported_counters() {
		let earlier = Storage::default()
			.with("wal_writes", 10)
			.with("checkpoints", 5)
			.with("wal_write_ms", 4);
		let later = Storage::default()
			.with("wal_writes", 12)
			.with("checkpoints", 1)
			.with("relation_writes", 7)
			.with("wal_write_ms", 9);
		let delta = later.since(&earlier);
		assert_eq!(delta.count("wal_writes"), Some(2));
		assert_eq!(delta.count("checkpoints"), None);
		assert_eq!(delta.count("relation_writes"), None);
		assert_eq!(delta.time("wal_write_ms"), Some(5.));
		assert_eq!(delta.columns().len(), COUNTS.len() + TIMES.len());
		assert_eq!(delta.columns()["checkpoints"], Value::Null);
	}
}
