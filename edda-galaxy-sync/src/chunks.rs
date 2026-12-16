//! Deterministic whole-system batches for the Spansh parser.
use crate::{Progress, scope::Decision};
use anyhow::Result;
use serde_json::Value;
use std::{io, sync::Arc};

const TARGET: usize = 512 * 1024;
const MAX: usize = 1024 * 1024;
const SYSTEMS: usize = 64;

pub struct Batch {
	pub progress: Progress,
	pub input_bytes: u64,
	pub values: Arc<[Value]>,
	pub digests: Arc<[String]>,
}

type Instant = chrono::DateTime<chrono::Utc>;

/// Measures the time that the records of a dump cover.
#[derive(Default)]
pub struct Observations {
	ceiling: Option<Instant>,
	month_window: Option<(Instant, Instant)>,
}

impl Observations {
	/// Measure coverage bounds for a published artifact. A record cannot have
	/// been observed after publication, so later timestamps are upstream errors
	/// and are ignored rather than hiding a short data window.
	pub fn of(artifact: &crate::Artifact, progress: &mut Progress) -> Self {
		let mut observations = Self {
			ceiling: Some(artifact.coverage_end),
			month_window: None,
		};
		if artifact.kind == "month" {
			let nominal = crate::spansh_chain::cutoff(artifact.coverage_end);
			observations.month_window =
				crate::spansh_chain::window_start("month", nominal).map(|start| (start, nominal));
			if progress.ordinal == 0 {
				progress.month_observations =
					Some(crate::spansh_chain::MonthObservations::default());
			}
		}
		observations
	}
	pub fn note(&self, progress: &mut Progress, n: u64, value: &Value) {
		progress.observation_scan_start.get_or_insert(n);
		let newest = crate::spansh_chain::newest_observation(value, self.ceiling);
		progress.observed_data_cutoff = progress.observed_data_cutoff.max(newest);
		if let Some((month, observed)) = progress.month_observations.as_mut().zip(newest)
			&& self
				.month_window
				.is_some_and(|(start, end)| (start..=end).contains(&observed))
		{
			month.start = Some(month.start.map_or(observed, |start| start.min(observed)));
		}
	}
}

pub struct Chunks {
	progress: Progress,
	input_bytes: u64,
	pending: Vec<Value>,
	digests: Vec<String>,
	bytes: usize,
	observations: Observations,
}

impl Chunks {
	pub fn new(progress: Progress) -> Self {
		Self {
			progress,
			input_bytes: 0,
			pending: Vec::new(),
			digests: Vec::new(),
			bytes: 2,
			observations: Observations::default(),
		}
	}
	/// See [`Observations::of`].
	pub fn measure(&mut self, artifact: &crate::Artifact) {
		self.observations = Observations::of(artifact, &mut self.progress);
	}
	pub fn accept(
		&mut self,
		n: u64,
		decision: Decision,
		value: Value,
		digest: String,
		input_bytes: u64,
		emit: &mut impl FnMut(Batch) -> Result<()>,
	) -> Result<()> {
		if n <= self.progress.ordinal {
			return Ok(());
		}
		let bytes = if decision == Decision::Selected {
			serialized_size(&value)? + 1
		} else {
			0
		};
		if !self.pending.is_empty() && self.bytes + bytes > MAX {
			self.flush(emit)?;
		}
		self.observations.note(&mut self.progress, n, &value);
		match decision {
			Decision::Selected => {
				self.pending.push(value);
				self.digests.push(digest);
				self.bytes += bytes;
				self.progress.selected += 1;
			}
			Decision::Outside => self.progress.outside += 1,
			Decision::Deferred => self.progress.deferred += 1,
		}
		self.progress.ordinal = n;
		self.input_bytes = input_bytes;
		// Absolute scan boundaries also bound long stretches of excluded records.
		if self.bytes >= TARGET || self.pending.len() == SYSTEMS || n.is_multiple_of(1000) {
			self.flush(emit)?;
		}
		Ok(())
	}
	pub fn flush(&mut self, emit: &mut impl FnMut(Batch) -> Result<()>) -> Result<()> {
		self.bytes = 2;
		emit(Batch {
			progress: self.progress.clone(),
			input_bytes: self.input_bytes,
			values: std::mem::take(&mut self.pending).into(),
			digests: std::mem::take(&mut self.digests).into(),
		})
	}
}

// Source objects may contain whitespace and escapes, and serde_json can
// expand numbers such as 1e9 to 1e+9. Count the exact compact form to preserve
// the existing chunk boundaries without allocating a second byte buffer.
pub(super) fn serialized_size(value: &Value) -> Result<usize> {
	#[derive(Default)]
	struct ByteCount(usize);
	impl io::Write for ByteCount {
		fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
			self.0 += bytes.len();
			Ok(bytes.len())
		}
		fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
			self.0 += bytes.len();
			Ok(())
		}
		fn flush(&mut self) -> io::Result<()> {
			Ok(())
		}
	}
	let mut bytes = ByteCount::default();
	serde_json::to_writer(&mut bytes, value)?;
	Ok(bytes.0)
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn published(kind: &str, at: &str) -> Result<crate::Artifact> {
		Ok(crate::Artifact {
			url: format!("https://example.invalid/{kind}"),
			bytes: 1,
			sha256: None,
			etag: "\"fixture\"".into(),
			encoding: "raw".into(),
			kind: kind.into(),
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: at.parse()?,
		})
	}

	#[test]
	fn timestamps_after_publication_do_not_hide_a_short_window() -> Result<()> {
		let mut chunks = Chunks::new(Progress::default());
		chunks.measure(&published("day", "2026-12-12T22:30:00Z")?);
		let records = [
			json!({"date":"2026-12-11T21:58:00Z"}),
			// One field is an upstream outlier; the record's valid field still counts.
			json!({"date":"2198-01-01T00:00:00Z","stations":[{"updateTime":"2026-12-11 21:59:00"}]}),
			json!({"updateTime":"2198-06-01 00:00:00"}),
		];
		for (n, record) in (1..).zip(records) {
			chunks.accept(n, Decision::Outside, record, String::new(), 10, &mut |_| {
				Ok(())
			})?;
		}
		assert_eq!(
			chunks.progress.observed_data_cutoff,
			Some("2026-12-11T21:59:00Z".parse()?)
		);
		// Without a published artifact, the newest parsed time is kept as is.
		let mut unpublished = Chunks::new(Progress::default());
		unpublished.accept(
			1,
			Decision::Outside,
			json!({"date":"2198-01-01T00:00:00Z"}),
			String::new(),
			10,
			&mut |_| Ok(()),
		)?;
		assert_eq!(
			unpublished.progress.observed_data_cutoff,
			Some("2198-01-01T00:00:00Z".parse()?)
		);
		Ok(())
	}

	#[test]
	fn measured_month_start_survives_a_checkpoint() -> Result<()> {
		let month = published("month", "2026-12-12T04:39:29Z")?;
		let oldest = "2026-11-18T01:00:00Z";
		let mut first = Chunks::new(Progress::default());
		first.measure(&month);
		first.accept(
			1,
			Decision::Outside,
			json!({"date":oldest}),
			String::new(),
			10,
			&mut |_| Ok(()),
		)?;
		let progress = serde_json::from_value(serde_json::to_value(first.progress)?)?;

		let mut resumed = Chunks::new(progress);
		resumed.measure(&month);
		for (n, date) in [(2, "2025-01-01T00:00:00Z"), (3, "2026-12-11T21:59:00Z")] {
			resumed.accept(
				n,
				Decision::Outside,
				json!({"date":date}),
				String::new(),
				10,
				&mut |_| Ok(()),
			)?;
		}
		assert_eq!(
			resumed.progress.month_observations.unwrap().start,
			Some(oldest.parse()?)
		);
		assert_eq!(resumed.progress.observation_scan_start, Some(1));
		Ok(())
	}

	#[test]
	fn deterministic_boundaries_and_outside_flush() -> Result<()> {
		fn run(start: u64) -> Result<Vec<(u64, usize)>> {
			let mut c = Chunks::new(Progress {
				ordinal: start,
				..Progress::default()
			});
			let mut batches = Vec::new();
			let mut emit = |batch: Batch| {
				assert_eq!(batch.progress.ordinal, batch.input_bytes);
				batches.push((batch.progress.ordinal, batch.values.len()));
				Ok(())
			};
			for n in start + 1..=1100 {
				let decision = if (70..=1000).contains(&n) {
					Decision::Outside
				} else {
					Decision::Selected
				};
				c.accept(n, decision, json!({"id":n}), String::new(), n, &mut emit)?;
			}
			c.flush(&mut emit)?;
			Ok(batches)
		}
		let all = run(0)?;
		assert_eq!(all[..2], [(64, 64), (1000, 5)]);
		assert_eq!(run(64)?, all[1..]);
		let mut c = Chunks::new(Progress::default());
		let mut sizes = Vec::new();
		let mut emit = |batch: Batch| {
			sizes.push((batch.values.len(), batch.input_bytes));
			Ok(())
		};
		for n in 1..=4 {
			c.accept(
				n,
				Decision::Selected,
				json!({"id":n,"raw":"x".repeat(if n == 3 { MAX + 1 } else { 300_000 })}),
				String::new(),
				n,
				&mut emit,
			)?;
		}
		c.flush(&mut emit)?;
		assert_eq!(sizes, [(2, 2), (1, 3), (1, 4)]);
		Ok(())
	}
}
