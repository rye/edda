//! Deterministic whole-system batches and commit-before-checkpoint ordering.
use crate::{Progress, scope::Decision};
use anyhow::Result;
use serde_json::Value;

const TARGET: usize = 512 * 1024;
const MAX: usize = 1024 * 1024;
const SYSTEMS: usize = 64;

pub struct Chunks {
	pub progress: Progress,
	pending: Vec<Value>,
	bytes: usize,
}
impl Chunks {
	pub fn new(progress: Progress) -> Self {
		Self {
			progress,
			pending: Vec::new(),
			bytes: 2,
		}
	}
	pub fn accept(
		&mut self,
		n: u64,
		decision: Decision,
		value: Value,
		commit: &mut impl FnMut(&[Value]) -> Result<u64>,
		checkpoint: &mut impl FnMut(&Progress) -> Result<()>,
	) -> Result<()> {
		if n <= self.progress.ordinal {
			return Ok(());
		}
		let bytes = if decision == Decision::Selected {
			serde_json::to_vec(&value)?.len() + 1
		} else {
			0
		};
		if !self.pending.is_empty() && self.bytes + bytes > MAX {
			self.flush(commit, checkpoint)?;
		}
		match decision {
			Decision::Selected => {
				self.pending.push(value);
				self.bytes += bytes;
				self.progress.selected += 1;
			}
			Decision::Outside => self.progress.outside += 1,
			Decision::Deferred => self.progress.deferred += 1,
		}
		self.progress.ordinal = n;
		// Absolute scan boundaries also bound long stretches of excluded records.
		if self.bytes >= TARGET || self.pending.len() == SYSTEMS || n.is_multiple_of(1000) {
			self.flush(commit, checkpoint)?;
		}
		Ok(())
	}
	pub fn flush(
		&mut self,
		commit: &mut impl FnMut(&[Value]) -> Result<u64>,
		checkpoint: &mut impl FnMut(&Progress) -> Result<()>,
	) -> Result<()> {
		if !self.pending.is_empty() {
			self.progress.skipped_future_patches += commit(&self.pending)?;
		}
		checkpoint(&self.progress)?;
		self.pending.clear();
		self.bytes = 2;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	#[test]
	fn crash_pending_and_commit_before_checkpoint() -> Result<()> {
		let mut c = Chunks::new(Progress::default());
		let mut saved = 0;
		let mut save = |p: &Progress| {
			saved = p.ordinal;
			Ok(())
		};
		let mut fail = |_: &[Value]| anyhow::bail!("crash before commit");
		c.accept(
			1,
			Decision::Selected,
			json!({"bodies":[1]}),
			&mut fail,
			&mut save,
		)?;
		c.accept(999, Decision::Outside, json!({}), &mut fail, &mut save)?;
		assert!(
			c.accept(1000, Decision::Outside, json!({}), &mut fail, &mut save)
				.is_err()
		);
		assert_eq!(saved, 0);
		// No durable progress covers that pending selected system.
		let mut replay = Chunks::new(Progress::default());
		let mut rows = Vec::new();
		replay.accept(
			1,
			Decision::Selected,
			json!({"bodies":[1]}),
			&mut |v| {
				rows.extend_from_slice(v);
				Ok(0)
			},
			&mut |_| Ok(()),
		)?;
		replay
			.flush(
				&mut |v| {
					rows.extend_from_slice(v);
					Ok(2)
				},
				&mut |p| {
					assert_eq!(p.skipped_future_patches, 2);
					anyhow::bail!("crash after commit")
				},
			)
			.unwrap_err();
		assert_eq!(rows.len(), 1);
		assert_eq!(rows[0]["bodies"][0], 1);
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
			let size = std::cell::Cell::new(0);
			for n in start + 1..=1100 {
				let decision = if !(70..=1000).contains(&n) {
					Decision::Selected
				} else {
					Decision::Outside
				};
				c.accept(
					n,
					decision,
					json!({"id":n}),
					&mut |v| {
						size.set(v.len());
						Ok(0)
					},
					&mut |p| {
						batches.push((p.ordinal, size.replace(0)));
						Ok(())
					},
				)?;
			}
			c.flush(
				&mut |v| {
					size.set(v.len());
					Ok(0)
				},
				&mut |p| {
					batches.push((p.ordinal, size.replace(0)));
					Ok(())
				},
			)?;
			Ok(batches)
		}
		let all = run(0)?;
		assert_eq!(all[..2], [(64, 64), (1000, 5)]);
		assert_eq!(run(64)?, all[1..]);
		let mut c = Chunks::new(Progress::default());
		let sizes = std::cell::RefCell::new(Vec::new());
		for n in 1..=4 {
			c.accept(
				n,
				Decision::Selected,
				json!({"id":n,"raw":"x".repeat(if n == 3 { MAX + 1 } else { 300000 })}),
				&mut |v| {
					sizes.borrow_mut().push(v.len());
					Ok(0)
				},
				&mut |_| Ok(()),
			)?;
		}
		c.flush(
			&mut |v| {
				sizes.borrow_mut().push(v.len());
				Ok(0)
			},
			&mut |_| Ok(()),
		)?;
		assert_eq!(*sizes.borrow(), [2, 1, 1]);
		Ok(())
	}
}
