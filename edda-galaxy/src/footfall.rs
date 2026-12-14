//! Reported footfall on landable planets, for nearest-target searches.
use crate::{Patch, id};
use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use std::sync::Once;

/// Observations older than this are neither stored nor kept.
const RETENTION: TimeDelta = TimeDelta::days(180);
/// Expired rows removed by one write. A write adds at most one row, so any
/// limit above one works off a backlog.
const PRUNE_LIMIT: i64 = 4;
/// Every system lies well within this distance of Sol on each axis. A `GiST`
/// index rejects extreme coordinates, and that database error would stop the
/// worker at the same message after every restart.
const MAX_COORDINATE_LY: f64 = 1e6;

struct Observation<'a> {
	system_address: &'a str,
	body_id: &'a str,
	observed_at: DateTime<Utc>,
	state: State,
}

enum State {
	Footfalled,
	NotReported {
		position: [f64; 3],
		distance_to_arrival_ls: Option<f64>,
		was_discovered: Option<bool>,
		was_mapped: Option<bool>,
	},
}

/// Read the footfall report of a landable planet. A missing flag is unknown,
/// not `false`.
fn state(message: &Value, position: &Value) -> Option<State> {
	if message["Landable"] != true || !message["PlanetClass"].is_string() {
		return None;
	}
	if message["WasFootfalled"].as_bool()? {
		return Some(State::Footfalled);
	}
	let position = [
		position[0].as_f64()?,
		position[1].as_f64()?,
		position[2].as_f64()?,
	];
	if position.iter().any(|axis| axis.abs() > MAX_COORDINATE_LY) {
		return None;
	}
	Some(State::NotReported {
		position,
		distance_to_arrival_ls: message["DistanceFromArrivalLS"].as_f64(),
		was_discovered: message["WasDiscovered"].as_bool(),
		was_mapped: message["WasMapped"].as_bool(),
	})
}

/// Project a Live Scan and return whether it carried a footfall report. The
/// caller has checked the world and event.
pub(crate) async fn project_eddn(
	db: &mut PgConnection,
	message: &Value,
	patches: &[Patch],
	now: DateTime<Utc>,
) -> Result<bool> {
	let [system, body, ..] = patches else {
		return Ok(false);
	};
	if body.kind != "body" {
		return Ok(false);
	}
	let Some(state) = state(message, &system.data["coords"]) else {
		return Ok(false);
	};
	if crate::beyond_tolerance(&body.time, &crate::latest_observation_time(now)) {
		return Ok(false);
	}
	let observation = Observation {
		system_address: &system.key,
		body_id: &id(&body.data["bodyId"])?,
		observed_at: body.time.parse().context("invalid Scan observation time")?,
		state,
	};
	write(db, &observation, now).await?;
	Ok(true)
}

/// Project only the footfall report of an EDDN message that was ingested
/// before this projection existed, and return whether it carried one. Entities
/// and evidence are not written.
///
/// # Errors
/// Returns an error if the message's identity or observation fields are
/// invalid, or the database write fails.
pub async fn replay_footfall(db: &mut PgConnection, envelope: &Value) -> Result<bool> {
	let message = &envelope["message"];
	if message["event"] != "Scan" || crate::world(envelope) != "live" {
		return Ok(false);
	}
	let patches = crate::eddn_patches(envelope)?;
	let mut tx = db.begin().await?;
	let reported = project_eddn(&mut tx, message, &patches, Utc::now()).await?;
	tx.commit().await?;
	Ok(reported)
}

/// Record evidence of a footfall other than a Scan flag, such as an organic
/// sample taken on the surface. Marks an existing or new row as footfalled.
///
/// The caller must admit only Live observations and should run this in the
/// message's transaction. Observations outside the accepted time range and
/// bodies in populated systems are ignored, as for scans.
///
/// # Errors
/// Returns an error if the database write fails.
pub async fn mark_footfall(
	db: &mut PgConnection,
	system_address: u64,
	body_id: u64,
	observed_at: DateTime<Utc>,
) -> Result<()> {
	let observation = Observation {
		system_address: &system_address.to_string(),
		body_id: &body_id.to_string(),
		observed_at,
		state: State::Footfalled,
	};
	write(db, &observation, Utc::now()).await
}

async fn write(
	db: &mut PgConnection,
	observation: &Observation<'_>,
	now: DateTime<Utc>,
) -> Result<()> {
	let oldest = now - RETENTION;
	if observation.observed_at < oldest || observation.observed_at > now + TimeDelta::days(1) {
		return Ok(());
	}
	// Footfall reports in populated systems are unreliable, and their bodies
	// are not useful targets. The jsonpath matches only a positive number.
	let (installed, populated): (bool, bool) = sqlx::query_as(
		"SELECT to_regclass('edda_galaxy.body_footfall') IS NOT NULL, EXISTS (
			SELECT 1 FROM edda_galaxy.entity
			WHERE world='live' AND kind='system' AND key=$1 AND data @? '$.population ? (@ > 0)'
		 )",
	)
	.bind(observation.system_address)
	.fetch_one(&mut *db)
	.await?;
	if !installed {
		static WARNED: Once = Once::new();
		WARNED.call_once(|| {
			eprintln!(
				"warning: body footfall: table missing; run migrate (migration 0065). Projection continues"
			);
		});
		return Ok(());
	}
	if populated {
		// The row may predate the population report.
		sqlx::query(
			"DELETE FROM edda_galaxy.body_footfall
			 WHERE system_address=$1 AND body_id=$2::text::numeric",
		)
		.bind(observation.system_address)
		.bind(observation.body_id)
		.execute(db)
		.await?;
		return Ok(());
	}
	upsert(db, observation).await?;
	// Skipping rows locked by another writer keeps this free of lock waits.
	sqlx::query(
		"DELETE FROM edda_galaxy.body_footfall WHERE ctid = ANY(ARRAY(
			SELECT ctid FROM edda_galaxy.body_footfall
			WHERE observed_at < $1::text::timestamptz
			ORDER BY observed_at LIMIT $2 FOR UPDATE SKIP LOCKED
		 ))",
	)
	.bind(instant(oldest))
	.bind(PRUNE_LIMIT)
	.execute(db)
	.await?;
	Ok(())
}

async fn upsert(db: &mut PgConnection, observation: &Observation<'_>) -> Result<()> {
	let (position, distance_to_arrival_ls, was_discovered, was_mapped) = match observation.state {
		State::Footfalled => ([None; 3], None, None, None),
		State::NotReported {
			position,
			distance_to_arrival_ls,
			was_discovered,
			was_mapped,
		} => (
			position.map(Some),
			distance_to_arrival_ls,
			was_discovered,
			was_mapped,
		),
	};
	sqlx::query(include_str!("footfall.sql"))
		.bind(position[0])
		.bind(position[1])
		.bind(position[2])
		.bind(distance_to_arrival_ls)
		.bind(instant(observation.observed_at))
		.bind(matches!(observation.state, State::Footfalled))
		.bind(was_discovered)
		.bind(was_mapped)
		.bind(observation.system_address)
		.bind(observation.body_id)
		.execute(db)
		.await?;
	Ok(())
}

fn instant(at: DateTime<Utc>) -> String {
	at.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

#[cfg(test)]
mod tests;
