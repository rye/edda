//! Finds systems and bodies in the material catalog, with the sources of what it says.
//!
//! - [`resolve_system`] finds the system that a name, an address or a provider's ID
//!   means.
//! - [`read_system`] and [`read_body`] return what the catalog knows, as JSON for a
//!   client.
//! - [`read_route_body_lists`] returns the bodies of a few systems at once.
//!
//! Each call reads one state of the catalog, and starts its own transaction. The
//! connection must not be inside one already. Times in the answers are in UTC, in
//! PostgreSQL's text form.
use crate::catalog_generation;
use anyhow::{Context, Result, ensure};
use edd_domain::{GameBodyId, PositionLy, SystemAddress};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{Connection, PgConnection, Postgres, Row, Transaction};

/// How a caller names a system.
///
/// In JSON the field `kind` is `address`, `name` or `provider`, beside the other fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SystemSelector {
	/// The system with this address.
	Address {
		/// The game's number of the system.
		system_address: SystemAddress,
	},
	/// The systems that have this name, or had it in some source.
	Name {
		/// The whole name, up to 512 bytes. Case is ignored.
		name: String,
	},
	/// The system that a provider knows by this ID.
	Provider {
		/// Either `edsm` or `spansh`.
		provider: String,
		/// `id:` with the provider's own ID, such as `id:4532`, or `id64:` with the
		/// game's number of the system, such as `id64:1419260217731`. Up to 260 bytes.
		external_key: String,
	},
}
impl SystemSelector {
	fn validate(&self) -> Result<()> {
		match self {
			Self::Address { .. } => {}
			Self::Name { name } => ensure!(
				!name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control),
				"invalid system name"
			),
			Self::Provider {
				provider,
				external_key,
			} => ensure!(
				matches!(provider.as_str(), "edsm" | "spansh")
					&& !external_key.is_empty()
					&& external_key.len() <= 260
					&& !external_key.chars().any(char::is_control),
				"invalid provider selector"
			),
		}
		Ok(())
	}
}
pub(crate) async fn transaction(db: &mut PgConnection) -> Result<Transaction<'_, Postgres>> {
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
	Ok(tx)
}
/// A system in the catalog that a selector fits.
#[derive(Debug, Serialize)]
pub struct SystemMatch {
	/// The number of the system in the catalog. It is not the game's.
	pub system_id: i64,
	/// The game's number of the system.
	pub system_address: SystemAddress,
	/// The name that the catalog prefers. It can differ from the one that was searched.
	pub name: String,
	/// The position of the system, or `None` if no source gave one.
	pub position_ly: Option<PositionLy>,
}

/// A record of a system whose game address the source did not state.
#[derive(Debug, Serialize)]
pub struct UnresolvedSource {
	/// The artifact that the record is from.
	pub artifact_key: String,
	/// The source, `edsm` or `spansh`.
	pub provider: String,
	/// The ID of the system at that source, or `None` if the record has none.
	pub provider_id: Option<String>,
	/// The name in the record, or `None` if it has none.
	pub reported_name: Option<String>,
	/// A code that says what the record lacked, for example
	/// `unresolved_provider_system_identity`.
	pub reason: String,
}

/// What the catalog knows about a [`SystemSelector`].
#[derive(Debug)]
pub enum LookupOutcome {
	/// Exactly one system fits.
	Resolved(SystemMatch),
	/// The catalog has nothing that fits.
	NotFound,
	/// No system fits, but there are records of one that nobody could identify.
	Unresolved {
		/// The records, up to the limit of the call.
		sources: Vec<UnresolvedSource>,
		/// Whether there are more records.
		has_more: bool,
	},
	/// Several systems fit.
	Ambiguous {
		/// The systems, up to the limit of the call.
		alternatives: Vec<SystemMatch>,
		/// Whether there are more systems.
		has_more: bool,
	},
}

/// What [`resolve_system`] found.
#[derive(Debug)]
pub struct SystemLookup {
	/// The catalog generation that the answer is from.
	pub catalog_generation: i64,
	/// What was found.
	pub outcome: LookupOutcome,
}

impl LookupOutcome {
	fn from_matches(
		mut matches: impl ExactSizeIterator<Item = SystemMatch>,
		pending: impl ExactSizeIterator<Item = UnresolvedSource>,
		limit: usize,
	) -> Self {
		let match_count = matches.len();
		match matches.next() {
			Some(first) if match_count == 1 => Self::Resolved(first),
			Some(first) => Self::Ambiguous {
				has_more: match_count > limit,
				alternatives: std::iter::once(first).chain(matches).take(limit).collect(),
			},
			None if pending.len() > 0 => Self::Unresolved {
				has_more: pending.len() > limit,
				sources: pending.take(limit).collect(),
			},
			None => Self::NotFound,
		}
	}

	fn resolved_system_id(&self) -> Option<i64> {
		match self {
			Self::Resolved(system) => Some(system.system_id),
			Self::NotFound | Self::Unresolved { .. } | Self::Ambiguous { .. } => None,
		}
	}

	fn into_response(
		self,
		selector: &SystemSelector,
		generation: i64,
		details: Map<String, Value>,
	) -> Value {
		let (status, alternatives, has_more): (_, &[_], _) = match &self {
			Self::Resolved(system) => ("resolved", std::slice::from_ref(system), false),
			Self::NotFound => ("not_found", &[], false),
			Self::Unresolved { .. } => ("unresolved", &[], false),
			Self::Ambiguous {
				alternatives,
				has_more,
			} => ("ambiguous", alternatives, *has_more),
		};
		let mut response = Map::from_iter([
			("status".into(), json!(status)),
			("selector".into(), json!(selector)),
			("alternatives".into(), json!(alternatives)),
			("has_more".into(), json!(has_more)),
			(
				"identity_policy".into(),
				json!(
					"exact public address/provider key or exact case-insensitive name; names can be ambiguous"
				),
			),
		]);
		if let Self::Unresolved { sources, has_more } = self {
			response.insert("unresolved_have_more".into(), json!(has_more));
			response.insert("unresolved_sources".into(), json!(sources));
		}
		response.insert("catalog_generation".into(), json!(generation));
		response.extend(details);
		Value::Object(response)
	}
}

#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
async fn resolve_in(
	db: &mut PgConnection,
	selector: &SystemSelector,
	limit: u32,
) -> Result<LookupOutcome> {
	selector.validate()?;
	ensure!((1..=100).contains(&limit), "lookup limit must be 1..100");
	let (mode, name, provider, key) = match selector {
		SystemSelector::Address { .. } => (0, None, None, None),
		SystemSelector::Name { name } => (1, Some(name.as_str()), None, None),
		SystemSelector::Provider {
			provider,
			external_key,
		} => (
			2,
			None,
			Some(provider.as_str()),
			Some(external_key.as_str()),
		),
	};
	let rows = match selector {
		SystemSelector::Address { system_address } => {
			sqlx::query(
				"SELECT s.id,s.system_address::text AS system_address,s.canonical_name,p.x_ly,\
				p.y_ly,p.z_ly FROM edda_catalog.system_catalog s \
				LEFT JOIN edda_catalog.system_positions p ON p.system_id=s.id \
				WHERE s.system_address=($1::text)::numeric \
				ORDER BY s.system_address LIMIT $2",
			)
			.bind(system_address.to_string())
			.bind(i64::from(limit) + 1)
			.fetch_all(&mut *db)
			.await?
		}
		SystemSelector::Name { name } => {
			sqlx::query(
				"SELECT s.id,s.system_address::text AS system_address,s.canonical_name,p.x_ly,\
				p.y_ly,p.z_ly FROM edda_catalog.system_catalog s \
				LEFT JOIN edda_catalog.system_positions p ON p.system_id=s.id \
				WHERE s.id IN (SELECT id FROM edda_catalog.system_catalog WHERE \
				lower(canonical_name)=lower($1) UNION SELECT system_id FROM \
				edda_catalog.system_name_alias WHERE normalized_name=lower($1)) \
				ORDER BY s.system_address LIMIT $2",
			)
			.bind(name)
			.bind(i64::from(limit) + 1)
			.fetch_all(&mut *db)
			.await?
		}
		SystemSelector::Provider {
			provider,
			external_key,
		} => {
			sqlx::query(
				"SELECT s.id,s.system_address::text AS system_address,s.canonical_name,p.x_ly,\
				p.y_ly,p.z_ly FROM edda_catalog.system_catalog s \
				LEFT JOIN edda_catalog.system_positions p ON p.system_id=s.id \
				JOIN edda_catalog.system_provider_alias a ON a.system_id=s.id \
				WHERE a.provider=$1 AND a.external_key=$2 \
				ORDER BY s.system_address LIMIT $3",
			)
			.bind(provider)
			.bind(external_key)
			.bind(i64::from(limit) + 1)
			.fetch_all(&mut *db)
			.await?
		}
	};
	let pending = if rows.is_empty() && mode != 0 {
		sqlx::query(
			"SELECT artifact_key,provider,provider_id,reported_name,reason \
			FROM edda_read.unresolved_public_summary \
			WHERE entity_kind='system' AND NOT resolved \
			AND (($1=1 AND lower(reported_name)=lower($2)) OR ($1=2 AND provider=$3 AND \
			'id:'||provider_id=$4)) ORDER BY artifact_key LIMIT $5",
		)
		.bind(mode)
		.bind(name)
		.bind(provider)
		.bind(key)
		.bind(i64::from(limit) + 1)
		.fetch_all(&mut *db)
		.await?
	} else {
		Vec::new()
	};
	let matches = rows
		.into_iter()
		.map(|row| {
			Ok(SystemMatch {
				system_id: row.get("id"),
				system_address: row.get::<String, _>("system_address").parse()?,
				name: row.get("canonical_name"),
				position_ly: row.get::<Option<f64>, _>("x_ly").map(|x| PositionLy {
					x,
					y: row.get("y_ly"),
					z: row.get("z_ly"),
				}),
			})
		})
		.collect::<Result<Vec<_>>>()?;
	let pending = pending.into_iter().map(|row| UnresolvedSource {
		artifact_key: row.get("artifact_key"),
		provider: row.get("provider"),
		provider_id: row.get("provider_id"),
		reported_name: row.get("reported_name"),
		reason: row.get("reason"),
	});
	Ok(LookupOutcome::from_matches(
		matches.into_iter(),
		pending,
		limit as usize,
	))
}
/// Finds the system that a selector means.
///
/// `limit` is the most alternatives to return, from 1 to 100.
///
/// # Errors
///
/// Returns an error if the selector or the limit is invalid, or if the database read
/// fails.
pub async fn resolve_system(
	db: &mut PgConnection,
	selector: &SystemSelector,
	limit: u32,
) -> Result<SystemLookup> {
	let mut tx = transaction(db).await?;
	let outcome = resolve_in(&mut tx, selector, limit).await?;
	let catalog_generation = catalog_generation(&mut tx).await?;
	tx.commit().await?;
	Ok(SystemLookup {
		catalog_generation,
		outcome,
	})
}
async fn point_coverage(db: &mut PgConnection, system: i64) -> Result<Value> {
	let rows = sqlx::query(
		"SELECT c.artifact_key,c.tier,c.status,c.fields,c.reasons,c.retained_generation,\
		c.completed_at::text AS completed_at,c.earliest_observed_at::text \
		AS earliest_observed_at,c.latest_observed_at::text AS latest_observed_at,\
		c.unknown_observation_times,a.provider,a.source_sha256,a.normalizer_revision,\
		CASE WHEN p.active_revision IS NULL THEN 'legacy' WHEN \
		p.active_revision=a.normalizer_revision THEN 'active' ELSE 'superseded' END \
		AS projection_status \
		FROM edda_catalog.source_system_coverage c \
		JOIN edda_catalog.source_artifact a USING(artifact_key) \
		LEFT JOIN edda_catalog.source_projection_activation p ON p.provider=a.provider \
		AND p.source_snapshot_key=a.source_snapshot_key \
		AND p.system_id=c.system_id \
		AND p.family=CASE WHEN c.tier='system_coordinates' THEN 'system' ELSE 'body' END \
		WHERE c.system_id=$1 ORDER BY c.artifact_key,c.tier \
		LIMIT 101",
	)
	.bind(system)
	.fetch_all(db)
	.await?;
	let has_more = rows.len() > 100;
	let scopes = rows
		.into_iter()
		.take(100)
		.map(|r| {
			json!({
				"artifact_key":r.get::<String, _>("artifact_key"),
				"provider":r.get::<String, _>("provider"),
				"snapshot":r.get::<String, _>("source_sha256"),
				"normalizer_revision":r.get::<i32, _>("normalizer_revision"),
				"projection_status":r.get::<String, _>("projection_status"),
				"tier":r.get::<String, _>("tier"),
				"status":r.get::<String, _>("status"),
				"fields":r.get::<Value, _>("fields"),
				"reasons":r.get::<Value, _>("reasons"),
				"retained_generation":r.get::<i64, _>("retained_generation"),
				"completed_at":r.get::<Option<String>, _>("completed_at"),
				"earliest_observed_at":r.get::<Option<String>, _>("earliest_observed_at"),
				"latest_observed_at":r.get::<Option<String>, _>("latest_observed_at"),
				"unknown_observation_times":r.get::<i64, _>("unknown_observation_times")
			})
		})
		.collect::<Vec<_>>();
	Ok(json!({
		"status":if scopes.is_empty(){"unhydrated"}else{"partial"},
		"source_tiers":scopes,
		"has_more":has_more,
		"scope":"explicit public system only; no complete regional/game coverage claim"
	}))
}
/// Reads what the catalog knows about a system, as JSON.
///
/// `limit`, from 1 to 100, is both the most bodies and the most alternatives to return.
///
/// The answer is an object. These keys are always there:
///
/// - `status`: `resolved`, `ambiguous`, `unresolved` or `not_found`, as in
///   [`LookupOutcome`].
/// - `alternatives`: the systems that fit. For `resolved` it is the one system.
/// - `has_more`: whether more systems fit than `alternatives` lists.
/// - `selector`, `catalog_generation` and `identity_policy`.
///
/// For `resolved` there are also `bodies`, `bodies_have_more`, `name_evidence`,
/// `position_evidence` and `coverage`. Each entry of `bodies` has `game_body_id`,
/// `body_address`, `name`, `observed_at` and `detail_status`, which is `retained` or
/// `unavailable`. For `unresolved` there are `unresolved_sources` and
/// `unresolved_have_more`.
///
/// # Errors
///
/// Returns an error if the selector or the limit is invalid, or if the database read
/// fails.
pub async fn read_system(
	db: &mut PgConnection,
	selector: &SystemSelector,
	limit: u32,
) -> Result<Value> {
	let mut tx = transaction(db).await?;
	let outcome = resolve_in(&mut tx, selector, limit).await?;
	let generation = catalog_generation(&mut tx).await?;
	let mut details = Map::new();
	if let Some(id) = outcome.resolved_system_id() {
		let name = sqlx::query(
			"SELECT o.artifact_key,o.observed_at::text AS observed_at,o.evidence_basis,\
			a.provider \
			FROM edda_read.active_system_identity_observation o \
			JOIN edda_catalog.source_artifact a USING(artifact_key) \
			WHERE o.system_id=$1 \
			ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key \
			DESC LIMIT 1",
		)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?;
		details.insert(
			"name_evidence".into(),
			name.map_or(Value::Null, |r| {
				json!({
					"artifact_key":r.get::<String, _>("artifact_key"),
					"provider":r.get::<String, _>("provider"),
					"observed_at":r.get::<Option<String>, _>("observed_at"),
					"evidence_basis":r.get::<String, _>("evidence_basis")
				})
			}),
		);
		let selected = sqlx::query(
			"SELECT s.artifact_key,s.policy_version,s.forced,o.evidence_basis,\
			o.observed_at::text AS observed_at,a.provider,a.source_sha256,(SELECT \
			count(DISTINCT (x_ly,y_ly,z_ly))>1 FROM \
			edda_read.active_system_identity_observation WHERE system_id=$1 AND x_ly IS NOT \
			NULL) AS conflicting_coordinates \
			FROM edda_catalog.position_selection s \
			JOIN edda_read.active_system_identity_observation o ON o.system_id=s.system_id \
			AND o.artifact_key=s.artifact_key \
			JOIN edda_catalog.source_artifact a ON a.artifact_key=s.artifact_key \
			WHERE s.system_id=$1",
		)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?;
		details.insert(
			"position_evidence".into(),
			selected.map_or(Value::Null, |r| {
				json!({
					"artifact_key":r.get::<String, _>("artifact_key"),
					"provider":r.get::<String, _>("provider"),
					"source_sha256":r.get::<String, _>("source_sha256"),
					"observed_at":r.get::<Option<String>, _>("observed_at"),
					"policy_version":r.get::<String, _>("policy_version"),
					"evidence_basis":r.get::<String, _>("evidence_basis"),
					"operator_override":r.get::<bool, _>("forced"),
					"conflicting_source_coordinates":r.get::<bool, _>("conflicting_coordinates")
				})
			}),
		);
		let rows = sqlx::query(
			"SELECT b.game_body_id,b.body_address::text AS body_address,b.canonical_name,\
			o.artifact_key,o.observed_at::text AS observed_at \
			FROM edda_catalog.body_catalog b \
			LEFT JOIN edda_read.latest_body_observation o ON o.body_id=b.id \
			WHERE b.system_id=$1 ORDER BY b.game_body_id LIMIT $2",
		)
		.bind(id)
		.bind(i64::from(limit) + 1)
		.fetch_all(&mut *tx)
		.await?;
		details.insert(
			"bodies_have_more".into(),
			json!(rows.len() > limit as usize),
		);
		details.insert(
			"bodies".into(),
			json!(
				rows.into_iter()
					.take(limit as usize)
					.map(|r| json!({
						"game_body_id":r.get::<i64, _>("game_body_id"),
						"body_address":r.get::<Option<String>, _>("body_address"),
						"name":r.get::<String, _>("canonical_name"),
						"detail_status":if r.get::<Option<String>, _>("artifact_key").is_some(){"retained"}else{"unavailable"},
						"observed_at":r.get::<Option<String>, _>("observed_at")
					}))
					.collect::<Vec<_>>()
			),
		);
		details.insert("coverage".into(), point_coverage(&mut tx, id).await?);
	}
	tx.commit().await?;
	Ok(outcome.into_response(selector, generation, details))
}
/// Reads what the catalog knows about one body of a system, as JSON.
///
/// `body` is the game's number of the body within its system. The answer is like the one
/// of [`read_system`], but for `resolved` it adds only `body` and `coverage`. The object
/// `body` has these keys:
///
/// - `game_body_id`: the number that was asked for.
/// - `detail_status`: `retained`, `unavailable` if the catalog knows only the identity of
///   the body, or `not_found` if not even that. The keys below are then missing.
/// - `name` and `body_address`.
/// - `attributes`: an object, or null without details.
/// - `materials`: a list of objects with `key`, `percent` and `grade`, or null if they are
///   not known.
/// - `material_status`: `complete`, `partial` if some materials have an unknown name,
///   `unknown` if the source gave none, `unhydrated`, `evicted` or `unavailable`.
/// - `unresolved_materials`: at most 100 of the materials with an unknown name.
///   `unresolved_materials_have_more` says whether there are more. Without details both
///   are missing.
/// - `evidence` and `name_evidence`: the sources of the details and of the name.
/// - `conflicts`: an object that says how many observations of the body there are, and
///   whether their attributes or their material values differ.
///
/// # Errors
///
/// Returns an error if the selector or the body ID is invalid, or if the database read
/// fails.
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
pub async fn read_body(
	db: &mut PgConnection,
	selector: &SystemSelector,
	body: GameBodyId,
) -> Result<Value> {
	let game = i64::try_from(body.0).context("game body ID outside catalog range")?;
	let mut tx = transaction(db).await?;
	let outcome = resolve_in(&mut tx, selector, 100).await?;
	let generation = catalog_generation(&mut tx).await?;
	let mut details = Map::new();
	if let Some(system) = outcome.resolved_system_id() {
		let row = sqlx::query(
			"SELECT b.id,b.canonical_name,b.body_address::text AS body_address,\
			o.artifact_key,o.observed_name,o.landable,o.body_type,o.sub_type,\
			o.arrival_distance_ls,o.temperature_k,o.observed_at::text AS observed_at,\
			o.source_parent_chain,o.materials_supplied,o.materials_retained,o.provider,\
			o.source_sha256,o.normalizer_revision,\
			coalesce(to_jsonb(o)->>'reconciliation_version','whole-observation-v2') \
			AS reconciliation_version FROM edda_catalog.body_catalog b \
			LEFT JOIN edda_read.latest_body_observation o ON o.body_id=b.id \
			WHERE b.system_id=$1 AND b.game_body_id=$2",
		)
		.bind(system)
		.bind(game)
		.fetch_optional(&mut *tx)
		.await?;
		let body_detail = if let Some(r) = row {
			let id = r.get::<i64, _>("id");
			let artifact = r.get::<Option<String>, _>("artifact_key");
			let name = sqlx::query(
				"SELECT o.artifact_key,o.observed_at::text AS observed_at,a.provider \
				FROM edda_read.active_body_identity_observation o \
				JOIN edda_catalog.source_artifact a USING(artifact_key) \
				WHERE o.body_id=$1 \
				ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,\
				o.artifact_key DESC LIMIT 1",
			)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?;
			let mut data = json!({
				"game_body_id":body,
				"body_address":r.get::<Option<String>, _>("body_address"),
				"name":r.get::<String, _>("canonical_name"),
				"detail_status":if artifact.is_some(){"retained"}else{"unavailable"}
			});
			let conflicts = sqlx::query(
				"SELECT (SELECT count(*) FROM edda_catalog.body_observation WHERE body_id=$1) \
				AS observations,(SELECT count(DISTINCT (landable,body_type,sub_type,\
				arrival_distance_ls,temperature_k,source_parent_chain))>1 FROM \
				edda_catalog.body_observation WHERE body_id=$1) AS attributes_differ,\
				EXISTS(SELECT material_key FROM edda_catalog.body_material_observation WHERE \
				body_id=$1 GROUP BY material_key HAVING count(DISTINCT percent)>1) \
				AS materials_differ",
			)
			.bind(id)
			.fetch_one(&mut *tx)
			.await?;
			data["conflicts"] = json!({
				"retained_observations":conflicts.get::<i64, _>("observations"),
				"attributes_differ":conflicts.get::<bool, _>("attributes_differ"),
				"material_values_differ":conflicts.get::<bool, _>("materials_differ")
			});
			data["name_evidence"] = name.map_or(Value::Null, |r| {
				json!({
					"artifact_key":r.get::<String, _>("artifact_key"),
					"provider":r.get::<String, _>("provider"),
					"observed_at":r.get::<Option<String>, _>("observed_at")
				})
			});
			if let Some(artifact) = artifact {
				let known = r.get::<Option<bool>, _>("materials_supplied") == Some(true)
					&& r.get::<Option<bool>, _>("materials_retained") == Some(true);
				let evicted: bool = sqlx::query_scalar(
					"SELECT EXISTS(SELECT 1 FROM edda_catalog.source_system_coverage WHERE \
					artifact_key=$1 AND system_id=$2 AND tier='body_materials' AND \
					status='evicted')",
				)
				.bind(&artifact)
				.bind(system)
				.fetch_one(&mut *tx)
				.await?;
				let unresolved = sqlx::query(
					"SELECT provider_material_key,percent \
					FROM edda_catalog.unresolved_material_observation \
					WHERE artifact_key=$1 AND body_id=$2 \
					ORDER BY provider_material_key LIMIT 101",
				)
				.bind(&artifact)
				.bind(id)
				.fetch_all(&mut *tx)
				.await?;
				data["material_status"] = json!(if r.get::<Option<bool>, _>("materials_retained")
					== Some(false)
				{
					if evicted { "evicted" } else { "unhydrated" }
				} else if !known {
					"unknown"
				} else if !unresolved.is_empty() {
					"partial"
				} else {
					"complete"
				});
				data["unresolved_materials_have_more"] = json!(unresolved.len() > 100);
				data["unresolved_materials"] = json!(
					unresolved
						.into_iter()
						.take(100)
						.map(|r| json!({
							"provider_key":r.get::<String, _>("provider_material_key"),
							"percent":r.get::<f64, _>("percent")
						}))
						.collect::<Vec<_>>()
				);
				let materials = sqlx::query(
					"SELECT m.material_key,m.percent,d.grade \
					FROM edda_catalog.body_material_observation m \
					JOIN edda_catalog.material_definition d USING(material_key) \
					WHERE m.artifact_key=$1 AND m.body_id=$2 \
					ORDER BY m.material_key LIMIT 101",
				)
				.bind(&artifact)
				.bind(id)
				.fetch_all(&mut *tx)
				.await?;
				ensure!(materials.len() <= 100, "material result exceeds bound");
				data["materials"] = if known {
					json!(
						materials
							.into_iter()
							.map(|r| json!({
								"key":r.get::<String, _>("material_key"),
								"percent":r.get::<f64, _>("percent"),
								"grade":r.get::<Option<i16>, _>("grade")
							}))
							.collect::<Vec<_>>()
					)
				} else {
					Value::Null
				};
				data["attributes"] = json!({
					"landable":r.get::<Option<bool>, _>("landable"),
					"body_type":r.get::<Option<String>, _>("body_type"),
					"sub_type":r.get::<Option<String>, _>("sub_type"),
					"arrival_distance_ls":r.get::<Option<f64>, _>("arrival_distance_ls"),
					"temperature_k":r.get::<Option<f64>, _>("temperature_k"),
					"parent_chain":r.get::<Option<Value>, _>("source_parent_chain")
				});
				data["evidence"] = json!({
					"artifact_key":artifact,
					"provider":r.get::<Option<String>, _>("provider"),
					"source_sha256":r.get::<Option<String>, _>("source_sha256"),
					"observed_at":r.get::<Option<String>, _>("observed_at"),
					"normalizer_revision":r.get::<Option<i32>, _>("normalizer_revision"),
					"reconciliation_version":r.get::<String, _>("reconciliation_version")
				});
			} else {
				data["material_status"] = json!("unavailable");
				data["materials"] = Value::Null;
				data["attributes"] = Value::Null;
			}
			data
		} else {
			json!({
				"game_body_id":body,
				"detail_status":"not_found",
				"interpretation":"no retained public body identity; not evidence of game-wide absence"
			})
		};
		details.insert("body".into(), body_detail);
		details.insert("coverage".into(), point_coverage(&mut tx, system).await?);
	}
	tx.commit().await?;
	Ok(outcome.into_response(selector, generation, details))
}

/// The most systems that one call of [`read_route_body_lists`] accepts.
pub const MAX_ROUTE_SYSTEMS: usize = 8;
/// The most bodies that [`read_route_body_lists`] returns for a system.
pub const MAX_ROUTE_BODIES_PER_SYSTEM: usize = 100;

/// A body in a [`RouteBodyList`].
#[derive(Debug)]
pub struct RouteBody {
	/// The game's number of the body, unique only within its system.
	pub body_id: u64,
	/// The name of the body, cut to 128 characters.
	pub name: String,
	/// The class of the body in the words of the source, for example `Neutron Star`.
	///
	/// It is `None` if the source does not state it, or if the catalog has no details of
	/// the body.
	pub sub_type: Option<String>,
	/// When the source last updated its record of the body.
	///
	/// It is `None` if the source does not say, or if the catalog has no details.
	pub observed_at: Option<String>,
}

/// The bodies that the catalog knows in one system.
#[derive(Debug)]
pub struct RouteBodyList {
	/// The bodies by their ID, at most [`MAX_ROUTE_BODIES_PER_SYSTEM`].
	pub bodies: Vec<RouteBody>,
	/// Whether a source gave all details of the bodies that it lists, and each has a
	/// class.
	///
	/// Only then does the list show which of these bodies are neutron stars, for example.
	/// The system can still have bodies that the source does not know.
	pub source_complete: bool,
	/// Whether the catalog has more bodies than were returned.
	pub truncated: bool,
}

/// Reads the bodies of a few systems, for example of the next jumps of a route.
///
/// The result has no entry for a system that the catalog does not know.
///
/// # Errors
/// Returns an error if there are more than [`MAX_ROUTE_SYSTEMS`] addresses, or if the
/// database read fails.
pub async fn read_route_body_lists(
	db: &mut PgConnection,
	addresses: &[SystemAddress],
) -> Result<std::collections::HashMap<SystemAddress, RouteBodyList>> {
	ensure!(
		addresses.len() <= MAX_ROUTE_SYSTEMS,
		"route system limit exceeded"
	);
	let mut tx = transaction(db).await?;
	let addresses: Vec<_> = addresses.iter().map(ToString::to_string).collect();
	let rows = sqlx::query(
		"SELECT s.system_address::text AS address,
			EXISTS (
				SELECT 1 FROM edda_catalog.source_system_coverage c
				JOIN edda_catalog.source_artifact a USING (artifact_key)
				LEFT JOIN edda_catalog.source_projection_activation p
					ON p.provider=a.provider AND p.source_snapshot_key=a.source_snapshot_key
					AND p.system_id=c.system_id AND p.family='body'
				WHERE c.system_id=s.id AND c.tier='body_details' AND c.status='complete'
					AND (p.active_revision IS NULL OR p.active_revision=a.normalizer_revision)
					AND coalesce(a.manifest->'projection_families','[\"system\",\"body\"]'::jsonb) ? 'body'
			) AS source_complete,
			b.game_body_id::text AS body_id, left(b.canonical_name,128) AS name,
			left(o.sub_type,128) AS sub_type, o.observed_at::text AS observed_at
		FROM edda_catalog.system_catalog s
		LEFT JOIN LATERAL (
			SELECT id,game_body_id,canonical_name FROM edda_catalog.body_catalog
			WHERE system_id=s.id ORDER BY game_body_id LIMIT $2
		) b ON true
		LEFT JOIN LATERAL (
			SELECT sub_type,observed_at FROM edda_read.latest_body_observation
			WHERE body_id=b.id LIMIT 1
		) o ON true
		WHERE s.system_address=ANY($1::text[]::numeric[])
		ORDER BY s.system_address,b.game_body_id",
	)
	.bind(addresses)
	.bind(i64::try_from(MAX_ROUTE_BODIES_PER_SYSTEM + 1)?)
	.fetch_all(&mut *tx)
	.await?;
	let mut systems = std::collections::HashMap::new();
	for row in rows {
		let address = row.try_get::<String, _>("address")?.parse()?;
		let source_complete = row.try_get("source_complete")?;
		let list = systems.entry(address).or_insert_with(|| RouteBodyList {
			bodies: Vec::new(),
			source_complete,
			truncated: false,
		});
		if let Some(body_id) = row.try_get::<Option<String>, _>("body_id")? {
			if list.bodies.len() == MAX_ROUTE_BODIES_PER_SYSTEM {
				list.truncated = true;
				continue;
			}
			let sub_type = row.try_get::<Option<String>, _>("sub_type")?;
			list.source_complete &= sub_type.as_ref().is_some_and(|value| !value.is_empty());
			list.bodies.push(RouteBody {
				body_id: body_id.parse()?,
				name: row.try_get("name")?,
				sub_type,
				observed_at: row.try_get("observed_at")?,
			});
		}
	}
	tx.commit().await?;
	Ok(systems)
}

#[cfg(test)]
mod tests {
	use super::*;

	const FIRST_JSON: &str = r#"{"name":"Fixture","position_ly":{"x":1.0,"y":-2.0,"z":3.0},"system_address":"42","system_id":41}"#;
	const SECOND_JSON: &str = r#"{"name":"Fixture","position_ly":null,"system_address":"18446744073709551615","system_id":42}"#;

	fn matches() -> [SystemMatch; 2] {
		[
			SystemMatch {
				system_id: 41,
				system_address: SystemAddress::new(42),
				name: "Fixture".into(),
				position_ly: Some(PositionLy {
					x: 1.0,
					y: -2.0,
					z: 3.0,
				}),
			},
			SystemMatch {
				system_id: 42,
				system_address: SystemAddress::new(u64::MAX),
				name: "Fixture".into(),
				position_ly: None,
			},
		]
	}

	fn assert_lookup_json(
		outcome: LookupOutcome,
		status: &str,
		alternatives: &str,
		has_more: bool,
		unresolved_fields: &str,
	) {
		let selector = SystemSelector::Name {
			name: "Fixture".into(),
		};
		let response = outcome.into_response(&selector, 7, Map::new());
		// The previous json! object serialized in serde_json::Value key order.
		let expected = format!(
			concat!(
				r#"{{"alternatives":[{alternatives}],"catalog_generation":7,"has_more":{has_more},"#,
				r#""identity_policy":"exact public address/provider key or exact case-insensitive name; names can be ambiguous","#,
				r#""selector":{{"kind":"name","name":"Fixture"}},"status":"{status}"{unresolved_fields}}}"#,
			),
			alternatives = alternatives,
			has_more = has_more,
			status = status,
			unresolved_fields = unresolved_fields,
		);
		assert_eq!(response.to_string(), expected);
	}

	#[test]
	fn not_found_lookup_preserves_json() {
		let outcome = LookupOutcome::from_matches(std::iter::empty(), std::iter::empty(), 2);
		assert_eq!(outcome.resolved_system_id(), None);
		assert_lookup_json(outcome, "not_found", "", false, "");
	}

	#[test]
	fn resolved_lookup_preserves_json_and_exposes_detail_id() {
		let [_, system] = matches();
		let outcome = LookupOutcome::from_matches(std::iter::once(system), std::iter::empty(), 1);
		assert_eq!(outcome.resolved_system_id(), Some(42));
		assert_lookup_json(outcome, "resolved", SECOND_JSON, false, "");
	}

	#[test]
	fn ambiguous_lookup_preserves_json_and_limits_alternatives() {
		let outcome = LookupOutcome::from_matches(matches().into_iter(), std::iter::empty(), 2);
		assert_eq!(outcome.resolved_system_id(), None);
		assert_lookup_json(
			outcome,
			"ambiguous",
			&format!("{FIRST_JSON},{SECOND_JSON}"),
			false,
			"",
		);

		let outcome = LookupOutcome::from_matches(matches().into_iter(), std::iter::empty(), 1);
		assert_eq!(outcome.resolved_system_id(), None);
		assert_lookup_json(outcome, "ambiguous", FIRST_JSON, true, "");
	}

	#[test]
	fn unresolved_lookup_preserves_json_and_limits_sources() {
		let pending = [
			UnresolvedSource {
				artifact_key: "fixture-a".into(),
				provider: "edsm".into(),
				provider_id: None,
				reported_name: Some("Fixture".into()),
				reason: "missing address".into(),
			},
			UnresolvedSource {
				artifact_key: "fixture-b".into(),
				provider: "edsm".into(),
				provider_id: Some("51".into()),
				reported_name: Some("Fixture".into()),
				reason: "missing address".into(),
			},
		];
		let outcome = LookupOutcome::from_matches(std::iter::empty(), pending.into_iter(), 1);
		assert_eq!(outcome.resolved_system_id(), None);
		assert_lookup_json(
			outcome,
			"unresolved",
			"",
			false,
			concat!(
				r#","unresolved_have_more":true,"unresolved_sources":[{"artifact_key":"fixture-a","#,
				r#""provider":"edsm","provider_id":null,"reason":"missing address","reported_name":"Fixture"}]"#,
			),
		);
	}
}
