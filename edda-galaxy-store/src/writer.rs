use crate::{
	merge::{STATEMENTS, create_stages},
	names::Names,
	rows::{Batch, Table},
	send,
};
use anyhow::{Context, Result};
use edda_galaxy_model::{
	address::SystemAddress,
	eddn::Message,
	names::{Naming, address_of},
	report::{BodyName, Ring, Source, StationReport, SystemReport, Unmapped},
};
use sqlx::{Connection, PgConnection};
use std::collections::{HashMap, HashSet};

/// What became of some messages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
	/// Reports about a system that were merged.
	pub reports: u64,
	/// Messages that name a system or station that is not stored.
	pub unplaced: u64,
	/// Messages that a program attached to the wrong system.
	pub misplaced: u64,
	/// Records or messages that could not be read or stored.
	pub rejected: u64,
}

impl std::ops::AddAssign for Written {
	fn add_assign(&mut self, other: Self) {
		self.reports += other.reports;
		self.unplaced += other.unplaced;
		self.misplaced += other.misplaced;
		self.rejected += other.rejected;
	}
}

/// Merges reports into the store.
///
/// Reports may come in any order and more than once. Only one writer at a time
/// merges; others wait for it.
pub struct Writer {
	pub(crate) db: PgConnection,
	pub(crate) names: Names,
}

/// Serializes merging, so that each merge sees what others have stored.
const LOCK: i64 = 0x6d65_7267_6521;

impl Writer {
	/// # Errors
	/// Returns an error if the schema is missing.
	pub async fn new(mut db: PgConnection) -> Result<Self> {
		sqlx::raw_sql(&create_stages())
			.execute(&mut db)
			.await
			.context("failed to prepare merging; is the galaxy schema installed?")?;
		// A merge finds stored rows by key. The server cannot estimate how few they
		// are, because the temporary tables have no statistics, and would read all of
		// a large table for them.
		sqlx::raw_sql("SET enable_seqscan = off")
			.execute(&mut db)
			.await?;
		Ok(Self {
			db,
			names: Names::default(),
		})
	}

	/// Reads and merges records or messages, one per line. One that cannot be
	/// read or stored is printed to standard error and left out.
	///
	/// # Errors
	/// Returns an error if the database fails for another reason. The lines can be
	/// given again.
	pub async fn lines(
		&mut self,
		lines: &[impl AsRef<[u8]>],
		read: impl Fn(&[u8]) -> Result<Message>,
	) -> Result<Written> {
		let mut written = Written::default();
		let mut open = vec![lines];
		while let Some(lines) = open.pop() {
			let mut part = Written::default();
			let mut messages = Vec::with_capacity(lines.len());
			for line in lines {
				match read(line.as_ref()) {
					Ok(message) => messages.push(message),
					Err(error) => {
						eprintln!("cannot read: {error:#}");
						part.rejected += 1;
					}
				}
			}
			match self.messages(messages).await {
				Ok(merged) => {
					part += merged;
					written += part;
				}
				Err(error) if !is_about_data(&error) => return Err(error),
				Err(error) if lines.len() <= 1 => {
					eprintln!("cannot store: {error:#}");
					written.rejected += 1;
				}
				// Merging twice does no harm, so halves find the one at fault.
				Err(_) => {
					let (first, second) = lines.split_at(lines.len() / 2);
					open.extend([second, first]);
				}
			}
		}
		Ok(written)
	}

	/// How far a source has been merged.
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

	/// Merges messages of EDDN.
	///
	/// # Errors
	/// Returns an error if a statement fails. Messages that are not merged yet can
	/// be given again, together with those that are.
	pub async fn messages(&mut self, messages: Vec<Message>) -> Result<Written> {
		// Messages about the same thing take many merges. With a wait for another
		// writer before each of them, a stream of messages would fall behind.
		sqlx::query("SELECT pg_advisory_lock($1)")
			.bind(LOCK)
			.execute(&mut self.db)
			.await?;
		let written = self.messages_in_turn(messages).await;
		let unlocked = sqlx::query("SELECT pg_advisory_unlock($1)")
			.bind(LOCK)
			.execute(&mut self.db)
			.await;
		let written = written?;
		unlocked?;
		Ok(written)
	}

	async fn messages_in_turn(&mut self, messages: Vec<Message>) -> Result<Written> {
		let mut written = Written::default();
		let mut reports = Vec::new();
		let mut named = Vec::new();
		for message in messages {
			match message {
				Message::Systems(systems) => reports.extend(systems),
				Message::Station {
					system,
					station,
					unmapped,
				} => named.push((system, station, unmapped)),
				Message::Nothing(_) => {}
			}
		}
		self.check_hearsay(&mut reports, &mut written).await?;
		// The systems of stations can be among the other reports.
		written.reports += self.reports(reports).await?;
		let count = named.len() as u64;
		let stations = self.place(named).await?;
		written.unplaced += count - stations.len() as u64;
		written.reports += self.reports(stations).await?;
		Ok(written)
	}

	/// Merges reports about systems.
	///
	/// # Errors
	/// As for [`Writer::messages`].
	pub async fn reports(&mut self, mut reports: Vec<SystemReport>) -> Result<u64> {
		let count = reports.len() as u64;
		self.place_rings(&mut reports).await?;
		for mut round in rounds(reports) {
			if let Err(error) = self.merge(&mut round).await {
				// The database has forgotten the IDs of this round.
				self.names = Names::default();
				return Err(error);
			}
		}
		Ok(count)
	}

	/// Merges reports of which no two are about the same thing.
	async fn merge(&mut self, reports: &mut [SystemReport]) -> Result<()> {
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
		for (table, statement) in &*STATEMENTS {
			if filled[*table as usize] {
				sqlx::raw_sql(statement)
					.execute(&mut *tx)
					.await
					.with_context(|| format!("failed to merge {}", table.name()))?;
			}
		}
		tx.commit().await?;
		Ok(())
	}

	/// Drops reports whose place a relaying program added, unless the system is
	/// stored with the same name.
	async fn check_hearsay(
		&mut self,
		reports: &mut Vec<SystemReport>,
		written: &mut Written,
	) -> Result<()> {
		let addresses: Vec<_> = reports
			.iter()
			.filter(|report| report.place_is_hearsay)
			.map(|report| report.address.to_i64())
			.collect();
		if addresses.is_empty() {
			return Ok(());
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
		reports.retain(|report| {
			if !report.place_is_hearsay {
				return true;
			}
			let Some((region, stored)) = stored.get(&report.address.to_i64()) else {
				written.unplaced += 1;
				return false;
			};
			let matches = match &report.name {
				Some((_, Naming::Sector)) => region.is_none() && stored.is_none(),
				Some((_, Naming::Region(id))) => *region == Some(id.0),
				Some((name, Naming::Own)) => stored.as_deref() == Some(&**name),
				None => false,
			};
			written.misplaced += u64::from(!matches);
			matches
		});
		Ok(())
	}

	/// Finds the systems of stations that are reported with only the name of their
	/// system. Stations in unknown systems are left out.
	async fn place(
		&mut self,
		named: Vec<(Box<str>, Box<StationReport>, Vec<Unmapped>)>,
	) -> Result<Vec<SystemReport>> {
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
		let mut by_name: HashMap<String, Option<i64>> = HashMap::new();
		for (address, name, x, y, z) in systems {
			by_address.insert(address, [x, y, z]);
			if let Some(name) = name {
				// A few names belong to more than one system.
				by_name
					.entry(name)
					.and_modify(|one| *one = one.filter(|&one| one == address))
					.or_insert(Some(address));
			}
		}
		Ok(named
			.into_iter()
			.filter_map(|(system, station, unmapped)| {
				let address = match address_of(&system) {
					Some(address) => address,
					None => SystemAddress::from_i64((*by_name.get(&system.to_lowercase())?)?)?,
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
	pub(crate) async fn place_rings(&mut self, reports: &mut [SystemReport]) -> Result<()> {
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

/// Whether the server refused a value, so that trying again cannot help: invalid
/// data, a violated constraint, or a value beyond a limit.
fn is_about_data(error: &anyhow::Error) -> bool {
	error
		.chain()
		.filter_map(|cause| cause.downcast_ref::<sqlx::Error>())
		.filter_map(sqlx::Error::as_database_error)
		.filter_map(sqlx::error::DatabaseError::code)
		.any(|code| {
			["22", "23", "54"]
				.iter()
				.any(|class| code.starts_with(class))
		})
}

/// Splits reports so that no two in a round are about the same system or station,
/// and reports about the same one stay in order.
fn rounds(reports: Vec<SystemReport>) -> Vec<Vec<SystemReport>> {
	let mut rounds: Vec<(Vec<SystemReport>, HashSet<i64>, HashSet<i64>)> = Vec::new();
	for report in reports {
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
		list.push(report);
	}
	rounds.into_iter().map(|(list, ..)| list).collect()
}
