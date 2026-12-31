//! The generations and their checkpoints.
use super::{absorb, budget, digest, migrations::Setup};
use crate::{GenerationPolicy, GenerationState, states::PayloadState};
use anyhow::{Context, Result, ensure};
use edd_commander_state::{Checkpoint, CheckpointBounds, Location};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row, postgres::PgRow};
use std::time::Instant;
use uuid::Uuid;

/// What the generations have to agree with.
pub(super) struct Expected<'a> {
	pub setup: Setup,
	/// `None` before [`Setup::GenerationLifecycle`].
	pub policy: Option<&'a GenerationPolicy>,
	pub bounds: &'a CheckpointBounds,
	/// The generation that the authority names.
	pub active_generation: Uuid,
	/// The last received record.
	pub through: u64,
	/// The prefix hash of that record.
	pub prefix_sha256: &'a str,
}

/// How many generations there are, by what is left of their checkpoints. Every one is
/// either resident, pruned or aborted.
pub(super) struct Counts {
	pub total: u32,
	/// Those that have the bytes of their checkpoint, or are still being built.
	pub resident: u32,
	pub pruned: u32,
	pub aborted: u32,
}

/// The parts of the queries here that depend on the setup, because two columns and one
/// state came later. The rest of each query is always the same.
struct SchemaSql {
	/// What is left of the bytes of a checkpoint.
	payload_state: &'static str,
	/// How many bytes the checkpoint has, or had before they were deleted.
	bytes_length: &'static str,
	generation_states: &'static str,
	payload_states: &'static str,
	/// The states in which a generation may have no checkpoint.
	states_without_checkpoint: &'static str,
}

impl SchemaSql {
	fn of(setup: Setup) -> Self {
		match setup {
			Setup::Basic | Setup::PhysicalRebind => Self {
				payload_state: "CASE WHEN c.generation_id IS NOT NULL \
					THEN 'resident'::pg_catalog.text END",
				bytes_length: "pg_catalog.octet_length(c.state_bytes)",
				generation_states: "'active','building','retired'",
				payload_states: "'resident','pruned'",
				states_without_checkpoint: "'building'",
			},
			Setup::GenerationLifecycle => Self {
				payload_state: "c.payload_state",
				bytes_length: "c.state_bytes_length",
				generation_states: "'active','building','retired'",
				payload_states: "'resident','pruned'",
				states_without_checkpoint: "'building'",
			},
			Setup::GenerationAbort | Setup::ParserUpgrade | Setup::SeveralCommanders => Self {
				payload_state: "c.payload_state",
				bytes_length: "c.state_bytes_length",
				generation_states: "'active','building','retired','aborted'",
				payload_states: "'resident','pruned','aborted'",
				states_without_checkpoint: "'building','aborted'",
			},
		}
	}
}

/// One generation, without its checkpoint.
struct Generation {
	id: String,
	state: GenerationState,
	parser_version: i32,
	reducer_version: i32,
}

/// What the database says about a checkpoint, without its bytes.
struct CheckpointRow {
	/// The last record that it has processed.
	through: u64,
	/// The prefix hash of that record.
	prefix_sha256: String,
	/// The digest of its bytes.
	state_sha256: String,
}

/// Where the commander was and when, which the database has in columns beside the bytes of
/// the checkpoint.
#[derive(PartialEq)]
struct Position {
	star_pos_ly: Option<Vec<f64>>,
	observed_at: Option<String>,
	received_at_unix: Option<String>,
}

impl Position {
	fn read(row: &PgRow) -> Self {
		Self {
			star_pos_ly: row.get("confirmed_position"),
			observed_at: row.get("observed_at"),
			received_at_unix: row.get("received_at_unix"),
		}
	}

	/// The columns that belong to a checkpoint with this location.
	fn of(location: Option<&Location>) -> Self {
		Self {
			star_pos_ly: location.map(|l| l.star_pos_ly.to_vec()),
			observed_at: location.and_then(|l| l.observed_at.clone()),
			received_at_unix: location.map(|l| l.received_at_unix.to_string()),
		}
	}

	fn is_valid(&self) -> bool {
		let coordinates_are_valid = self.star_pos_ly.as_ref().is_none_or(|position| {
			position.len() == 3 && position.iter().all(|v| v.is_finite() && v.abs() <= 1e9)
		});
		let observed_is_valid = self
			.observed_at
			.as_ref()
			.is_none_or(|text| text.len() <= 64 && !text.chars().any(char::is_control));
		// Only the usual way to write the number, without a plus sign or leading zeros.
		let received_is_valid = self
			.received_at_unix
			.as_ref()
			.is_none_or(|text| text.parse::<u64>().is_ok_and(|n| text == &n.to_string()));
		coordinates_are_valid
			&& observed_is_valid
			&& received_is_valid
			&& self.star_pos_ly.is_some() == self.received_at_unix.is_some()
			&& (self.star_pos_ly.is_some() || self.observed_at.is_none())
	}
}

/// Checks every generation and its checkpoint, and that exactly the generation in the
/// authority is active and has processed everything.
///
/// The result has a digest of them all. Which rows it covers, and in which order, is part
/// of the backup format.
pub(super) async fn check(
	db: &mut PgConnection,
	expected: &Expected<'_>,
	started: Instant,
	max_seconds: u32,
) -> Result<(Counts, String)> {
	let sql = SchemaSql::of(expected.setup);
	// This limits the number and the size of the checkpoints before anything reads one.
	let counts = count(db, expected, &sql).await?;
	let rows = read_rows(db, expected, &sql, &counts).await?;

	let mut hash = Sha256::new();
	hash.update(match expected.setup {
		Setup::Basic | Setup::PhysicalRebind => crate::identity::GENERATIONS_V1_DOMAIN,
		Setup::GenerationLifecycle => crate::identity::GENERATIONS_V2_DOMAIN,
		Setup::GenerationAbort | Setup::ParserUpgrade | Setup::SeveralCommanders => {
			crate::identity::GENERATIONS_V3_DOMAIN
		}
	});
	let mut active = 0u32;
	let mut checkpoints = 0u32;
	let mut resident_payloads = 0u32;
	for row in &rows {
		budget(started, max_seconds)?;
		absorb(&mut hash, &row.get::<Value, _>("generation"))?;
		let generation = Generation {
			state: row.try_get("state")?,
			id: row.get("id"),
			parser_version: row.get("parser_version"),
			reducer_version: row.get("reducer_version"),
		};
		if generation.state == GenerationState::Aborted {
			check_aborted(db, expected.setup, &generation).await?;
		}
		if !row.get::<bool, _>("checkpoint_present") {
			ensure!(
				generation.state == GenerationState::Building
					|| (expected.setup >= Setup::GenerationAbort
						&& generation.state == GenerationState::Aborted),
				"commander generation lacks a checkpoint"
			);
			continue;
		}

		let checkpoint = read_checkpoint(db, row, expected.through).await?;
		let checkpoint_hash: String = row.get("checkpoint_hash");
		ensure!(
			digest(&checkpoint_hash),
			"invalid bounded checkpoint metadata hash"
		);
		hash.update(checkpoint_hash.as_bytes());
		checkpoints += 1;
		let position = Position::read(row);
		ensure!(
			position.is_valid(),
			"invalid generation checkpoint typed metadata"
		);

		let payload: PayloadState = row.try_get("payload_state")?;
		match payload {
			PayloadState::Aborted => ensure!(
				expected.setup >= Setup::GenerationAbort
					&& generation.state == GenerationState::Aborted,
				"aborted checkpoint differs from terminal generation"
			),
			PayloadState::Pruned => check_pruned(db, expected.setup, &generation).await?,
			PayloadState::Resident => {
				resident_payloads += 1;
				ensure!(
					resident_payloads <= 4,
					"too many resident checkpoint payloads"
				);
				check_payload(db, expected.bounds, &generation, &checkpoint, &position).await?;
				if generation.state == GenerationState::Active {
					active += 1;
					check_active(expected, &generation, &checkpoint)?;
				}
			}
		}
	}

	let count: i64 =
		sqlx::query_scalar("SELECT pg_catalog.count(*) FROM edda_commander.checkpoint")
			.fetch_one(db)
			.await?;
	ensure!(
		active == 1 && count == i64::from(checkpoints),
		"commander checkpoint/generation inventory differs"
	);
	Ok((counts, format!("{:x}", hash.finalize())))
}

/// Counts the generations, and refuses too many, a checkpoint that is too large, and one
/// whose state does not fit that of its generation.
///
/// It reads no checkpoint. A generation that is being built counts as resident even
/// before it has one, because it will need the space.
async fn count(db: &mut PgConnection, expected: &Expected<'_>, sql: &SchemaSql) -> Result<Counts> {
	let SchemaSql {
		payload_state,
		bytes_length,
		generation_states,
		payload_states,
		states_without_checkpoint,
	} = sql;
	let row = sqlx::query(sqlx::AssertSqlSafe(format!(
		"SELECT pg_catalog.count(*) AS total,\
		pg_catalog.count(*) FILTER(WHERE \
			g.state IN('active','building') OR ({payload_state})='resident') AS resident,\
		pg_catalog.count(*) FILTER(WHERE ({payload_state})='pruned') AS pruned,\
		pg_catalog.count(*) FILTER(WHERE g.state='aborted') AS aborted,\
		pg_catalog.count(*) FILTER(WHERE c.state_bytes IS NOT NULL) AS blobs,\
		pg_catalog.count(*) FILTER(WHERE \
			g.state NOT IN({generation_states}) \
			OR (c.generation_id IS NULL AND g.state NOT IN({states_without_checkpoint})) \
			OR (c.generation_id IS NOT NULL AND (\
				({payload_state}) IS NULL \
				OR ({payload_state}) NOT IN({payload_states}) \
				OR ({bytes_length}) IS NULL \
				OR ({bytes_length}) NOT BETWEEN 2 AND $1 \
				OR (({payload_state})='resident' AND (\
					g.state='aborted' \
					OR c.state_bytes IS NULL \
					OR pg_catalog.octet_length(c.state_bytes) \
						IS DISTINCT FROM ({bytes_length}))) \
				OR (({payload_state})='pruned' AND (\
					g.state<>'retired' OR c.state_bytes IS NOT NULL)) \
				OR (({payload_state})='aborted' AND (\
					g.state<>'aborted' OR c.state_bytes IS NOT NULL)) \
				OR (g.state='aborted' AND ({payload_state})<>'aborted')\
			))) AS invalid \
		FROM edda_commander.generation g \
		LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id"
	)))
	.bind(i32::try_from(expected.bounds.max_bytes)?)
	.fetch_one(db)
	.await?;
	let counts = Counts {
		total: u32::try_from(row.get::<i64, _>("total"))?,
		resident: u32::try_from(row.get::<i64, _>("resident"))?,
		pruned: u32::try_from(row.get::<i64, _>("pruned"))?,
		aborted: u32::try_from(row.get::<i64, _>("aborted"))?,
	};
	let resident_limit = expected.policy.map_or(4, |policy| policy.resident_limit);
	ensure!(
		(1..=metadata_limit(expected)).contains(&counts.total)
			&& (1..=resident_limit).contains(&counts.resident)
			&& counts
				.resident
				.checked_add(counts.pruned)
				.and_then(|n| n.checked_add(counts.aborted))
				== Some(counts.total)
			&& (expected.setup >= Setup::GenerationAbort || counts.aborted == 0)
			&& row.get::<i64, _>("blobs") <= 4
			&& row.get::<i64, _>("invalid") == 0,
		"commander generation/payload inventory exceeds bounded policy"
	);
	Ok(counts)
}

/// How many generations there may be.
fn metadata_limit(expected: &Expected<'_>) -> u32 {
	expected.policy.map_or(4, |policy| policy.metadata_limit)
}

/// Every generation with what is known about its checkpoint, but without the bytes. The
/// database computes the digest of each checkpoint row, so that they need not be sent.
async fn read_rows(
	db: &mut PgConnection,
	expected: &Expected<'_>,
	sql: &SchemaSql,
	counts: &Counts,
) -> Result<Vec<PgRow>> {
	let payload_state = sql.payload_state;
	let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
		"SELECT g.id::pg_catalog.text,g.parser_version,g.reducer_version,g.state,\
		pg_catalog.to_jsonb(g) AS generation,\
		c.generation_id IS NOT NULL AS checkpoint_present,\
		({payload_state}) AS payload_state,\
		c.state_sha256,c.processed_through::pg_catalog.text,c.prefix_sha256,\
		c.confirmed_position,c.observed_at,c.received_at_unix::pg_catalog.text,\
		CASE WHEN c.generation_id IS NOT NULL \
			AND (c.state_bytes IS NULL OR pg_catalog.octet_length(c.state_bytes)<=$1) \
			THEN pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(\
				pg_catalog.to_jsonb(c)::pg_catalog.text,'UTF8')),'hex') \
			END AS checkpoint_hash \
		FROM edda_commander.generation g \
		LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id \
		ORDER BY g.id LIMIT 129"
	)))
	.bind(i32::try_from(expected.bounds.max_bytes)?)
	.fetch_all(db)
	.await?;
	ensure!(
		rows.len() == counts.total as usize && rows.len() <= metadata_limit(expected) as usize,
		"commander generation history differs from bounded inventory"
	);
	Ok(rows)
}

/// Refuses an aborted generation that something still uses.
async fn check_aborted(db: &mut PgConnection, setup: Setup, generation: &Generation) -> Result<()> {
	let referenced: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_commander.physical_rebind r WHERE \
			r.intent->'previous'->>'generation_id'=$1 OR \
			r.intent->'next'->>'generation_id'=$1) \
		OR EXISTS(SELECT 1 FROM edda_commander.progress WHERE \
			active_generation=$1::pg_catalog.uuid) \
		OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE \
			generation_id=$1::pg_catalog.uuid)",
	)
	.bind(&generation.id)
	.fetch_one(db)
	.await?;
	ensure!(
		setup >= Setup::GenerationAbort && !referenced,
		"aborted generation is unsupported or protected"
	);
	Ok(())
}

/// Reads how far a checkpoint has come, and checks that it belongs to this journal: that
/// it has the prefix hash which the index has for its last record.
async fn read_checkpoint(
	db: &mut PgConnection,
	row: &PgRow,
	received_through: u64,
) -> Result<CheckpointRow> {
	let checkpoint = CheckpointRow {
		through: row.get::<String, _>("processed_through").parse()?,
		prefix_sha256: row.get("prefix_sha256"),
		state_sha256: row.get("state_sha256"),
	};
	ensure!(
		checkpoint.through <= received_through && digest(&checkpoint.state_sha256),
		"invalid generation checkpoint prefix/hash"
	);
	let indexed_prefix = if checkpoint.through == 0 {
		"0".repeat(64)
	} else {
		sqlx::query_scalar(
			"SELECT prefix_sha256 FROM edda_commander.raw_index \
			WHERE source_sequence=$1::pg_catalog.text::pg_catalog.numeric",
		)
		.bind(checkpoint.through.to_string())
		.fetch_one(db)
		.await?
	};
	ensure!(
		checkpoint.prefix_sha256 == indexed_prefix,
		"generation raw prefix differs"
	);
	Ok(checkpoint)
}

/// Checks that the bytes of this checkpoint could be deleted: that its generation is
/// retired and no rebind or parser upgrade needs it.
async fn check_pruned(db: &mut PgConnection, setup: Setup, generation: &Generation) -> Result<()> {
	ensure!(
		setup >= Setup::GenerationLifecycle && generation.state == GenerationState::Retired,
		"only retired derived payloads may be pruned"
	);
	let referenced: bool = sqlx::query_scalar(if setup >= Setup::ParserUpgrade {
		"SELECT edda_commander.generation_operational_reference(\
		$1::pg_catalog.text::pg_catalog.uuid)"
	} else {
		"SELECT EXISTS(SELECT 1 FROM edda_commander.physical_rebind r WHERE \
		r.intent->'previous'->>'generation_id'=$1 OR \
		r.intent->'next'->>'generation_id'=$1)"
	})
	.bind(&generation.id)
	.fetch_one(db)
	.await?;
	ensure!(
		!referenced,
		"physical rebind proof references a pruned checkpoint"
	);
	Ok(())
}

/// Reads the bytes of a checkpoint, and compares what they say with its row.
async fn check_payload(
	db: &mut PgConnection,
	bounds: &CheckpointBounds,
	generation: &Generation,
	row: &CheckpointRow,
	position: &Position,
) -> Result<()> {
	let bytes: Option<Vec<u8>> = sqlx::query_scalar(
		"SELECT CASE WHEN pg_catalog.octet_length(state_bytes) BETWEEN 2 AND $2 \
		THEN state_bytes END FROM edda_commander.checkpoint \
		WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid",
	)
	.bind(&generation.id)
	.bind(i32::try_from(bounds.max_bytes)?)
	.fetch_one(db)
	.await?;
	let checkpoint = Checkpoint::decode(
		&bytes.context("resident checkpoint exceeds finite byte limit")?,
		&row.state_sha256,
		bounds,
	)?;
	ensure!(
		checkpoint.processed_through() == row.through
			&& checkpoint.parser_version() == u32::try_from(generation.parser_version)?,
		"commander checkpoint/parser prefix differs"
	);
	ensure!(
		*position == Position::of(checkpoint.situation().location()),
		"checkpoint typed interest differs from normalized state"
	);
	Ok(())
}

/// Checks that this program supports the active generation, that it is the one in the
/// authority, and that it has processed everything received.
fn check_active(
	expected: &Expected<'_>,
	generation: &Generation,
	checkpoint: &CheckpointRow,
) -> Result<()> {
	edd_commander_state::require_supported_versions(
		u32::try_from(generation.parser_version)?,
		u32::try_from(generation.reducer_version)?,
	)?;
	ensure!(
		generation.id == expected.active_generation.to_string()
			&& checkpoint.through == expected.through
			&& checkpoint.prefix_sha256 == expected.prefix_sha256,
		"active commander checkpoint is not caught up"
	);
	Ok(())
}
