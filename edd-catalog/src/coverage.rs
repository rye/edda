use anyhow::{Result, ensure};
use edd_domain::{DetailTier, SystemAddress, SystemObservation};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row, postgres::PgRow};

/// How much of a tier one source has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
enum Coverage {
	Complete,
	Partial,
	Unhydrated,
}

/// What one import can say about one tier of one system.
#[derive(Debug, PartialEq)]
pub(crate) struct CoverageDraft {
	tier: DetailTier,
	status: Coverage,
	fields: Value,
	reasons: Vec<&'static str>,
}
impl CoverageDraft {
	fn degrade(&mut self, reason: &'static str) {
		if self.status == Coverage::Complete {
			self.status = Coverage::Partial;
		}
		self.reasons.push(reason);
	}
	fn is_system(&self) -> bool {
		self.tier == DetailTier::SystemCoordinates
	}
}

/// The properties of an import that limit the coverage of all its systems.
pub(crate) struct ImportScope<'a> {
	pub(crate) tier: DetailTier,
	/// Sorted JSON list with `system`, `body` or both.
	pub(crate) families: &'a Value,
	/// The source had records that could not be normalized.
	pub(crate) quarantined: bool,
	/// The input is one part of a source that has not been read to its end.
	pub(crate) chunk: bool,
}
impl ImportScope<'_> {
	/// `unresolved_bodies` says that bodies without a game identity were left out of
	/// `system`.
	pub(crate) fn drafts(
		&self,
		system: &SystemObservation,
		unresolved_bodies: bool,
	) -> Result<Vec<CoverageDraft>> {
		let mut drafts = classify(system)?;
		drafts.retain(|draft| self.covers(draft));
		for draft in &mut drafts {
			if self.quarantined {
				draft.degrade("source_records_quarantined");
			}
			if self.chunk {
				draft.degrade("bounded_source_chunk");
			}
			if unresolved_bodies && !draft.is_system() {
				draft.degrade("unresolved_body_identity");
			}
		}
		Ok(drafts)
	}
	fn covers(&self, draft: &CoverageDraft) -> bool {
		let tier = match self.tier {
			DetailTier::SystemCoordinates => draft.is_system(),
			DetailTier::BodyDetails => draft.tier != DetailTier::BodyMaterials,
			DetailTier::BodyMaterials => true,
		};
		let family = if draft.is_system() { "system" } else { "body" };
		tier && self
			.families
			.as_array()
			.is_some_and(|families| families.iter().any(|f| f == family))
	}
}

/// Reads the current catalog generation.
///
/// The [crate page](crate#terms) says what it is for. This starts no transaction.
///
/// # Errors
///
/// Returns an error if it can't be read, for example because the schema is missing.
pub async fn catalog_generation(db: &mut PgConnection) -> Result<i64> {
	Ok(
		sqlx::query_scalar("SELECT generation FROM edda_catalog.catalog_state WHERE singleton")
			.fetch_one(db)
			.await?,
	)
}

fn classify(system: &SystemObservation) -> Result<Vec<CoverageDraft>> {
	let located = system.position_ly.is_some();
	let mut drafts = vec![CoverageDraft {
		tier: DetailTier::SystemCoordinates,
		status: if located {
			Coverage::Complete
		} else {
			Coverage::Unhydrated
		},
		fields: json!(["public_identity", "coordinates"]),
		reasons: if located {
			vec![]
		} else {
			vec!["source_coordinates_unknown"]
		},
	}];
	let Some(bodies) = &system.bodies else {
		for tier in [DetailTier::BodyDetails, DetailTier::BodyMaterials] {
			drafts.push(CoverageDraft {
				tier,
				status: Coverage::Unhydrated,
				fields: json!([]),
				reasons: vec!["source_body_list_unknown"],
			});
		}
		return Ok(drafts);
	};
	let tree = edd_domain::validate_body_tree(bodies)?;
	let mut details = vec![];
	let mut materials = vec![];
	if tree.unresolved_parents > 0 {
		details.push("unresolved_parent_identity");
	}
	if tree.unknown_parent_lists > 0 {
		details.push("source_parent_chain_unknown");
	}
	if bodies.iter().any(|b| {
		b.body_type.is_none()
			|| b.sub_type.is_none()
			|| b.landable.is_none()
			|| b.arrival_distance_ls.is_none()
			|| b.surface_temperature_k.is_none()
	}) {
		details.push("source_attributes_unknown");
	}
	if bodies.iter().any(|b| b.material_percent.is_none()) {
		materials.push("source_material_fields_unknown");
	}
	if bodies
		.iter()
		.filter_map(|b| b.material_percent.as_ref())
		.flat_map(|m| m.keys())
		.any(|key| edd_domain::MaterialKey::new(key).is_ok_and(|k| k.raw_grade().is_none()))
	{
		materials.push("unresolved_material_keys");
	}
	drafts.push(CoverageDraft {
		tier: DetailTier::BodyDetails,
		status: if details.is_empty() {
			Coverage::Complete
		} else {
			Coverage::Partial
		},
		fields: json!([
			"body_identity",
			"name",
			"body_type",
			"sub_type",
			"landability",
			"arrival_distance_ls",
			"temperature_k",
			"parent_chain"
		]),
		reasons: details,
	});
	drafts.push(CoverageDraft {
		tier: DetailTier::BodyMaterials,
		status: if materials.is_empty() {
			Coverage::Complete
		} else {
			Coverage::Partial
		},
		fields: json!(["raw_material_composition"]),
		reasons: materials,
	});
	Ok(drafts)
}

pub(crate) async fn record(
	db: &mut PgConnection,
	artifact: &str,
	system: i64,
	generation: i64,
	position_observed_at: Option<&str>,
	drafts: Vec<CoverageDraft>,
	source_quarantined: bool,
) -> Result<()> {
	for CoverageDraft {
		tier,
		status,
		fields,
		reasons,
	} in drafts
	{
		sqlx::query(
			"INSERT INTO edda_catalog.source_system_coverage(artifact_key,system_id,tier,\
			status,fields,reasons,selection_policy,completed_at,retained_generation,\
			earliest_observed_at,latest_observed_at,unknown_observation_times) \
			SELECT $1,$2,$3,$4,$5,$6,'exact-source-system-fields-v1',clock_timestamp(),$7,\
			CASE WHEN $3='system_coordinates' THEN ($8::text)::timestamptz ELSE \
			min(o.observed_at) END,CASE WHEN $3='system_coordinates' THEN \
			($8::text)::timestamptz ELSE max(o.observed_at) END,CASE WHEN \
			$3='system_coordinates' THEN CASE WHEN $8::text IS NULL THEN 1 ELSE 0 END ELSE \
			count(*) FILTER(WHERE o.observed_at IS NULL) END \
			FROM edda_catalog.body_catalog b \
			JOIN edda_catalog.body_observation o ON o.body_id=b.id \
			WHERE b.system_id=$2 \
			AND o.artifact_key=$1 ON CONFLICT(artifact_key,system_id,tier) \
			DO UPDATE \
			SET status=EXCLUDED.status,fields=EXCLUDED.fields,reasons=EXCLUDED.reasons,\
			selection_policy=EXCLUDED.selection_policy,completed_at=EXCLUDED.completed_at,\
			retained_generation=EXCLUDED.retained_generation,\
			earliest_observed_at=EXCLUDED.earliest_observed_at,\
			latest_observed_at=EXCLUDED.latest_observed_at,\
			unknown_observation_times=EXCLUDED.unknown_observation_times",
		)
		.bind(artifact)
		.bind(system)
		.bind(tier.as_str())
		.bind(status)
		.bind(sqlx::types::Json(fields))
		.bind(sqlx::types::Json(reasons))
		.bind(generation)
		.bind(position_observed_at)
		.execute(&mut *db)
		.await?;
		if source_quarantined {
			sqlx::query(
				"UPDATE edda_catalog.source_system_coverage \
				SET unknown_observation_times=greatest(1,unknown_observation_times) \
				WHERE artifact_key=$1 AND system_id=$2 AND tier=$3",
			)
			.bind(artifact)
			.bind(system)
			.bind(tier.as_str())
			.execute(&mut *db)
			.await?;
		}
	}
	Ok(())
}

/// Reads what each artifact gave for a system, as JSON.
///
/// `limit` is the most entries to return, from 1 to 100. An entry of `source_tiers` is
/// about one artifact and one tier. Its `status` is one of these:
///
/// - `complete`: the source stated each field that belongs to this tier. It does not mean
///   that the source knows all bodies of the system.
/// - `partial`: something is missing or uncertain, and `reasons` says what.
/// - `unhydrated`: the source had nothing for this tier.
/// - `evicted`: the details were imported and later deleted to save space.
///
/// Its `projection_status` is `superseded` if a newer normalizer revision of the same
/// source data has replaced it.
///
/// The `status` of the whole answer is `unhydrated` if there are no entries, and
/// otherwise `partial`. It is never `complete`. A system that the catalog does not know
/// is `unhydrated` too.
///
/// # Errors
///
/// Returns an error if `limit` is out of range, if the connection is inside a
/// transaction, or if the database fails.
pub async fn coverage_for_system(
	db: &mut PgConnection,
	address: SystemAddress,
	limit: u32,
) -> Result<Value> {
	ensure!((1..=100).contains(&limit), "coverage limit must be 1..100");
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL TIME ZONE 'UTC'")
		.execute(&mut *tx)
		.await?;
	let generation = catalog_generation(&mut tx).await?;
	let rows = sqlx::query(
		"SELECT c.*,c.completed_at::text AS completion_time,c.earliest_observed_at::text \
		AS first_observation,c.latest_observed_at::text AS last_observation,a.provider,\
		a.source_sha256,a.normalizer_revision,CASE WHEN p.active_revision IS NULL THEN \
		'legacy' WHEN p.active_revision=a.normalizer_revision THEN 'active' ELSE \
		'superseded' END AS projection_status \
		FROM edda_catalog.source_system_coverage c \
		JOIN edda_catalog.system_catalog s ON s.id=c.system_id \
		JOIN edda_catalog.source_artifact a USING(artifact_key) \
		LEFT JOIN edda_catalog.source_projection_activation p ON p.provider=a.provider \
		AND p.source_snapshot_key=a.source_snapshot_key \
		AND p.system_id=c.system_id \
		AND p.family=CASE WHEN c.tier='system_coordinates' THEN 'system' ELSE 'body' END \
		WHERE s.system_address=($1::text)::numeric \
		ORDER BY a.provider,c.artifact_key,c.tier LIMIT $2",
	)
	.bind(address.to_string())
	.bind(i64::from(limit) + 1)
	.fetch_all(&mut *tx)
	.await?;
	let truncated = rows.len() > limit as usize;
	let entries: Vec<Value> = rows
		.into_iter()
		.take(limit as usize)
		.map(|row| source_tier(address, &row))
		.collect();
	tx.commit().await?;
	let status = if entries.is_empty() {
		"unhydrated"
	} else {
		"partial"
	};
	Ok(json!({
		"system_address": address,
		"catalog_generation": generation,
		"status": status,
		"source_tiers": entries,
		"has_more": truncated,
		"interpretation": "complete applies only to declared fields from this source's explicit \
			system scope; no regional completeness or game-wide absence claim",
	}))
}

/// What one source says about a system in one tier.
fn source_tier(address: SystemAddress, row: &PgRow) -> Value {
	json!({
		"artifact_key": row.get::<String, _>("artifact_key"),
		"provider": row.get::<String, _>("provider"),
		"snapshot": row.get::<String, _>("source_sha256"),
		"scope": {"kind": "explicit_system", "system_address": address},
		"tier": row.get::<String, _>("tier"),
		"status": row.get::<String, _>("status"),
		"fields": row.get::<Value, _>("fields"),
		"reasons": row.get::<Value, _>("reasons"),
		"selection_policy": row.get::<String, _>("selection_policy"),
		"normalizer_revision": row.get::<i32, _>("normalizer_revision"),
		"projection_status": row.get::<String, _>("projection_status"),
		"retained_generation": row.get::<i64, _>("retained_generation"),
		"completed_at": row.get::<Option<String>, _>("completion_time"),
		"earliest_observed_at": row.get::<Option<String>, _>("first_observation"),
		"latest_observed_at": row.get::<Option<String>, _>("last_observation"),
		"unknown_observation_times": row.get::<i64, _>("unknown_observation_times"),
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	fn system(bodies: &Value) -> SystemObservation {
		serde_json::from_value(json!({
			"provider": "spansh",
			"system_address": "42",
			"name": "Synthetic",
			"position_ly": {"x": 0.0, "y": 0.0, "z": 0.0},
			"bodies": bodies,
		}))
		.unwrap()
	}
	fn complete_body() -> Value {
		json!([{
			"game_body_id": 1,
			"name": "Synthetic 1",
			"body_type": "Planet",
			"sub_type": "Rocky body",
			"landable": true,
			"arrival_distance_ls": 10.0,
			"surface_temperature_k": 200.0,
			"parents": [],
			"material_percent": {"iron": 20.0},
		}])
	}
	fn summary(
		scope: &ImportScope<'_>,
		system: &SystemObservation,
		unresolved_bodies: bool,
	) -> Vec<(DetailTier, Coverage, Vec<&'static str>)> {
		scope
			.drafts(system, unresolved_bodies)
			.unwrap()
			.into_iter()
			.map(|draft| (draft.tier, draft.status, draft.reasons))
			.collect()
	}

	#[test]
	fn a_whole_source_leaves_complete_tiers_complete() {
		let scope = ImportScope {
			tier: DetailTier::BodyMaterials,
			families: &json!(["body", "system"]),
			quarantined: false,
			chunk: false,
		};
		assert_eq!(
			summary(&scope, &system(&complete_body()), false),
			[
				(DetailTier::SystemCoordinates, Coverage::Complete, vec![]),
				(DetailTier::BodyDetails, Coverage::Complete, vec![]),
				(DetailTier::BodyMaterials, Coverage::Complete, vec![]),
			]
		);
		assert_eq!(
			summary(&scope, &system(&complete_body()), true),
			[
				(DetailTier::SystemCoordinates, Coverage::Complete, vec![]),
				(
					DetailTier::BodyDetails,
					Coverage::Partial,
					vec!["unresolved_body_identity"]
				),
				(
					DetailTier::BodyMaterials,
					Coverage::Partial,
					vec!["unresolved_body_identity"]
				),
			]
		);
	}

	#[test]
	fn reasons_add_up_and_never_raise_an_unhydrated_tier() {
		let scope = ImportScope {
			tier: DetailTier::BodyDetails,
			families: &json!(["body", "system"]),
			quarantined: true,
			chunk: true,
		};
		assert_eq!(
			summary(&scope, &system(&Value::Null), false),
			[
				(
					DetailTier::SystemCoordinates,
					Coverage::Partial,
					vec!["source_records_quarantined", "bounded_source_chunk"]
				),
				(
					DetailTier::BodyDetails,
					Coverage::Unhydrated,
					vec![
						"source_body_list_unknown",
						"source_records_quarantined",
						"bounded_source_chunk"
					]
				),
			]
		);
	}

	#[test]
	fn tier_and_families_select_the_drafts() {
		let system = system(&complete_body());
		for (tier, families, expected) in [
			(
				DetailTier::SystemCoordinates,
				json!(["body", "system"]),
				vec!["system_coordinates"],
			),
			(
				DetailTier::BodyMaterials,
				json!(["system"]),
				vec!["system_coordinates"],
			),
			(
				DetailTier::BodyDetails,
				json!(["body"]),
				vec!["body_details"],
			),
			(DetailTier::SystemCoordinates, json!(["body"]), vec![]),
		] {
			let scope = ImportScope {
				tier,
				families: &families,
				quarantined: false,
				chunk: false,
			};
			let tiers = summary(&scope, &system, false)
				.into_iter()
				.map(|(tier, ..)| tier.as_str())
				.collect::<Vec<_>>();
			assert_eq!(tiers, expected);
		}
	}
}
