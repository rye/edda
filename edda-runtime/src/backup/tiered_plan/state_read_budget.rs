//! Pure logical work accounting. No allocation, SQL or physical reservation.
use super::state_projection::Limits as ProjectionLimits;
use super::*;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) struct ReadLimits {
	pub bounds: Bounds,
	pub projection: ProjectionLimits,
	pub total_rows: u64,
	pub total_framed_bytes: u64,
	pub total_data_row_bytes: u64,
	pub projection_queries: u32,
	pub deadline_ms: u64,
	pub expected_pg_major: u32,
}
impl ReadLimits {
	pub(super) fn valid(self) -> bool {
		self.bounds.valid()
			&& self.projection.valid()
			&& (1..=64).contains(&self.total_rows)
			&& self.bounds.rows <= self.total_rows
			&& self.bounds.row_bytes == self.projection.framed_bytes
			&& self.bounds.key_bytes == self.projection.key_bytes
			&& self.bounds.total_bytes <= self.total_framed_bytes
			&& self.total_framed_bytes <= 2_097_152
			&& self.projection.data_row_bytes <= self.total_data_row_bytes
			&& self.total_data_row_bytes <= 4_194_304
			&& (26..=128).contains(&self.projection_queries)
			&& (1..=30000).contains(&self.deadline_ms)
			&& (15..=18).contains(&self.expected_pg_major)
	}
	pub(super) fn start_deadline(self) -> Result<Instant> {
		if !self.valid() {
			return Err(Failure::Input);
		}
		Instant::now()
			.checked_add(Duration::from_millis(self.deadline_ms))
			.ok_or(Failure::Input)
	}
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
	Input,
	Poisoned,
	Deadline,
	Order,
	InFlight,
	Protocol,
	Limit,
}
type Result<T> = std::result::Result<T, Failure>;
#[expect(
	clippy::struct_excessive_bools,
	reason = "independent EOF, active table, row admission and terminal failure are tracked by the read protocol"
)]
pub(super) struct Budget {
	limits: ReadLimits,
	deadline: Instant,
	poisoned: bool,
	completed: usize,
	active: bool,
	eof: bool,
	pending_row: bool,
	inflight: Option<u64>,
	queries: u32,
	rows: u64,
	framed: u64,
	data: u64,
	table_rows: u64,
	table_framed: u64,
}
impl Budget {
	pub(super) fn new(limits: ReadLimits) -> Result<Self> {
		if TABLES
			.iter()
			.filter(|t| t.persistence == Persistence::Durable)
			.count()
			!= 26
		{
			return Err(Failure::Input);
		}
		let deadline = limits.start_deadline()?;
		Ok(Self {
			limits,
			deadline,
			poisoned: false,
			completed: 0,
			active: false,
			eof: false,
			pending_row: false,
			inflight: None,
			queries: 0,
			rows: 0,
			framed: 0,
			data: 0,
			table_rows: 0,
			table_framed: 0,
		})
	}
	pub(super) fn deadline(&self) -> Instant {
		self.deadline
	}
	fn act<T>(&mut self, action: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
		if self.poisoned {
			return Err(Failure::Poisoned);
		}
		let result = if Instant::now() >= self.deadline {
			Err(Failure::Deadline)
		} else {
			action(self)
		};
		if result.is_err() {
			self.poisoned = true;
		}
		result
	}
	fn table(&self) -> Result<&'static Table> {
		TABLES
			.iter()
			.filter(|t| t.persistence == Persistence::Durable)
			.nth(self.completed)
			.ok_or(Failure::Order)
	}
	pub(super) fn open_table(&mut self, name: &str) -> Result<()> {
		self.act(|s| {
			if s.active || s.inflight.is_some() || s.pending_row || s.table()?.name != name {
				return Err(Failure::Order);
			}
			s.active = true;
			s.eof = false;
			s.table_rows = 0;
			s.table_framed = 0;
			Ok(())
		})
	}
	/// Debit an attempt before SQL and bound its possible `DataRow` by remaining work.
	pub(super) fn begin_query(&mut self) -> Result<ProjectionLimits> {
		self.act(|s| {
			if !s.active || s.eof || s.pending_row {
				return Err(Failure::Order);
			}
			if s.inflight.is_some() {
				return Err(Failure::InFlight);
			}
			let queries = s.queries.checked_add(1).ok_or(Failure::Limit)?;
			if queries > s.limits.projection_queries {
				return Err(Failure::Limit);
			}
			let remaining = s
				.limits
				.total_data_row_bytes
				.checked_sub(s.data)
				.ok_or(Failure::Limit)?;
			let cap = s.limits.projection.data_row_bytes.min(remaining);
			// Conservative refusal even if a final EOF might transfer no DataRow.
			if cap < 1024 {
				return Err(Failure::Limit);
			}
			s.queries = queries;
			s.inflight = Some(cap);
			Ok(ProjectionLimits {
				data_row_bytes: cap,
				..s.limits.projection
			})
		})
	}
	/// None means actual EOF; Some is the validated actual binary `DataRow` size.
	pub(super) fn finish_query(&mut self, actual: Option<u64>) -> Result<()> {
		self.act(|s| {
			let cap = s.inflight.ok_or(Failure::Protocol)?;
			let bytes = actual.unwrap_or(0);
			if actual == Some(0) || bytes > cap {
				return Err(Failure::Protocol);
			}
			let data = s.data.checked_add(bytes).ok_or(Failure::Limit)?;
			if data > s.limits.total_data_row_bytes {
				return Err(Failure::Limit);
			}
			s.data = data;
			s.inflight = None;
			s.pending_row = actual.is_some();
			s.eof = actual.is_none();
			Ok(())
		})
	}
	/// Caller must first decode and independently frame the actual initialized cells.
	pub(super) fn accept_row(&mut self, framed_bytes: u64) -> Result<()> {
		self.act(|s| {
			if !s.active || !s.pending_row || s.inflight.is_some() || s.eof {
				return Err(Failure::Protocol);
			}
			let minimum = 5 + 9 * s.table()?.columns.len() as u64;
			if framed_bytes < minimum || framed_bytes > s.limits.bounds.row_bytes {
				return Err(Failure::Protocol);
			}
			let rows = s.rows.checked_add(1).ok_or(Failure::Limit)?;
			let table_rows = s.table_rows.checked_add(1).ok_or(Failure::Limit)?;
			let framed = s.framed.checked_add(framed_bytes).ok_or(Failure::Limit)?;
			let table_framed = s
				.table_framed
				.checked_add(framed_bytes)
				.ok_or(Failure::Limit)?;
			if rows > s.limits.total_rows
				|| table_rows > s.limits.bounds.rows
				|| framed > s.limits.total_framed_bytes
				|| table_framed > s.limits.bounds.total_bytes
			{
				return Err(Failure::Limit);
			}
			s.rows = rows;
			s.table_rows = table_rows;
			s.framed = framed;
			s.table_framed = table_framed;
			s.pending_row = false;
			Ok(())
		})
	}
	pub(super) fn close_table(&mut self, report: &RowReport) -> Result<()> {
		self.act(|s| {
			if !s.active
				|| !s.eof
				|| s.inflight.is_some()
				|| s.pending_row
				|| report.table != s.table()?.name
				|| report.rows != s.table_rows
				|| report.framed_bytes != s.table_framed
			{
				return Err(Failure::Protocol);
			}
			s.completed += 1;
			s.active = false;
			s.eof = false;
			Ok(())
		})
	}
	pub(super) fn finish(mut self) -> Result<()> {
		self.act(|s| {
			if s.completed == 26 && !s.active && !s.pending_row && s.inflight.is_none() {
				Ok(())
			} else {
				Err(Failure::Protocol)
			}
		})
	}
}

#[cfg(test)]
#[path = "state_read_budget_tests.rs"]
mod tests;
