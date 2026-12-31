//! Writes selected systems and quarantine diagnostics into one byte budget.
use crate::{Args, acquisition};
use anyhow::{Context, Result, ensure};
use edd_domain::{PositionLy, RegionalSystem, SystemObservation};
use edd_prepared_source::{QuarantineReason, QuarantineRecord, encode_record};
use edd_sources::{FailureReason, QuarantineLimits, SourceFailure};
use sha2::{Digest, Sha256};
use std::{
	fs::File,
	io::{BufWriter, Write},
};

pub(crate) struct OutputWriter<'a> {
	args: &'a Args,
	guard: Option<&'a edd_ingestion::AcquisitionReservation>,
	center: PositionLy,
	/// Bytes that the caller has already staged under the same reservation.
	staged_offset: u64,
	output: BufWriter<File>,
	pub(crate) output_hash: Sha256,
	pub(crate) output_bytes: u64,
	/// Present only if quarantine is allowed.
	diagnostics: Option<File>,
	pub(crate) diagnostic_hash: Sha256,
	pub(crate) diagnostic_bytes: u64,
	/// Accepted systems, also those outside the radius.
	pub(crate) scanned: u64,
	pub(crate) located: u64,
	pub(crate) selected: u64,
	pub(crate) bodies: u64,
}
impl<'a> OutputWriter<'a> {
	pub(crate) fn new(
		args: &'a Args,
		guard: Option<&'a edd_ingestion::AcquisitionReservation>,
		center: PositionLy,
		staged_offset: u64,
		output: File,
		diagnostics: Option<File>,
	) -> Self {
		Self {
			args,
			guard,
			center,
			staged_offset,
			output: BufWriter::new(output),
			output_hash: Sha256::new(),
			output_bytes: 0,
			diagnostics,
			diagnostic_hash: Sha256::new(),
			diagnostic_bytes: 0,
			scanned: 0,
			located: 0,
			selected: 0,
			bodies: 0,
		}
	}
	/// Counts the system, and writes it if it is within the radius.
	pub(crate) fn accept(&mut self, system: SystemObservation) -> Result<()> {
		acquisition::check(self.guard)?;
		self.scanned += 1;
		ensure!(
			self.scanned <= self.args.max_systems,
			"the source has more systems than --max-systems allows ({}); no extract was written",
			self.args.max_systems
		);
		if let Some(position) = system.position_ly {
			self.located += 1;
			let distance = position.distance_ly(self.center);
			if distance <= self.args.radius_ly {
				self.write_system(&RegionalSystem {
					distance_ly: distance,
					system,
				})?;
			}
		}
		if self.scanned.is_multiple_of(10_000) {
			eprintln!(
				"{} systems read, {} selected with {} bodies",
				self.scanned, self.selected, self.bodies
			);
		}
		Ok(())
	}
	fn write_system(&mut self, record: &RegionalSystem) -> Result<()> {
		let bodies = record.system.bodies.as_ref().map_or(0, Vec::len) as u64;
		let line = encode_record(record)?;
		let added = line.len() as u64;
		ensure!(
			self.total_bytes() + added <= self.args.max_output_bytes,
			"the extract would exceed {} bytes (--max-output-bytes); no extract was written",
			self.args.max_output_bytes
		);
		self.check_reservation(added)?;
		self.output.write_all(&line)?;
		acquisition::check(self.guard)?;
		self.output_hash.update(&line);
		self.output_bytes += added;
		self.selected += 1;
		self.bodies += bodies;
		Ok(())
	}
	/// Records where a refused source record is, without its content.
	pub(crate) fn quarantine(
		&mut self,
		error: &SourceFailure,
		limits: QuarantineLimits,
	) -> Result<()> {
		let reason = match error.reason {
			FailureReason::InvalidValues => QuarantineReason::InvalidValues,
			FailureReason::DuplicateObjectKey => QuarantineReason::DuplicateObjectKey,
			_ => anyhow::bail!("unexpected quarantine disposition"),
		};
		let line = encode_record(&QuarantineRecord::new(
			reason,
			error.record_ordinal.context("quarantine ordinal missing")?,
			error
				.decoded_byte_offset
				.context("quarantine offset missing")?,
			error
				.record_sha256
				.as_ref()
				.context("quarantine digest missing")?
				.as_str()
				.into(),
		)?)?;
		let added = line.len() as u64;
		ensure!(
			self.diagnostic_bytes + added <= limits.max_diagnostic_bytes
				&& self.total_bytes() + added <= self.args.max_output_bytes,
			"the extract, or its list of records that were left out, would get too large (--max-output-bytes, --max-quarantine-bytes); no extract was written"
		);
		self.check_reservation(added)?;
		self.diagnostics
			.as_mut()
			.context("quarantine file missing")?
			.write_all(&line)?;
		self.diagnostic_hash.update(&line);
		self.diagnostic_bytes += added;
		Ok(())
	}
	fn total_bytes(&self) -> u64 {
		self.output_bytes + self.diagnostic_bytes
	}
	/// Checks that `added` more bytes still fit in the acquisition reservation.
	pub(crate) fn check_reservation(&self, added: u64) -> Result<()> {
		self.guard.map_or(Ok(()), |guard| {
			guard.check_progress(0, self.staged_offset + self.total_bytes() + added)
		})
	}
	pub(crate) fn sync_diagnostics(&self) -> std::io::Result<()> {
		self.diagnostics.as_ref().map_or(Ok(()), File::sync_all)
	}
	pub(crate) fn sync_output(&mut self) -> std::io::Result<()> {
		self.output.flush()?;
		self.output.get_ref().sync_all()
	}
}
