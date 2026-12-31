mod compare;
mod held;

use crate::{
	contribution::{Contribution, Measure, create_copies},
	merge::{STATEMENTS, create_stages},
	names::Names,
	rows::{Batch, Table},
	send,
	values::merge_values,
};
use anyhow::{Context, Result};
pub use compare::Difference;
use edd_galaxy_model::{
	address::SystemAddress,
	eddn::{MISPLACED, Message, UNKNOWN_SCHEMA},
	names::{Naming, address_of},
	report::{BodyName, Ring, Source, StationReport, SystemReport, Unmapped, Witness, can_move},
	vocabulary::Code,
};
use held::Trim;
use sqlx::{Connection, Executor as _, PgConnection};
use std::collections::{HashMap, HashSet};

/// What became of some messages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
	/// Reports about a system that were merged.
	pub reports: u64,
	/// Messages about a system or station that is not stored. They are lost.
	pub unplaced: u64,
	/// Messages about a system or station that is not stored, which the store holds until
	/// it is.
	pub held: u64,
	/// Messages that were held before, and no longer are, because it is stored now.
	pub released: u64,
	/// Held messages that were deleted, because they were too old or too many.
	pub expired: u64,
	/// Messages that a program attached to the wrong system.
	pub misplaced: u64,
	/// Records or messages that could not be read or stored.
	pub rejected: u64,
	/// Messages of a kind that the model does not know.
	pub unknown: u64,
}

/// What became of one message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
	/// At least one of its reports was compared with the store. It need not have changed
	/// anything.
	Merged,
	/// It has nothing for the store, for the reason given. The reason is a fixed text.
	Nothing(&'static str),
	/// It is about a system or station that is not stored, and is lost.
	///
	/// This is rare, because the store holds such messages. It can't hold a line that is no
	/// message of EDDN.
	Unplaced,
	/// It is about a system or station that is not stored. The store holds it for up to 7
	/// days, and merges it when the place is stored.
	Held,
	/// A program attached it to the wrong system.
	Misplaced,
	/// It could not be read. The text is the error.
	Unreadable(String),
	/// The database refused its data.
	Refused {
		/// The code that PostgreSQL gives the error.
		sqlstate: String,
		/// The text of the error.
		error: String,
	},
}

impl std::ops::AddAssign for Written {
	fn add_assign(&mut self, rhs: Self) {
		self.reports += rhs.reports;
		self.unplaced += rhs.unplaced;
		self.held += rhs.held;
		self.released += rhs.released;
		self.expired += rhs.expired;
		self.misplaced += rhs.misplaced;
		self.rejected += rhs.rejected;
		self.unknown += rhs.unknown;
	}
}

/// Merges reports into the store.
///
/// Reports may come in any order and more than once. Only one writer at a time merges. The
/// others wait until its call ends, or with [`Writer::reports`] only until a transaction
/// of it ends.
///
/// A call merges in several transactions. If it fails, a part can be stored, and the same
/// reports can be given again. If the future of a call is dropped, drop the writer too,
/// because its connection can still keep other writers waiting.
pub struct Writer {
	db: PgConnection,
	names: Names,
	trim: Trim,
	/// Counts what merges do, while somebody wants to know.
	measure: Option<Measure>,
	has_copies: bool,
}

impl std::fmt::Debug for Writer {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Writer").finish_non_exhaustive()
	}
}

/// A station and facts without a place in the model, as a message reports them.
type Station = (Box<StationReport>, Vec<Unmapped>);

/// Serializes merging, so that each merge sees what others have stored.
pub(crate) const LOCK: i64 = 0x6d65_7267_6521;

impl Writer {
	/// Prepares a connection for merging reports, which the writer keeps.
	///
	/// # Errors
	/// Returns an error if the schema is missing.
	pub async fn new(mut db: PgConnection) -> Result<Self> {
		// `RawSql::execute` would give a future that other threads cannot run.
		db.execute(sqlx::AssertSqlSafe(create_stages()))
			.await
			.context("failed to prepare merging; is the galaxy schema installed?")?;
		// A merge finds stored rows by key. The server cannot estimate how few they
		// are, because the temporary tables have no statistics, and would read all of
		// a large table for them.
		db.execute("SET enable_seqscan = off").await?;
		// Compiling the wide body update can cost more than applying a small
		// batch. Keep JIT off across all merges on this writer connection.
		db.execute("SET jit = off").await?;
		Ok(Self {
			db,
			names: Names::default(),
			trim: Trim::default(),
			measure: None,
			has_copies: false,
		})
	}

	/// Reads and merges records or messages, one per line. One that cannot be
	/// read or stored is printed to standard error and left out.
	///
	/// # Errors
	/// A line whose data the database refuses is no error. Returns an error if the database
	/// fails otherwise, for example if the connection is lost. The lines can be given again.
	pub async fn lines(
		&mut self,
		lines: &[impl AsRef<[u8]>],
		read: impl Fn(&[u8]) -> Result<Message>,
	) -> Result<Written> {
		Ok(self.each(lines, read).await?.0)
	}

	/// Like [`Writer::lines`], and also says what became of each line, in order.
	///
	/// # Errors
	/// As for [`Writer::lines`].
	pub async fn each(
		&mut self,
		lines: &[impl AsRef<[u8]>],
		read: impl Fn(&[u8]) -> Result<Message>,
	) -> Result<(Written, Vec<Outcome>)> {
		self.lock().await?;
		let merged = self.each_in_turn(lines, read).await;
		self.unlock(merged).await
	}

	/// Like [`Writer::each`], and also says what the lines added to the store. Held
	/// messages whose place came with the lines are merged, but not counted.
	///
	/// # Errors
	/// As for [`Writer::lines`]. What the lines had added before is not known then.
	pub async fn each_measured(
		&mut self,
		lines: &[impl AsRef<[u8]>],
		read: impl Fn(&[u8]) -> Result<Message>,
	) -> Result<(Written, Vec<Outcome>, Contribution)> {
		if !self.has_copies {
			self.db
				.execute(sqlx::AssertSqlSafe(create_copies()))
				.await
				.context("failed to prepare measuring")?;
			self.has_copies = true;
		}
		self.lock().await?;
		self.measure = Some(Measure::default());
		let merged = self.halves(lines, read).await;
		let measured = self.measure.take().unwrap_or_default().total;
		let merged = match merged {
			Ok((written, outcomes)) => self.settle(written, outcomes).await,
			Err(error) => Err(error),
		};
		let (written, outcomes) = self.unlock(merged).await?;
		Ok((written, outcomes, measured))
	}

	async fn each_in_turn(
		&mut self,
		lines: &[impl AsRef<[u8]>],
		read: impl Fn(&[u8]) -> Result<Message>,
	) -> Result<(Written, Vec<Outcome>)> {
		let (written, outcomes) = self.halves(lines, read).await?;
		self.settle(written, outcomes).await
	}

	/// Merges and trims the held messages after some lines.
	async fn settle(
		&mut self,
		mut written: Written,
		outcomes: Vec<Outcome>,
	) -> Result<(Written, Vec<Outcome>)> {
		written += self.merge_held().await?;
		written += self.trim_held(written.held).await?;
		Ok((written, outcomes))
	}

	/// Merges lines, all of them at once if there is no fault in them.
	async fn halves(
		&mut self,
		lines: &[impl AsRef<[u8]>],
		read: impl Fn(&[u8]) -> Result<Message>,
	) -> Result<(Written, Vec<Outcome>)> {
		let mut written = Written::default();
		let mut outcomes = Vec::with_capacity(lines.len());
		// The parts that are left, each with the number of its first line.
		let mut open = vec![(0, lines)];
		while let Some((start, lines)) = open.pop() {
			match self.merge_lines(start, lines, &read).await {
				Ok((merged, mut each)) => {
					written += merged;
					outcomes.append(&mut each);
				}
				Err(error) => {
					let Some(sqlstate) = data_fault(&error) else {
						return Err(error);
					};
					if lines.len() <= 1 {
						let error = format!("{error:#}");
						eprintln!("warning: a record or message could not be stored: {error}");
						written.rejected += 1;
						outcomes.push(Outcome::Refused { sqlstate, error });
					} else {
						// Merging twice does no harm, so halves find the one at fault.
						let (first, second) = lines.split_at(lines.len() / 2);
						open.extend([(start + first.len(), second), (start, first)]);
					}
				}
			}
		}
		Ok((written, outcomes))
	}

	async fn merge_lines(
		&mut self,
		start: usize,
		lines: &[impl AsRef<[u8]>],
		read: &impl Fn(&[u8]) -> Result<Message>,
	) -> Result<(Written, Vec<Outcome>)> {
		let mut messages = Vec::with_capacity(lines.len());
		let mut numbers = Vec::with_capacity(lines.len());
		let mut unreadable = Vec::new();
		for (at, line) in lines.iter().enumerate() {
			match read(line.as_ref()) {
				Ok(message) => {
					messages.push(message);
					numbers.push(start + at);
				}
				Err(error) => unreadable.push((at, format!("{error:#}"))),
			}
		}
		if let Some(measure) = &mut self.measure {
			measure.lines = numbers;
		}
		let (mut written, mut outcomes) = self.messages_in_turn(messages).await?;
		written.rejected += unreadable.len() as u64;
		for (at, error) in unreadable {
			eprintln!("warning: a record or message could not be read: {error}");
			outcomes.insert(at, Outcome::Unreadable(error));
		}
		// Nothing can store their places before this, because others have to wait.
		let held = self.hold(lines, read, &mut outcomes).await?;
		written.held += held;
		written.unplaced -= held;
		Ok((written, outcomes))
	}

	/// The connection, for other statements between merges. It keeps settings for merging:
	/// it avoids reading whole tables, and compiles no queries.
	pub fn connection(&mut self) -> &mut PgConnection {
		&mut self.db
	}

	/// How far a source has been merged. `None` if nobody has set it.
	///
	/// # Errors
	/// Returns an error if the database cannot be read.
	pub async fn position(&mut self, source: &str) -> Result<Option<i64>> {
		Ok(
			sqlx::query_scalar("SELECT position FROM galaxy.source_position WHERE source = $1")
				.bind(source)
				.fetch_optional(&mut self.db)
				.await?,
		)
	}

	/// Remembers how far a source has been merged.
	///
	/// The caller chooses the name of the source and what the number means, for example the
	/// number of the last message. Call it after the merge. A crash between the two does no
	/// harm, because the same reports can be merged again.
	///
	/// # Errors
	/// Returns an error if the database cannot be written.
	pub async fn set_position(&mut self, source: &str, position: i64) -> Result<()> {
		sqlx::query(
			"INSERT INTO galaxy.source_position (source, position) VALUES ($1, $2)
			ON CONFLICT (source) DO UPDATE SET position = excluded.position, updated_at = now()",
		)
		.bind(source)
		.bind(position)
		.execute(&mut self.db)
		.await?;
		Ok(())
	}

	/// Merges messages of EDDN. Unlike [`Writer::each`], it cannot hold those whose
	/// place is not stored, because it does not have their text.
	///
	/// # Errors
	/// Returns an error if a statement fails. Messages that are not merged yet can
	/// be given again, together with those that are.
	pub async fn messages(&mut self, messages: Vec<Message>) -> Result<Written> {
		self.lock().await?;
		let mut merged = self.messages_in_turn(messages).await;
		if let Ok((written, _)) = &mut merged {
			match self.merge_held().await {
				Ok(held) => *written += held,
				Err(error) => merged = Err(error),
			}
		}
		Ok(self.unlock(merged).await?.0)
	}

	/// Makes other writers wait until [`Writer::unlock`]. Messages about the same
	/// thing take many merges. With a wait for another writer before each of them, a
	/// stream of messages would fall behind.
	async fn lock(&mut self) -> Result<()> {
		sqlx::query("SELECT pg_advisory_lock($1)")
			.bind(LOCK)
			.execute(&mut self.db)
			.await?;
		Ok(())
	}

	async fn unlock<T>(&mut self, merged: Result<T>) -> Result<T> {
		let unlocked = sqlx::query("SELECT pg_advisory_unlock($1)")
			.bind(LOCK)
			.execute(&mut self.db)
			.await;
		let merged = merged?;
		unlocked?;
		Ok(merged)
	}

	async fn messages_in_turn(
		&mut self,
		messages: Vec<Message>,
	) -> Result<(Written, Vec<Outcome>)> {
		let mut written = Written::default();
		let mut outcomes = Vec::with_capacity(messages.len());
		// Reports and the numbers of their messages.
		let (mut reports, mut senders) = (Vec::new(), Vec::new());
		let (mut named, mut named_senders) = (Vec::new(), Vec::new());
		for (number, message) in messages.into_iter().enumerate() {
			outcomes.push(match message {
				Message::Systems(systems) => {
					senders.extend(systems.iter().map(|_| number));
					reports.extend(systems);
					Outcome::Nothing("a message about no system")
				}
				Message::Station {
					system,
					station,
					unmapped,
				} => {
					named_senders.push(number);
					named.push((system, (station, unmapped)));
					Outcome::Unplaced
				}
				Message::Nothing(MISPLACED) => {
					written.misplaced += 1;
					Outcome::Misplaced
				}
				Message::Nothing(reason) => {
					written.unknown += u64::from(reason == UNKNOWN_SCHEMA);
					Outcome::Nothing(reason)
				}
			});
		}
		let hearsay = self.check_hearsay(&reports).await?;
		let mut reports: Vec<_> = senders
			.iter()
			.copied()
			.zip(reports)
			.zip(&hearsay)
			.filter(|(_, outcome)| **outcome == Outcome::Merged)
			.map(|(report, _)| report)
			.collect();
		for (sender, outcome) in senders.into_iter().zip(hearsay) {
			written.unplaced += u64::from(outcome == Outcome::Unplaced);
			written.misplaced += u64::from(outcome == Outcome::Misplaced);
			if outcomes[sender] != Outcome::Merged {
				outcomes[sender] = outcome;
			}
		}
		// A report can bring the system that hearsay in the same batch is about.
		reports.sort_by_key(|(_, report)| report.place_is_hearsay);
		// The systems of stations can be among the other reports.
		written.reports += self.numbered(reports).await?;
		let mut stations = Vec::with_capacity(named.len());
		for (sender, station) in named_senders.into_iter().zip(self.place(named).await?) {
			if let Some(station) = station {
				outcomes[sender] = Outcome::Merged;
				stations.push((sender, station));
			} else {
				written.unplaced += 1;
			}
		}
		// Those without a place can only add to a station that is there.
		stations.sort_by_key(|(_, report)| report.position.is_none());
		written.reports += self.numbered(stations).await?;
		Ok((written, outcomes))
	}

	/// Merges reports about systems.
	///
	/// # Errors
	/// As for [`Writer::messages`].
	pub async fn reports(&mut self, reports: Vec<SystemReport>) -> Result<u64> {
		self.numbered(reports.into_iter().enumerate().collect())
			.await
	}

	/// Merges reports, each with the number of its message.
	async fn numbered(&mut self, reports: Vec<(usize, SystemReport)>) -> Result<u64> {
		let count = reports.len() as u64;
		let (numbers, mut reports): (Vec<_>, Vec<_>) = reports.into_iter().unzip();
		self.place_rings(&mut reports).await?;
		for round in rounds(numbers.into_iter().zip(reports)) {
			let (numbers, mut round): (Vec<_>, Vec<_>) = round.into_iter().unzip();
			if let Err(error) = self.merge(&numbers, &mut round).await {
				// The database has forgotten the IDs of this round.
				self.names = Names::default();
				return Err(error);
			}
		}
		Ok(count)
	}

	/// Merges reports of which no two are about the same thing. `numbers` are those
	/// of their messages.
	async fn merge(&mut self, numbers: &[usize], reports: &mut [SystemReport]) -> Result<()> {
		let measured = self
			.measure
			.as_ref()
			.map(|measure| measure.select(numbers, reports));
		let mut tx = self.db.begin().await?;
		sqlx::query("SELECT pg_advisory_xact_lock($1)")
			.bind(LOCK)
			.execute(&mut *tx)
			.await?;
		self.names.resolve(&mut tx, reports).await?;
		let mut batch = Batch::new();
		for report in &*reports {
			batch.add(report, &self.names);
		}
		let filled = Table::ALL.map(|table| batch.count(table) > 0);
		for table in Table::ALL {
			let columns = table.columns().join(", ");
			let stage = format!("stage_{} ({columns})", table.name());
			send(&mut tx, &stage, batch.rows(table)).await?;
		}
		for (step, (table, statement)) in STATEMENTS.iter().enumerate() {
			// The first one leaves only the groups that the others replace.
			if step == 1
				&& let Some(selection) = &measured
			{
				selection.copy(&mut tx).await?;
			}
			if filled[*table as usize] {
				sqlx::raw_sql(statement.as_str())
					.execute(&mut *tx)
					.await
					.with_context(|| format!("failed to merge {}", table.name()))?;
			}
		}
		merge_values(&mut tx)
			.await
			.context("failed to merge the values of bodies")?;
		let contribution = match &measured {
			Some(selection) => selection.compare(&mut tx).await?,
			None => Contribution::default(),
		};
		tx.commit().await?;
		if let Some((measure, selection)) = self.measure.as_mut().zip(measured) {
			measure.add(selection, contribution);
		}
		Ok(())
	}

	/// Which reports can be merged. One whose place a relaying program added
	/// cannot, unless the system has the same name in the store or, if it is not
	/// stored yet, in one of the other reports.
	async fn check_hearsay(&mut self, reports: &[SystemReport]) -> Result<Vec<Outcome>> {
		let addresses: Vec<_> = reports
			.iter()
			.filter(|report| report.place_is_hearsay)
			.map(|report| report.address.to_i64())
			.collect();
		if addresses.is_empty() {
			return Ok(vec![Outcome::Merged; reports.len()]);
		}
		let stored: HashMap<i64, (Option<i16>, Option<String>)> = sqlx::query_as(
			"SELECT address, region, name FROM galaxy.system WHERE address = ANY($1)",
		)
		.bind(addresses)
		.fetch_all(&mut self.db)
		.await?
		.into_iter()
		.map(|(address, region, name)| (address, (region, name)))
		.collect();
		let name = |report: &SystemReport| {
			let (name, naming) = report.name.as_ref()?;
			Some(match naming {
				Naming::Sector => (None, None),
				Naming::Region(id) => (Some(id.0), None),
				Naming::Own => (None, Some(name.to_string())),
			})
		};
		let new: HashMap<_, _> = reports
			.iter()
			.filter(|report| !report.place_is_hearsay && report.position.is_some())
			.filter_map(|report| Some((report.address.to_i64(), name(report)?)))
			.collect();
		let check = |report: &SystemReport| {
			let address = report.address.to_i64();
			if !report.place_is_hearsay {
				return Outcome::Merged;
			}
			match stored.get(&address).or_else(|| new.get(&address)) {
				None => Outcome::Unplaced,
				Some(known) if name(report).as_ref() == Some(known) => Outcome::Merged,
				Some(_) => Outcome::Misplaced,
			}
		};
		Ok(reports.iter().map(check).collect())
	}

	/// Finds the systems of stations that are reported without the address of their
	/// system, and returns nothing for one whose system is not stored.
	async fn place(
		&mut self,
		stations: Vec<(Option<Box<str>>, Station)>,
	) -> Result<Vec<Option<SystemReport>>> {
		let mut named = Vec::new();
		let mut without_system = Vec::new();
		let mut is_named = Vec::with_capacity(stations.len());
		for (system, station) in stations {
			is_named.push(system.is_some());
			match system {
				Some(system) => named.push((system, station)),
				None => without_system.push(station),
			}
		}
		let named = self.place_by_name(named).await?;
		let without_system = self.place_by_id(without_system, &named).await?;
		let (mut named, mut without_system) = (named.into_iter(), without_system.into_iter());
		Ok(is_named
			.into_iter()
			.map(|is_named| {
				let next = if is_named {
					named.next()
				} else {
					without_system.next()
				};
				next.flatten()
			})
			.collect())
	}

	/// Reports about stations that the store or one of the `placed` reports has.
	/// The messages say nothing about the place, and neither do these reports.
	async fn place_by_id(
		&mut self,
		stations: Vec<Station>,
		placed: &[Option<SystemReport>],
	) -> Result<Vec<Option<SystemReport>>> {
		if stations.is_empty() {
			return Ok(Vec::new());
		}
		let kind = |station: &StationReport| station.kind.as_ref().and_then(Code::known);
		let ids: Vec<_> = stations.iter().map(|(station, _)| station.id).collect();
		let stored: Vec<(i64, i64, Option<i16>)> = sqlx::query_as(
			"SELECT id, system_address, kind FROM galaxy.station WHERE id = ANY($1)",
		)
		.bind(ids)
		.fetch_all(&mut self.db)
		.await?;
		let mut known: HashMap<_, _> = placed
			.iter()
			.flatten()
			.flat_map(|report| {
				let stations = report.stations.iter();
				stations.map(|one| (one.id, (report.address, kind(one))))
			})
			.collect();
		known.extend(stored.into_iter().filter_map(|(id, address, kind)| {
			Some((id, (SystemAddress::from_i64(address)?, kind)))
		}));
		Ok(stations
			.into_iter()
			.map(|(station, unmapped)| {
				let &(address, known_kind) = known.get(&station.id)?;
				let mut report = SystemReport::new(address, Source::Eddn, station.observed_at);
				report.witness = Witness::AtStation {
					can_move: can_move(known_kind.or(kind(&station))),
				};
				report.place_is_hearsay = true;
				report.stations.push(*station);
				report.unmapped = unmapped;
				Some(report)
			})
			.collect())
	}

	async fn place_by_name(
		&mut self,
		named: Vec<(Box<str>, Station)>,
	) -> Result<Vec<Option<SystemReport>>> {
		if named.is_empty() {
			return Ok(Vec::new());
		}
		let generated: Vec<_> = named
			.iter()
			.filter_map(|(system, ..)| Some(address_of(system)?.to_i64()))
			.collect();
		let own: Vec<_> = named
			.iter()
			.filter(|(system, ..)| address_of(system).is_none())
			.map(|(system, ..)| system.to_lowercase())
			.collect();
		let systems: Vec<(i64, Option<String>, f32, f32, f32)> = sqlx::query_as(
			"SELECT address, lower(name), x, y, z FROM galaxy.system WHERE address = ANY($1)
			UNION ALL
			SELECT address, lower(name), x, y, z FROM galaxy.system
			WHERE name IS NOT NULL AND lower(name) = ANY($2)",
		)
		.bind(generated)
		.bind(own)
		.fetch_all(&mut self.db)
		.await?;
		let mut by_address = HashMap::new();
		let mut by_name: HashMap<String, Vec<i64>> = HashMap::new();
		for (address, name, x, y, z) in systems {
			by_address.insert(address, [x, y, z]);
			if let Some(name) = name {
				let systems = by_name.entry(name).or_default();
				// Both halves of the query can find the same system.
				if !systems.contains(&address) {
					systems.push(address);
				}
			}
		}
		// A few names belong to more than one system. Then the station tells which.
		let shared: Vec<_> = named
			.iter()
			.filter(|(system, _)| {
				let systems = by_name.get(&system.to_lowercase());
				systems.is_some_and(|systems| systems.len() > 1)
			})
			.map(|(_, (station, _))| station.id)
			.collect();
		let homes: HashMap<i64, i64> = if shared.is_empty() {
			HashMap::new()
		} else {
			sqlx::query_as("SELECT id, system_address FROM galaxy.station WHERE id = ANY($1)")
				.bind(shared)
				.fetch_all(&mut self.db)
				.await?
				.into_iter()
				.collect()
		};
		Ok(named
			.into_iter()
			.map(|(system, (station, unmapped))| {
				let address = match address_of(&system) {
					Some(address) => address,
					None => {
						SystemAddress::from_i64(match by_name.get(&system.to_lowercase())?[..] {
							[only] => only,
							ref systems => *homes
								.get(&station.id)
								.filter(|home| systems.contains(home))?,
						})?
					}
				};
				let position = *by_address.get(&address.to_i64())?;
				let mut report = SystemReport::new(address, Source::Eddn, station.observed_at);
				report.position = Some(position);
				// The message says where the system is only through its name.
				report.place_is_hearsay = true;
				report.stations.push(*station);
				report.unmapped = unmapped;
				Some(report)
			})
			.collect())
	}

	/// Moves signals of rings to the bodies that the rings belong to. Where the
	/// body is unknown, the signals stay behind as an unmapped fact.
	async fn place_rings(&mut self, reports: &mut [SystemReport]) -> Result<()> {
		let mut addresses = Vec::new();
		let (mut designations, mut own_names) = (Vec::new(), Vec::new());
		for report in &*reports {
			for ring in &report.ring_signals {
				let (designation, name) = match &ring.body {
					BodyName::Designation(rest) => (Some(rest.to_string()), None),
					BodyName::Own(name) => (None, Some(name.to_string())),
				};
				addresses.push(report.address.to_i64());
				designations.push(designation);
				own_names.push(name);
			}
		}
		if addresses.is_empty() {
			return Ok(());
		}
		// The bodies can be reported at the same time as the rings.
		let mut bodies: HashMap<(i64, BodyName), i16> = HashMap::new();
		for report in &*reports {
			for (&id, body) in &report.bodies {
				if let Some(name) = &body.name {
					bodies.insert((report.address.to_i64(), name.clone()), id);
				}
			}
		}
		let stored: Vec<(i64, i16, Option<String>, Option<String>)> = sqlx::query_as(
			"SELECT DISTINCT t.system_address, t.body_id, t.designation, t.name
			FROM unnest($1::bigint[], $2::text[], $3::text[]) AS s (address, designation, name)
			JOIN galaxy.body AS t ON t.system_address = s.address
				AND (t.designation = s.designation OR t.name = s.name)",
		)
		.bind(addresses)
		.bind(designations)
		.bind(own_names)
		.fetch_all(&mut self.db)
		.await?;
		for (address, id, designation, name) in stored {
			let name = match (designation, name) {
				(Some(rest), _) => BodyName::Designation(rest.into()),
				(None, Some(name)) => BodyName::Own(name.into()),
				(None, None) => continue,
			};
			bodies.insert((address, name), id);
		}
		for report in reports {
			let address = report.address.to_i64();
			for ring in std::mem::take(&mut report.ring_signals) {
				let Some(&body) = bodies.get(&(address, ring.body.clone())) else {
					report.unmapped.push(Unmapped {
						subject: format!("body {}", ring.ring_body_id).into(),
						path: "signals of a ring of an unknown body".into(),
						value: format!("{ring:?}").into(),
					});
					continue;
				};
				report
					.bodies
					.entry(body)
					.or_default()
					.rings
					.get_or_insert_default()
					.push(Ring {
						ordinal: ring.ordinal,
						name: None,
						class: None,
						mass_mt: None,
						inner_radius_km: None,
						outer_radius_km: None,
						body_id: Some(ring.ring_body_id),
						signals: Some(ring.signals),
					});
			}
		}
		Ok(())
	}
}

/// The code with which the server refused a value, so that trying again cannot
/// help: invalid data, a violated constraint, or a value beyond a limit.
fn data_fault(error: &anyhow::Error) -> Option<String> {
	error
		.chain()
		.filter_map(|cause| cause.downcast_ref::<sqlx::Error>())
		.filter_map(sqlx::Error::as_database_error)
		.filter_map(sqlx::error::DatabaseError::code)
		.find(|code| {
			["22", "23", "54"]
				.iter()
				.any(|class| code.starts_with(class))
		})
		.map(Into::into)
}

/// Splits numbered reports so that no two in a round are about the same system or station,
/// and reports about the same one stay in order.
fn rounds(
	reports: impl IntoIterator<Item = (usize, SystemReport)>,
) -> Vec<Vec<(usize, SystemReport)>> {
	type Round = (Vec<(usize, SystemReport)>, HashSet<i64>, HashSet<i64>);
	let mut rounds: Vec<Round> = Vec::new();
	for (number, report) in reports {
		let address = report.address.to_i64();
		let after = rounds.iter().rposition(|(_, systems, stations)| {
			systems.contains(&address)
				|| report
					.stations
					.iter()
					.any(|station| stations.contains(&station.id))
		});
		let round = after.map_or(0, |round| round + 1);
		if round == rounds.len() {
			rounds.push(Default::default());
		}
		let (list, systems, stations) = &mut rounds[round];
		systems.insert(address);
		stations.extend(report.stations.iter().map(|station| station.id));
		list.push((number, report));
	}
	rounds.into_iter().map(|(list, ..)| list).collect()
}
