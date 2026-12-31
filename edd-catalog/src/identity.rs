//! Exact public identity binding and versioned coordinate/name reconciliation.
use crate::{catalog_generation, increment_catalog_generation};
use anyhow::{Context, Result, ensure};
use edd_domain::{BodyObservation, GameBodyId, PositionLy, SystemAddress, SystemObservation};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};

fn provider_key(value: &str) -> Result<String> {
	ensure!(
		!value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control),
		"invalid provider identity key"
	);
	Ok(format!("id:{value}"))
}
pub(crate) fn record_digest(kind: &str, scope: Option<i64>, value: &Value) -> Result<String> {
	Ok(format!(
		"{:x}",
		Sha256::digest(serde_json::to_vec(
			&json!({"entity_kind":kind,"system_scope":scope,"record":value})
		)?)
	))
}
pub(crate) async fn quarantine(
	db: &mut PgConnection,
	artifact: &str,
	kind: &str,
	system: Option<i64>,
	provider_id: Option<&str>,
	record: Value,
	reason: &str,
) -> Result<()> {
	let digest = record_digest(kind, system, &record)?;
	sqlx::query(
		"INSERT INTO edda_catalog.unresolved_public_entity(artifact_key,record_digest,\
		entity_kind,system_id,provider_id,normalized_record,reason) \
		SELECT $1,$2,$3,$4,$5,$6,$7 \
		WHERE NOT EXISTS(SELECT 1 FROM edda_catalog.unresolved_public_entity WHERE \
		artifact_key=$1 AND entity_kind=$3 AND coalesce(system_id,0)=coalesce($4,0) AND \
		pg_catalog.jsonb_hash_extended(normalized_record,\
		0)=pg_catalog.jsonb_hash_extended($6,0) AND normalized_record=$6) \
		ON CONFLICT DO NOTHING",
	)
	.bind(artifact)
	.bind(digest)
	.bind(kind)
	.bind(system)
	.bind(provider_id)
	.bind(sqlx::types::Json(record))
	.bind(reason)
	.execute(db)
	.await?;
	Ok(())
}
pub(crate) async fn resolve_quarantine(
	db: &mut PgConnection,
	artifact: &str,
	record: &Value,
	system: i64,
	body: Option<i64>,
) -> Result<()> {
	sqlx::query(
		"UPDATE edda_catalog.unresolved_public_entity \
		SET resolved_system_id=$1,resolved_body_id=$2 \
		WHERE artifact_key=$3 \
		AND (record_digest=$4 OR (entity_kind=$5 AND coalesce(system_id,0)=$6 AND \
		pg_catalog.jsonb_hash_extended(normalized_record,\
		0)=pg_catalog.jsonb_hash_extended($7,0) AND normalized_record=$7))",
	)
	.bind(system)
	.bind(body)
	.bind(artifact)
	.bind(record_digest(
		if body.is_some() { "body" } else { "system" },
		body.map(|_| system),
		record,
	)?)
	.bind(if body.is_some() { "body" } else { "system" })
	.bind(body.map_or(0, |_| system))
	.bind(record)
	.execute(db)
	.await?;
	Ok(())
}
pub(crate) async fn address(
	db: &mut PgConnection,
	system: &SystemObservation,
) -> Result<Option<SystemAddress>> {
	if system.system_address.is_some() {
		return Ok(system.system_address);
	}
	let Some(key) = system.provider_id.as_deref() else {
		return Ok(None);
	};
	let found: Option<String> = sqlx::query_scalar(
		"SELECT s.system_address::text \
		FROM edda_catalog.system_provider_alias a \
		JOIN edda_catalog.system_catalog s ON s.id=a.system_id \
		WHERE a.provider=$1 AND a.external_key=$2",
	)
	.bind(&system.provider)
	.bind(provider_key(key)?)
	.fetch_optional(db)
	.await?;
	found.map(|s| s.parse()).transpose()
}
fn decode_game_body_id(id: i64) -> Result<GameBodyId> {
	Ok(GameBodyId(
		u64::try_from(id).context("catalog game body ID must be non-negative")?,
	))
}

pub(crate) async fn game_body_id(
	db: &mut PgConnection,
	provider: &str,
	system: i64,
	body: &BodyObservation,
) -> Result<Option<GameBodyId>> {
	if body.game_body_id.is_some() {
		return Ok(body.game_body_id);
	}
	if let Some(address) = body.body_address {
		let found: Option<i64> = sqlx::query_scalar(
			"SELECT game_body_id FROM edda_catalog.body_catalog \
			WHERE system_id=$1 AND body_address=($2::text)::numeric",
		)
		.bind(system)
		.bind(address.to_string())
		.fetch_optional(&mut *db)
		.await?;
		if let Some(id) = found {
			return Ok(Some(decode_game_body_id(id)?));
		}
	}
	let key = if let Some(id) = body.provider_id.as_deref() {
		provider_key(id)?
	} else if let Some(id) = body.body_address {
		format!("id64:{id}")
	} else {
		return Ok(None);
	};
	let found: Option<i64> = sqlx::query_scalar(
		"SELECT b.game_body_id \
		FROM edda_catalog.body_provider_alias a \
		JOIN edda_catalog.body_catalog b ON b.id=a.body_id \
		WHERE a.provider=$1 AND a.system_id=$2 AND a.external_key=$3",
	)
	.bind(provider)
	.bind(system)
	.bind(key)
	.fetch_optional(db)
	.await?;
	found.map(decode_game_body_id).transpose()
}
pub(crate) async fn record_system(
	db: &mut PgConnection,
	artifact: &str,
	system_id: i64,
	s: &SystemObservation,
) -> Result<()> {
	let mut keys = vec![];
	if let Some(id) = s.system_address {
		keys.push(format!("id64:{id}"));
	}
	if let Some(id) = s.provider_id.as_deref() {
		keys.push(provider_key(id)?);
	}
	for key in keys {
		let bound: Option<i64> = sqlx::query_scalar(
			"INSERT INTO edda_catalog.system_provider_alias(provider,external_key,system_id,\
			first_artifact_key) \
			VALUES($1,$2,$3,$4) ON CONFLICT(provider,external_key) \
			DO UPDATE SET system_id=EXCLUDED.system_id \
			WHERE edda_catalog.system_provider_alias.system_id=EXCLUDED.system_id \
			RETURNING system_id",
		)
		.bind(&s.provider)
		.bind(key)
		.bind(system_id)
		.bind(artifact)
		.fetch_optional(&mut *db)
		.await?;
		ensure!(
			bound == Some(system_id),
			"provider system identity conflict; no fuzzy merge performed"
		);
	}
	sqlx::query(
		"INSERT INTO edda_catalog.system_identity_observation(artifact_key,system_id,\
		observed_name,provider_id,observed_at,x_ly,y_ly,z_ly) \
		VALUES($1,$2,$3,$4,($5::text)::timestamptz,$6,$7,$8) ON CONFLICT(artifact_key,\
		system_id) DO UPDATE \
		SET observed_name=EXCLUDED.observed_name,provider_id=EXCLUDED.provider_id,\
		observed_at=EXCLUDED.observed_at,x_ly=EXCLUDED.x_ly,y_ly=EXCLUDED.y_ly,\
		z_ly=EXCLUDED.z_ly,evidence_basis='normalized_public_source' \
		WHERE \
		edda_catalog.system_identity_observation.evidence_basis='legacy_public_projection'",
	)
	.bind(artifact)
	.bind(system_id)
	.bind(&s.name)
	.bind(&s.provider_id)
	.bind(&s.observed_at)
	.bind(s.position_ly.map(|p| p.x))
	.bind(s.position_ly.map(|p| p.y))
	.bind(s.position_ly.map(|p| p.z))
	.execute(&mut *db)
	.await?;
	Ok(())
}

pub(crate) async fn record_body(
	db: &mut PgConnection,
	artifact: &str,
	system: i64,
	body_id: i64,
	provider: &str,
	b: &BodyObservation,
) -> Result<()> {
	let mut keys = vec![];
	if let Some(id) = b.provider_id.as_deref() {
		keys.push(provider_key(id)?);
	}
	if let Some(id) = b.body_address {
		keys.push(format!("id64:{id}"));
	}
	for key in keys {
		let bound: Option<i64> = sqlx::query_scalar(
			"INSERT INTO edda_catalog.body_provider_alias(provider,system_id,external_key,\
			body_id,first_artifact_key) \
			VALUES($1,$2,$3,$4,$5) ON CONFLICT(provider,system_id,external_key) \
			DO UPDATE SET body_id=EXCLUDED.body_id \
			WHERE edda_catalog.body_provider_alias.body_id=EXCLUDED.body_id \
			RETURNING body_id",
		)
		.bind(provider)
		.bind(system)
		.bind(key)
		.bind(body_id)
		.bind(artifact)
		.fetch_optional(&mut *db)
		.await?;
		ensure!(
			bound == Some(body_id),
			"provider body identity conflict; no fuzzy merge performed"
		);
	}
	sqlx::query(
		"INSERT INTO edda_catalog.body_identity_observation(artifact_key,body_id,\
		observed_name,provider_id,observed_at) \
		VALUES($1,$2,$3,$4,($5::text)::timestamptz) \
		ON CONFLICT DO NOTHING",
	)
	.bind(artifact)
	.bind(body_id)
	.bind(&b.name)
	.bind(&b.provider_id)
	.bind(&b.observed_at)
	.execute(&mut *db)
	.await?;
	Ok(())
}
pub(crate) async fn project_system(
	db: &mut PgConnection,
	system: i64,
	generation: i64,
) -> Result<()> {
	sqlx::query(
		"UPDATE edda_catalog.system_catalog s \
		SET canonical_name=chosen.observed_name \
		FROM (SELECT o.observed_name FROM edda_read.active_system_identity_observation o \
		JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE o.system_id=$1 \
		ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key \
		DESC LIMIT 1) chosen WHERE s.id=$1",
	)
	.bind(system)
	.execute(&mut *db)
	.await?;
	sqlx::query(
		"UPDATE edda_catalog.body_catalog b \
		SET canonical_name=chosen.observed_name \
		FROM (SELECT DISTINCT ON(o.body_id) o.body_id,o.observed_name FROM \
		edda_read.active_body_identity_observation o JOIN edda_catalog.body_catalog b ON \
		b.id=o.body_id JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE \
		b.system_id=$1 ORDER BY o.body_id,o.observed_at DESC NULLS LAST,\
		a.source_snapshot_key DESC,o.artifact_key DESC) chosen \
		WHERE b.id=chosen.body_id",
	)
	.bind(system)
	.execute(&mut *db)
	.await?;
	reconcile_position(db, system, generation).await
}
pub(crate) async fn validate_selected_tree(db: &mut PgConnection, system: i64) -> Result<()> {
	let bytes: i64 = sqlx::query_scalar(
		"SELECT coalesce(sum(pg_column_size(o.source_parent_chain)),0)::bigint \
		FROM edda_catalog.body_catalog b \
		JOIN edda_read.latest_body_observation o ON o.body_id=b.id \
		WHERE b.system_id=$1",
	)
	.bind(system)
	.fetch_one(&mut *db)
	.await?;
	ensure!(
		bytes <= 64 * 1024 * 1024,
		"system parent evidence exceeds validation byte budget"
	);
	let rows = sqlx::query(
		"SELECT b.game_body_id,o.source_parent_chain \
		FROM edda_catalog.body_catalog b \
		JOIN edda_read.latest_body_observation o ON o.body_id=b.id \
		WHERE b.system_id=$1 LIMIT 100001",
	)
	.bind(system)
	.fetch_all(db)
	.await?;
	ensure!(
		rows.len() <= 100_000,
		"system tree exceeds configured validation bound"
	);
	let bodies = rows
		.into_iter()
		.map(|r| {
			Ok(BodyObservation {
				provider_id: None,
				game_body_id: Some(decode_game_body_id(r.get("game_body_id"))?),
				body_address: None,
				name: String::new(),
				body_type: None,
				sub_type: None,
				landable: None,
				arrival_distance_ls: None,
				surface_temperature_k: None,
				parents: r
					.get::<Option<Value>, _>("source_parent_chain")
					.map(serde_json::from_value)
					.transpose()?,
				material_percent: None,
				observed_at: None,
			})
		})
		.collect::<Result<Vec<_>>>()?;
	edd_domain::validate_body_tree(&bodies)?;
	Ok(())
}
async fn apply_position(
	db: &mut PgConnection,
	system: i64,
	artifact: &str,
	policy: &str,
	forced: bool,
	generation: i64,
	reason: &str,
) -> Result<()> {
	let new = sqlx::query(
		"SELECT x_ly,y_ly,z_ly \
		FROM edda_read.active_system_identity_observation \
		WHERE system_id=$1 AND artifact_key=$2 AND x_ly IS NOT NULL",
	)
	.bind(system)
	.bind(artifact)
	.fetch_optional(&mut *db)
	.await?
	.context("selected public source has no validated coordinates")?;
	let point = PositionLy {
		x: new.get("x_ly"),
		y: new.get("y_ly"),
		z: new.get("z_ly"),
	}
	.validate()?;
	let old =
		sqlx::query("SELECT x_ly,y_ly,z_ly FROM edda_catalog.system_positions WHERE system_id=$1")
			.bind(system)
			.fetch_optional(&mut *db)
			.await?
			.map(|r| PositionLy {
				x: r.get("x_ly"),
				y: r.get("y_ly"),
				z: r.get("z_ly"),
			});
	if old != Some(point) || forced {
		sqlx::query(
			"INSERT INTO edda_catalog.position_correction_audit(system_id,\
			selected_artifact_key,old_position,new_position,policy_version,reason,\
			catalog_generation) VALUES($1,$2,$3,$4,$5,$6,$7)",
		)
		.bind(system)
		.bind(artifact)
		.bind(old.map(|p| sqlx::types::Json(json!(p))))
		.bind(sqlx::types::Json(json!(point)))
		.bind(policy)
		.bind(reason)
		.bind(generation)
		.execute(&mut *db)
		.await?;
		sqlx::query(
			"INSERT INTO edda_catalog.system_positions \
			VALUES($1,$2,$3,$4) ON CONFLICT(system_id) DO UPDATE \
			SET x_ly=EXCLUDED.x_ly,y_ly=EXCLUDED.y_ly,z_ly=EXCLUDED.z_ly",
		)
		.bind(system)
		.bind(point.x)
		.bind(point.y)
		.bind(point.z)
		.execute(&mut *db)
		.await?;
	}
	sqlx::query(
		"INSERT INTO edda_catalog.position_selection(system_id,artifact_key,\
		policy_version,forced) \
		VALUES($1,$2,$3,$4) ON CONFLICT(system_id) DO UPDATE \
		SET artifact_key=EXCLUDED.artifact_key,policy_version=EXCLUDED.policy_version,\
		forced=EXCLUDED.forced",
	)
	.bind(system)
	.bind(artifact)
	.bind(policy)
	.bind(forced)
	.execute(&mut *db)
	.await?;
	Ok(())
}
async fn reconcile_position(db: &mut PgConnection, system: i64, generation: i64) -> Result<()> {
	// An operator preference cannot keep a projection invalidated by a parser fix.
	let forced: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM edda_catalog.position_selection s JOIN \
		edda_read.active_system_identity_observation o ON o.system_id=s.system_id AND \
		o.artifact_key=s.artifact_key WHERE s.system_id=$1 AND s.forced AND o.x_ly IS \
		NOT NULL)",
	)
	.bind(system)
	.fetch_one(&mut *db)
	.await?;
	if forced {
		return Ok(());
	}
	let artifact: Option<String> = sqlx::query_scalar(
		"SELECT o.artifact_key \
		FROM edda_read.active_system_identity_observation o \
		JOIN edda_catalog.source_artifact a USING(artifact_key) \
		WHERE o.system_id=$1 AND o.x_ly IS NOT NULL \
		ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key \
		DESC LIMIT 1",
	)
	.bind(system)
	.fetch_optional(&mut *db)
	.await?;
	if let Some(artifact) = artifact {
		apply_position(
			db,
			system,
			&artifact,
			SOURCE_POLICY,
			false,
			generation,
			"deterministic_public_source_selection",
		)
		.await?;
	} else {
		let evidence: Option<String> = sqlx::query_scalar(
			"SELECT o.artifact_key \
			FROM edda_read.active_system_identity_observation o \
			JOIN edda_catalog.source_artifact a USING(artifact_key) \
			WHERE o.system_id=$1 \
			ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key \
			DESC LIMIT 1",
		)
		.bind(system)
		.fetch_optional(&mut *db)
		.await?;
		if let Some(artifact) = evidence {
			sqlx::query(
				"INSERT INTO edda_catalog.position_correction_audit(system_id,\
				selected_artifact_key,old_position,new_position,policy_version,reason,\
				catalog_generation) \
				SELECT $1,$2,jsonb_build_object('x',x_ly,'y',y_ly,'z',z_ly),NULL,\
				'source-coordinate-v2','active_parser_coordinates_unknown',$3 \
				FROM edda_catalog.system_positions WHERE system_id=$1",
			)
			.bind(system)
			.bind(&artifact)
			.bind(generation)
			.execute(&mut *db)
			.await?;
			sqlx::query("DELETE FROM edda_catalog.system_positions WHERE system_id=$1")
				.bind(system)
				.execute(&mut *db)
				.await?;
			sqlx::query(
				"INSERT INTO edda_catalog.position_selection(system_id,artifact_key,\
				policy_version,forced) \
				VALUES($1,$2,'source-coordinate-v2',false) ON CONFLICT(system_id) \
				DO UPDATE SET artifact_key=EXCLUDED.artifact_key,\
				policy_version=EXCLUDED.policy_version,forced=false",
			)
			.bind(system)
			.bind(artifact)
			.execute(&mut *db)
			.await?;
		}
	}
	Ok(())
}
const OPERATOR_POLICY: &str = "operator-position-v1";
const SOURCE_POLICY: &str = "source-coordinate-v2";

/// Which source gives the position of a system from now on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PositionSelection {
	/// The game's number of the system.
	pub system_address: SystemAddress,
	/// The artifact that an operator chose, or `None` if the usual rule applies again.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub selected_artifact_key: Option<String>,
	/// The catalog generation after the change.
	pub catalog_generation: i64,
	/// The name of the rule that chose the position.
	pub policy_version: &'static str,
	/// True if an operator chose the position. A newer source then does not change it.
	pub forced: bool,
}

/// Makes a system take its position from a certain artifact, against the usual rule.
///
/// Usually the newest observation counts. An operator can use this if that one is wrong.
/// The position itself can't be given, only an artifact that has one. The choice holds
/// until [`resume_position_selection`], or until a newer normalizer revision replaces
/// that artifact.
///
/// `expected_generation` is the catalog generation that the operator looked at, and
/// `reason`, up to 500 bytes, is saved with the choice.
///
/// # Errors
///
/// Returns an error if the catalog has changed since, if the system is unknown, if the
/// artifact has no current position for it, if an argument is invalid, or if the database
/// fails.
pub async fn select_position(
	db: &mut PgConnection,
	address: SystemAddress,
	artifact: &str,
	expected_generation: i64,
	reason: &str,
) -> Result<PositionSelection> {
	ensure!(
		artifact.len() == 64 && artifact.bytes().all(|b| b.is_ascii_hexdigit()),
		"invalid source artifact key"
	);
	ensure!(
		!reason.trim().is_empty() && reason.len() <= 500,
		"correction requires a bounded reason"
	);
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut *tx)
		.await?;
	ensure!(
		catalog_generation(&mut tx).await? == expected_generation,
		"the catalog has changed since; run get-system again, and use the generation that it shows"
	);
	let next_generation = increment_catalog_generation(expected_generation)?;
	let system: i64 = sqlx::query_scalar(
		"SELECT id FROM edda_catalog.system_catalog \
		WHERE system_address=($1::text)::numeric",
	)
	.bind(address.to_string())
	.fetch_one(&mut *tx)
	.await?;
	apply_position(
		&mut tx,
		system,
		artifact,
		OPERATOR_POLICY,
		true,
		next_generation,
		reason,
	)
	.await?;
	sqlx::query("UPDATE edda_catalog.catalog_state SET generation=generation+1 WHERE singleton")
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(PositionSelection {
		system_address: address,
		selected_artifact_key: Some(artifact.to_owned()),
		catalog_generation: next_generation,
		policy_version: OPERATOR_POLICY,
		forced: true,
	})
}

/// Ends a choice of [`select_position`], so that the newest observation counts again.
///
/// # Errors
///
/// Returns an error if the catalog generation is no longer `expected_generation`, if the
/// system is unknown, or if the database fails.
pub async fn resume_position_selection(
	db: &mut PgConnection,
	address: SystemAddress,
	expected_generation: i64,
) -> Result<PositionSelection> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut *tx)
		.await?;
	ensure!(
		catalog_generation(&mut tx).await? == expected_generation,
		"the catalog has changed since; run get-system again, and use the generation that it shows"
	);
	let next_generation = increment_catalog_generation(expected_generation)?;
	let system: i64 = sqlx::query_scalar(
		"SELECT id FROM edda_catalog.system_catalog \
		WHERE system_address=($1::text)::numeric",
	)
	.bind(address.to_string())
	.fetch_one(&mut *tx)
	.await?;
	sqlx::query("UPDATE edda_catalog.position_selection SET forced=false WHERE system_id=$1")
		.bind(system)
		.execute(&mut *tx)
		.await?;
	reconcile_position(&mut tx, system, next_generation).await?;
	sqlx::query("UPDATE edda_catalog.catalog_state SET generation=generation+1 WHERE singleton")
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(PositionSelection {
		system_address: address,
		selected_artifact_key: None,
		catalog_generation: next_generation,
		policy_version: SOURCE_POLICY,
		forced: false,
	})
}

#[cfg(test)]
mod tests {
	use super::decode_game_body_id;
	use edd_domain::GameBodyId;

	#[test]
	fn catalog_game_body_id_preserves_nonnegative_values_and_rejects_negative_values() {
		assert_eq!(decode_game_body_id(0).unwrap(), GameBodyId(0));
		assert_eq!(
			decode_game_body_id(i64::MAX).unwrap(),
			GameBodyId(9_223_372_036_854_775_807)
		);
		assert_eq!(
			decode_game_body_id(-1).unwrap_err().to_string(),
			"catalog game body ID must be non-negative"
		);
	}
}
