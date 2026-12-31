//! Reads galaxy data from standard input, one JSON object per line, and reports what the
//! model makes of it.
//!
//! Use it to see whether messages or a dump can be read, and what they have that the
//! model lacks: errors, messages without facts, values that no vocabulary has, and
//! unmapped fields. Nothing is stored.
//!
//! ```text
//! pigz -dc galaxy.json.gz | eddington galaxy-survey spansh
//! pigz -dc messages.jsonl.gz | eddington galaxy-survey eddn
//! ```
//!
//! A whole dump of Spansh works as it is: the lines with only a bracket are skipped, and
//! so is the comma after a record.
use crate::{
	address::SystemAddress,
	eddn::{self, Message},
	names::address_of,
	report::{Source, SystemReport, Unmapped},
	spansh,
	vocabulary::{ALL, Code},
};
use anyhow::{Context, Result, bail};
use std::{
	collections::BTreeMap,
	io::{BufRead, Read},
	sync::{Mutex, mpsc},
	thread,
};

const THREADS: usize = 8;
const BATCH_BYTES: u64 = 4 << 20;
/// Examples kept for each kind of problem.
const EXAMPLES: usize = 3;

/// Counts of one kind of finding, with the first examples.
#[derive(Default)]
struct Finding {
	count: u64,
	examples: Vec<String>,
}

impl Finding {
	fn add(&mut self, example: impl FnOnce() -> String) {
		self.count += 1;
		if self.examples.len() < EXAMPLES {
			self.examples.push(example());
		}
	}
}

#[derive(Default)]
struct Survey {
	counts: BTreeMap<&'static str, u64>,
	rejected: BTreeMap<String, Finding>,
	unmapped: BTreeMap<String, Finding>,
	new_values: BTreeMap<(&'static str, String), u64>,
}

impl Survey {
	fn count(&mut self, what: &'static str, number: usize) {
		*self.counts.entry(what).or_default() += number as u64;
	}

	fn record(&mut self, line: &[u8], message: Result<Message>) {
		match message {
			Ok(Message::Systems(reports)) => {
				self.count("messages", 1);
				for report in reports {
					self.system(report);
				}
			}
			Ok(Message::Station {
				system,
				station,
				unmapped,
			}) => {
				self.count("messages", 1);
				let address = system.as_deref().and_then(address_of);
				self.count("systems only named", usize::from(system.is_some()));
				self.count("stations without a place", usize::from(system.is_none()));
				self.count(
					"systems found by their names",
					usize::from(address.is_some()),
				);
				// Only to count what the message holds.
				let address = address.or(SystemAddress::new(0));
				if let Some(address) = address {
					let time = station.observed_at;
					let mut report = SystemReport::new(address, Source::Eddn, time);
					report.stations.push(*station);
					report.unmapped = unmapped;
					self.system(report);
				}
			}
			Ok(Message::Nothing(reason)) => self.count(reason, 1),
			Err(error) => {
				// Reasons without the numbers of one record.
				let reason = format!("{error:#}").replace(|c: char| c.is_ascii_digit(), "");
				self.rejected.entry(reason).or_default().add(|| {
					let line = String::from_utf8_lossy(line);
					line.chars().take(120).collect()
				});
			}
		}
	}

	fn system(&mut self, mut report: SystemReport) {
		self.count("systems", 1);
		self.count("bodies", report.bodies.len());
		self.count("stations", report.stations.len());
		self.count("societies", usize::from(report.society.is_some()));
		self.count(
			"complete societies",
			usize::from(report.society.as_ref().is_some_and(|one| one.complete)),
		);
		self.count("signals of named rings", report.ring_signals.len());
		self.count("organisms", report.organisms.len());
		self.count("system signals", report.signals.len());
		self.count("carriers seen", report.carriers.len());
		for body in report.bodies.values() {
			self.count("scans", usize::from(body.scan.is_some()));
			self.count(
				"complete scans",
				usize::from(body.scan.as_ref().is_some_and(|scan| scan.complete)),
			);
			let rings = body.rings.as_deref().unwrap_or_default();
			self.count("rings", rings.len());
			self.count(
				"rings with a name of their own",
				rings.iter().filter(|ring| ring.name.is_some()).count(),
			);
			for signals in rings
				.iter()
				.map(|ring| &ring.signals)
				.chain([&body.signals])
				.flatten()
			{
				self.count("signals", signals.counts.len());
				self.count("genera", signals.genera.as_ref().map_or(0, Vec::len));
			}
		}
		for station in &report.stations {
			self.count("complete stations", usize::from(station.is_complete()));
			self.count("markets", usize::from(station.market.is_some()));
			self.count(
				"market items",
				station
					.market
					.as_ref()
					.map_or(0, |market| market.items.len()),
			);
			self.count("module lists", usize::from(station.modules.is_some()));
			self.count("ship lists", usize::from(station.ships.is_some()));
			for offers in [&station.material_sales, &station.material_purchases]
				.into_iter()
				.flatten()
			{
				self.count("lists of on-foot materials", 1);
				self.count("offers of on-foot materials", offers.items.len());
			}
		}
		for Unmapped {
			subject,
			path,
			value,
		} in &report.unmapped
		{
			self.unmapped
				.entry(path.to_string())
				.or_default()
				.add(|| format!("{} {subject}: {value}", report.address));
		}
		let new_values = &mut self.new_values;
		report.visit_codes(&mut |vocabulary: &'static crate::vocabulary::Vocabulary,
		                         code: &mut Code| {
			if let Code::New(value) = code {
				*new_values
					.entry((vocabulary.name, value.to_string()))
					.or_default() += 1;
			}
		});
	}

	fn add(&mut self, other: Self) {
		for (what, number) in other.counts {
			*self.counts.entry(what).or_default() += number;
		}
		for (value, number) in other.new_values {
			*self.new_values.entry(value).or_default() += number;
		}
		for (mine, theirs) in [
			(&mut self.rejected, other.rejected),
			(&mut self.unmapped, other.unmapped),
		] {
			for (kind, finding) in theirs {
				let mine = mine.entry(kind).or_default();
				mine.count += finding.count;
				mine.examples.extend(finding.examples);
				mine.examples.truncate(EXAMPLES);
			}
		}
	}

	fn print(&self) {
		for (what, number) in &self.counts {
			println!("{what}\t{number}");
		}
		for ((vocabulary, value), number) in &self.new_values {
			println!("new {vocabulary}\t{number}\t{value}");
		}
		for (title, findings) in [("unmapped", &self.unmapped), ("rejected", &self.rejected)] {
			for (kind, finding) in findings {
				println!("{title}\t{}\t{kind}", finding.count);
				for example in &finding.examples {
					println!("\t{example}");
				}
			}
		}
	}
}

const USAGE: &str = "\
usage: eddington galaxy-survey spansh|eddn < FILE

Reads records of a Spansh dump, or EDDN messages, from standard input, with one JSON object
on each line. Prints how much of each kind Eddington found in them, which values and fields
it does not know, and which lines it could not read. Nothing is stored.";

/// Reads whole lines, about [`BATCH_BYTES`] at a time.
fn batches(input: &mut impl BufRead, mut send: impl FnMut(Vec<u8>) -> Result<()>) -> Result<()> {
	loop {
		let mut batch = Vec::new();
		if input.take(BATCH_BYTES).read_to_end(&mut batch)? == 0 {
			return Ok(());
		}
		if batch.last() != Some(&b'\n') {
			input.read_until(b'\n', &mut batch)?;
		}
		send(batch)?;
	}
}

/// Runs the command `eddington galaxy-survey`, which blocks until standard input ends.
///
/// `input` is the whole command line, including the program name. The argument after that
/// is `spansh`, `eddn` or `--help`. The result goes to standard output. Lines that can't
/// be read are counted in it, and are not an error of the command.
///
/// # Errors
///
/// Returns an error for example if the argument is missing or unknown, or if standard
/// input can't be read.
pub fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let source = input.into_iter().nth(1);
	let read = match source.as_deref().and_then(std::ffi::OsStr::to_str) {
		Some("--help" | "-h" | "help") => {
			println!("{USAGE}");
			return Ok(());
		}
		Some("spansh") => {
			|line: &[u8]| spansh::read(line).map(|report| Message::Systems(vec![report]))
		}
		Some("eddn") => eddn::read,
		_ => bail!(USAGE),
	};
	// Read the tables here, so that a fault in one stops the command.
	for vocabulary in ALL {
		vocabulary.terms();
	}
	let (sender, receiver) = mpsc::sync_channel::<Vec<u8>>(2 * THREADS);
	let receiver = Mutex::new(receiver);
	let survey = thread::scope(|scope| {
		let workers: Vec<_> = (0..THREADS)
			.map(|_| {
				scope.spawn(|| {
					let mut survey = Survey::default();
					while let Some(batch) = receiver
						.lock()
						.ok()
						.and_then(|receiver| receiver.recv().ok())
					{
						for line in batch.split(|&byte| byte == b'\n') {
							// A dump is one array with a record on each line.
							let line = line.trim_ascii();
							let line = line.strip_suffix(b",").unwrap_or(line);
							if !matches!(line, b"" | b"[" | b"]") {
								survey.record(line, read(line));
							}
						}
					}
					survey
				})
			})
			.collect();
		batches(&mut std::io::stdin().lock(), |batch| {
			sender.send(batch).context("the workers stopped")
		})?;
		drop(sender);
		let mut survey = Survey::default();
		for worker in workers {
			match worker.join() {
				Ok(part) => survey.add(part),
				Err(_) => bail!("a worker stopped"),
			}
		}
		Ok(survey)
	})?;
	survey.print();
	Ok(())
}
