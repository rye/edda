use crate::{GenerationState, read_profile, repository::lock, states::PayloadState};
use anyhow::{Context, Result, ensure};
use edd_commander_state::{Checkpoint, CheckpointBounds};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
/// Like [`save_checkpoint`], but only for versions that this program supports.
///
/// # Errors
///
/// Returns an error if the checkpoint cannot be encoded or stored, or the database rejects
/// its generation or prefix.
pub async fn save_runtime_checkpoint(
	db: &mut PgConnection,
	generation: uuid::Uuid,
	previous: u64,
	prefix_sha256: &str,
	checkpoint: &Checkpoint,
	bounds: &CheckpointBounds,
) -> Result<Value> {
	edd_commander_state::require_supported_versions(
		checkpoint.parser_version(),
		edd_commander_state::REDUCER_VERSION,
	)?;
	save_checkpoint(db, generation, previous, prefix_sha256, checkpoint, bounds).await
}
#[derive(Debug)]
pub struct RuntimeContext {
	pub checkpoint: Checkpoint,
	pub received_through: u64,
	pub transport_gap: bool,
}
/// Reads the active checkpoint, or `None` if no generation is active.
///
/// # Errors
///
/// Returns an error if the checkpoint is unavailable, violates its bounds, or cannot be read
/// or decoded.
pub async fn read_runtime_context(
	db: &mut PgConnection,
	bounds: &CheckpointBounds,
) -> Result<Option<RuntimeContext>> {
	let Some(row)=sqlx::query("SELECT parser_version,reducer_version,processed_through::pg_catalog.text,received_through::pg_catalog.text,transport_gap,CASE WHEN pg_catalog.octet_length(state_bytes)<=$1 THEN state_bytes END AS state_bytes,state_sha256 FROM edda_commander.active_context").bind(i32::try_from(bounds.max_bytes)?).fetch_optional(db).await? else{return Ok(None)};
	edd_commander_state::require_supported_versions(
		u32::try_from(row.get::<i32, _>("parser_version"))?,
		u32::try_from(row.get::<i32, _>("reducer_version"))?,
	)?;
	let bytes = row
		.try_get::<Option<Vec<u8>>, _>("state_bytes")?
		.context("active checkpoint is missing or exceeds configured byte bound")?;
	let checkpoint = Checkpoint::decode(&bytes, &row.get::<String, _>("state_sha256"), bounds)?;
	ensure!(
		checkpoint.parser_version() == u32::try_from(row.get::<i32, _>("parser_version"))?
			&& checkpoint.processed_through()
				== row.get::<String, _>("processed_through").parse::<u64>()?,
		"active runtime checkpoint metadata differs from supported state"
	);
	Ok(Some(RuntimeContext {
		checkpoint,
		received_through: row.get::<String, _>("received_through").parse()?,
		transport_gap: row.get("transport_gap"),
	}))
}

/// Creates a generation for a version of the parser and of the reducer.
///
/// # Errors
///
/// Returns an error if the database rejects or cannot create the requested generation.
pub async fn new_generation(
	db: &mut PgConnection,
	parser: u32,
	reducer: u32,
) -> Result<uuid::Uuid> {
	ensure!(
		(1..=65535).contains(&parser) && (1..=65535).contains(&reducer),
		"parser/reducer version outside finite declared range"
	);
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let result = sqlx::query_scalar::<_, String>(
		"SELECT edda_commander.new_generation($1,$2)::pg_catalog.text",
	)
	.bind(i32::try_from(parser)?)
	.bind(i32::try_from(reducer)?)
	.fetch_one(&mut *tx)
	.await;
	match result {
		Ok(id) => {
			tx.commit().await?;
			Ok(id.parse()?)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error.into())
		}
	}
}
/// Saves the next checkpoint of a generation, if the stored one ends at `previous`.
///
/// # Errors
///
/// Returns an error if the checkpoint cannot be encoded or stored, or the database rejects
/// its generation or prefix.
pub async fn save_checkpoint(
	db: &mut PgConnection,
	generation: uuid::Uuid,
	previous: u64,
	prefix_sha256: &str,
	checkpoint: &Checkpoint,
	bounds: &CheckpointBounds,
) -> Result<Value> {
	let bytes = checkpoint.encode(bounds)?;
	let interest = match checkpoint.situation().location() {
		None => json!({"confirmed_position":null,"observed_at":null,"received_at_unix":null}),
		Some(location) => {
			json!({"confirmed_position":{"x":location.star_pos_ly[0],"y":location.star_pos_ly[1],"z":location.star_pos_ly[2]},"observed_at":location.observed_at,"received_at_unix":location.received_at_unix.to_string()})
		}
	};
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	// Bind the declared parser version as well as the applied-prefix CAS. SQL
	// protects scope/bounds; trusted Rust remains the checkpoint semantics authority.
	let result=sqlx::query_scalar("SELECT edda_commander.save_checkpoint($1::pg_catalog.text::pg_catalog.uuid,$2::pg_catalog.text::pg_catalog.numeric,$3::pg_catalog.text::pg_catalog.numeric,$4,$5,$6,$7,$8)").bind(generation.to_string()).bind(previous.to_string()).bind(checkpoint.processed_through().to_string()).bind(prefix_sha256).bind(bytes).bind(interest).bind(i32::try_from(checkpoint.parser_version())?).bind(i32::try_from(edd_commander_state::REDUCER_VERSION)?).fetch_one(&mut *tx).await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error.into())
		}
	}
}
#[derive(Debug)]
pub struct GenerationCheckpoint {
	pub id: uuid::Uuid,
	pub parser_version: u32,
	pub reducer_version: u32,
	pub state: GenerationState,
	pub prefix_sha256: String,
	pub checkpoint: Checkpoint,
}
/// Offline operator/rebuild port; service readers receive only the active view.
///
/// # Errors
///
/// Returns an error if the checkpoint is unavailable, violates its bounds, or cannot be read
/// or decoded.
pub async fn read_generation(
	db: &mut PgConnection,
	generation: uuid::Uuid,
) -> Result<Option<GenerationCheckpoint>> {
	let profile = read_profile(db).await?;
	let row=sqlx::query("SELECT g.id::pg_catalog.text,g.parser_version,g.reducer_version,g.state,c.processed_through::pg_catalog.text,c.prefix_sha256,CASE WHEN pg_catalog.octet_length(c.state_bytes)<=$2 THEN c.state_bytes END AS state_bytes,c.state_bytes IS NOT NULL AS has_bytes,CASE WHEN c.state_bytes IS NULL THEN pg_catalog.to_jsonb(c)->>'payload_state' ELSE 'resident' END AS payload_state,c.state_sha256 FROM edda_commander.generation g LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE g.id=$1::pg_catalog.text::pg_catalog.uuid").bind(generation.to_string()).bind(i32::try_from(profile.checkpoint.max_bytes)?).fetch_one(db).await?;
	let bytes: Option<Vec<u8>> = row.get("state_bytes");
	let state: GenerationState = row.try_get("state")?;
	ensure!(
		state != GenerationState::Aborted,
		"building generation was explicitly aborted; retained identity cannot be resumed"
	);
	let Some(bytes) = bytes else {
		ensure!(
			!row.get::<bool, _>("has_bytes"),
			"checkpoint exceeds configured byte bound"
		);
		ensure!(
			row.try_get::<Option<PayloadState>, _>("payload_state")? != Some(PayloadState::Pruned),
			"retired checkpoint payload was explicitly pruned; retained raw remains replay input"
		);
		ensure!(
			state == GenerationState::Building
				&& row.get::<Option<String>, _>("state_sha256").is_none(),
			"generation is missing its resident checkpoint"
		);
		return Ok(None);
	};
	let hash: String = row.get("state_sha256");
	let checkpoint = Checkpoint::decode(&bytes, &hash, &profile.checkpoint)?;
	let parser = u32::try_from(row.get::<i32, _>("parser_version"))?;
	ensure!(
		checkpoint.parser_version() == parser
			&& checkpoint.processed_through()
				== row.get::<String, _>("processed_through").parse::<u64>()?,
		"checkpoint normalized metadata differs from its declared prefix/version"
	);
	Ok(Some(GenerationCheckpoint {
		id: row.get::<String, _>("id").parse()?,
		parser_version: parser,
		reducer_version: u32::try_from(row.get::<i32, _>("reducer_version"))?,
		state,
		prefix_sha256: row.get("prefix_sha256"),
		checkpoint,
	}))
}
async fn activate_inner(
	db: &mut PgConnection,
	generation: uuid::Uuid,
	expected: Option<uuid::Uuid>,
	require_runtime: bool,
) -> Result<Value> {
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let result=async {
    let checkpoint = read_generation(&mut tx, generation)
        .await?
        .context("generation has no valid checkpoint")?;
    if require_runtime {
        edd_commander_state::require_supported_versions(checkpoint.parser_version, checkpoint.reducer_version)?;
    }
    let value = sqlx::query_scalar(
        "SELECT edda_commander.activate_generation($1::pg_catalog.text::pg_catalog.uuid,$2::pg_catalog.text::pg_catalog.uuid)",
    )
    .bind(generation.to_string())
    .bind(expected.map(|id| id.to_string()))
    .fetch_one(&mut *tx)
    .await?;
    Ok::<Value,anyhow::Error>(value)
    }.await;
	match result {
		Ok(value) => {
			tx.commit().await?;
			Ok(value)
		}
		Err(error) => {
			tx.rollback().await?;
			Err(error)
		}
	}
}

/// Makes a generation the active one, if `expected` is still active.
///
/// # Errors
///
/// Returns an error if the requested generation cannot be activated with the current
/// checkpoint or database state.
pub async fn activate_generation(
	db: &mut PgConnection,
	generation: uuid::Uuid,
	expected: Option<uuid::Uuid>,
) -> Result<Value> {
	activate_inner(db, generation, expected, false).await
}
/// Like [`activate_generation`], but only for versions that this program supports.
///
/// # Errors
///
/// Returns an error if the requested generation cannot be activated with the current
/// checkpoint or database state.
pub async fn activate_runtime_generation(
	db: &mut PgConnection,
	generation: uuid::Uuid,
	expected: Option<uuid::Uuid>,
) -> Result<Value> {
	activate_inner(db, generation, expected, true).await
}
