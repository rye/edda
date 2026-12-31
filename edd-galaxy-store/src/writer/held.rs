//! Messages about a system or station that is not stored yet.
//!
//! A merge that stores the place marks them in the same transaction, and the next
//! turn of any writer takes the marked ones. So none is forgotten if a program
//! stops in between, or if a dump brings the place.
use super::{Outcome, Writer, Written};
use anyhow::Result;
use edd_galaxy_model::{
	eddn::{self, Message},
	names::address_of,
};
use std::time::{Duration, Instant};

/// How many messages are merged and deleted at a time.
const PAGE: i64 = 500;
/// How long a message is held. A weekly dump can still bring its place.
const DAYS: i32 = 7;
/// How many messages are held. The oldest ones above this go first.
const ROWS: i64 = 100_000;

/// When old messages were last deleted. Looking for them every time would be
/// a waste.
#[derive(Debug, Default)]
pub(super) struct Trim {
	last: Option<Instant>,
	held: u64,
}

/// What has to be stored before a message can be merged.
#[derive(Debug, Default)]
struct Wait {
	reason: &'static str,
	system: Option<i64>,
	name: Option<String>,
	station: Option<i64>,
}

impl Wait {
	fn new(message: &Message) -> Option<Self> {
		Some(match message {
			Message::Systems(reports) => Self {
				reason: "unknown system",
				system: Some(
					reports
						.iter()
						.find(|report| report.place_is_hearsay)?
						.address
						.to_i64(),
				),
				..Self::default()
			},
			Message::Station {
				system: Some(name),
				station,
				..
			} => match address_of(name) {
				Some(address) => Self {
					reason: "unknown system",
					system: Some(address.to_i64()),
					..Self::default()
				},
				None => Self {
					reason: "no system or several systems of this name",
					name: Some(name.to_lowercase()),
					station: Some(station.id),
					..Self::default()
				},
			},
			Message::Station {
				system: None,
				station,
				..
			} => Self {
				reason: "unknown station",
				station: Some(station.id),
				..Self::default()
			},
			Message::Nothing(_) => return None,
		})
	}
}

impl Writer {
	/// Stores the messages of EDDN that have no place yet, and says so in their
	/// outcomes. Returns how many there were.
	pub(super) async fn hold(
		&mut self,
		lines: &[impl AsRef<[u8]>],
		read: &impl Fn(&[u8]) -> Result<Message>,
		outcomes: &mut [Outcome],
	) -> Result<u64> {
		let mut waits = Vec::new();
		let mut messages = Vec::new();
		for (line, outcome) in lines.iter().zip(outcomes) {
			if *outcome != Outcome::Unplaced {
				continue;
			}
			let line = line.as_ref();
			if let Some(wait) = Wait::new(&read(line)?)
				&& let Ok(message) = eddn::without_sender(line)
			{
				waits.push(wait);
				messages.push(message);
				*outcome = Outcome::Held;
			}
		}
		if waits.is_empty() {
			return Ok(0);
		}
		// One that was held before and marked still has no place.
		sqlx::query(
			"INSERT INTO galaxy.held_message AS t
				(id, reason, system_address, system_name, station_id, message)
			SELECT DISTINCT ON (message) md5(message)::uuid, *
			FROM unnest($1::text[], $2::bigint[], $3::text[], $4::bigint[], $5::text[])
				AS s (reason, system_address, system_name, station_id, message)
			ON CONFLICT (id) DO UPDATE SET is_ready = false WHERE t.is_ready",
		)
		.bind(waits.iter().map(|wait| wait.reason).collect::<Vec<_>>())
		.bind(waits.iter().map(|wait| wait.system).collect::<Vec<_>>())
		.bind(
			waits
				.iter()
				.map(|wait| wait.name.as_deref())
				.collect::<Vec<_>>(),
		)
		.bind(waits.iter().map(|wait| wait.station).collect::<Vec<_>>())
		.bind(&messages)
		.execute(&mut self.db)
		.await?;
		Ok(waits.len() as u64)
	}

	/// Merges the held messages whose place is stored by now. The caller has the
	/// lock.
	pub(super) async fn merge_held(&mut self) -> Result<Written> {
		let mut written = Written::default();
		loop {
			let (ids, messages): (Vec<String>, Vec<String>) = sqlx::query_as(
				"SELECT id::text, message FROM galaxy.held_message \
				WHERE is_ready LIMIT $1",
			)
			.bind(PAGE)
			.fetch_all(&mut self.db)
			.await?
			.into_iter()
			.unzip();
			if ids.is_empty() {
				return Ok(written);
			}
			// Those that still have no place are held again, without the mark.
			let (merged, outcomes) = self.halves(&messages, eddn::read).await?;
			let done: Vec<_> = ids
				.into_iter()
				.zip(outcomes)
				.filter(|(_, outcome)| *outcome != Outcome::Held)
				.map(|(id, _)| id)
				.collect();
			sqlx::query("DELETE FROM galaxy.held_message WHERE id = ANY($1::text[]::uuid[])")
				.bind(&done)
				.execute(&mut self.db)
				.await?;
			written += Written {
				held: 0,
				released: done.len() as u64,
				..merged
			};
		}
	}

	/// Deletes messages that were held for too long, or that are too many. `held`
	/// is how many came since the last time.
	pub(super) async fn trim_held(&mut self, held: u64) -> Result<Written> {
		self.trim.held += held;
		let is_due = self
			.trim
			.last
			.is_none_or(|last| last.elapsed() > Duration::from_hours(1));
		if !is_due && self.trim.held < 1_000 {
			return Ok(Written::default());
		}
		let expired = sqlx::query(
			"DELETE FROM galaxy.held_message WHERE held_at < greatest(now() - make_interval(days => $1),
				(SELECT held_at FROM galaxy.held_message ORDER BY held_at DESC OFFSET $2 LIMIT 1))",
		)
		.bind(DAYS)
		.bind(ROWS - 1)
		.execute(&mut self.db)
		.await?
		.rows_affected();
		self.trim = Trim {
			last: Some(Instant::now()),
			held: 0,
		};
		Ok(Written {
			expired,
			..Written::default()
		})
	}
}
