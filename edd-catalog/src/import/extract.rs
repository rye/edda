//! Merges a prepared extract into the catalog, in one transaction.
use super::{
	DetailTier, ExtractSelection, ImportCoverage, ImportReceipt, prepared::PreparedExtract,
};
use crate::{
	catalog_generation, coverage, identity, increment_catalog_generation, projection,
	regional_coverage,
};
use anyhow::{Context, Result, ensure};
use edd_domain::{BodyObservation, RegionalSystem, SystemAddress, SystemObservation};
use edd_prepared_source::{JsonlReader, MAX_RECORD_BYTES, read_manifest};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row, types::Json};
use std::{collections::BTreeSet, fs::File, path::Path};

/// Systems that one selection or chunk may hold.
const MAX_SYSTEMS: u64 = 64;
const MAX_CHUNK_BODIES: u64 = 1024;
const MAX_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

/// Imports all systems of an extract, with all their details.
///
/// `directory` is the prepared source. The number of its systems has no limit, so this
/// also accepts an extract that is too large for the queue of `edd-ingestion`. The import
/// is one transaction.
///
/// Systems that the catalog still has from the same artifact are skipped, so it is cheap
/// to repeat an import. Details that were evicted since are imported again.
///
/// Records without a game identity are kept aside and counted in the receipt. If another
/// import makes the identity known, use [`reconcile_extract`] with this extract.
///
/// # Errors
///
/// Returns an error if the extract is damaged or inconsistent, contradicts what the
/// catalog knows about the identity of a system or body, or if the database fails.
/// Nothing has changed then.
pub async fn load_extract(db: &mut PgConnection, directory: &Path) -> Result<ImportReceipt> {
	import(db, directory, Mode::Everything).await
}
/// Imports all systems of an extract again, also those that the catalog still has.
///
/// It differs from [`load_extract`] only in that. Use it when records of an earlier
/// import had no game identity, and a later import has made it known.
///
/// # Errors
///
/// Returns the errors of [`load_extract`].
pub async fn reconcile_extract(db: &mut PgConnection, directory: &Path) -> Result<ImportReceipt> {
	import(db, directory, Mode::Reconcile).await
}
/// Imports only the selected systems of an extract, and only up to the selected tier.
///
/// It checks the whole extract nevertheless. Otherwise it does the same as
/// [`load_extract`], but the import does not count for
/// [`coverage_for_region`](crate::coverage_for_region).
///
/// # Errors
///
/// Returns the errors of [`load_extract`], and an error if the extract does not fit the
/// [`ExtractSelection`].
pub async fn load_scoped_extract(
	db: &mut PgConnection,
	directory: &Path,
	selection: &ExtractSelection,
) -> Result<ImportReceipt> {
	selection.validate()?;
	import(db, directory, Mode::Selection(selection)).await
}
/// What a chunk for [`load_broad_chunk`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BroadChunkKind {
	/// Names and positions of systems, without their bodies.
	Identities,
	/// The bodies of systems, with their materials.
	Details,
}
/// Imports one chunk of a source that is still being read.
///
/// The broad scan of `edd-ingestion` reads a whole dump and passes it on in such chunks.
/// A chunk is an extract with at most 64 systems, 1,024 bodies and 4 MiB of records.
/// Coverage of its systems is never `complete`, because the source was not read to its
/// end.
///
/// Each chunk becomes an artifact of its own. `artifact_sha256` is not the key of that
/// artifact, but the digest of the source file that the chunk must come from.
///
/// # Errors
///
/// Returns the errors of [`load_extract`], and an error if the chunk is too large or does
/// not match `kind` or `artifact_sha256`.
pub async fn load_broad_chunk(
	db: &mut PgConnection,
	directory: &Path,
	kind: BroadChunkKind,
	artifact_sha256: &str,
) -> Result<ImportReceipt> {
	let file = directory.join("systems.jsonl");
	ensure!(
		file.symlink_metadata()?.is_file() && file.metadata()?.len() <= MAX_CHUNK_BYTES,
		"broad chunk requires a regular bounded stream"
	);
	let meta = directory.join("manifest.json");
	ensure!(
		meta.symlink_metadata()?.is_file() && meta.metadata()?.len() <= 1_048_576,
		"broad chunk requires bounded regular metadata"
	);
	let manifest = read_manifest(directory)?.into_value();
	ensure!(
		manifest["source_sha256"].as_str() == Some(artifact_sha256),
		"broad chunk differs from frozen artifact"
	);
	let expected = match kind {
		BroadChunkKind::Identities => "system",
		BroadChunkKind::Details => "body",
	};
	ensure!(
		manifest["projection_families"] == json!([expected]),
		"broad chunk has the wrong projection family"
	);
	import(db, directory, Mode::Chunk(kind)).await
}

/// Which systems of an extract to merge, and how far to trust its size.
///
/// Except for `Reconcile`, an import skips the systems that the same artifact already
/// supplied, if the catalog still has them.
#[derive(Clone, Copy)]
enum Mode<'a> {
	/// Every system, from a whole source.
	Everything,
	/// Every system, even if the catalog still has it from this artifact.
	Reconcile,
	/// Only the requested systems, within the limits of the request.
	Selection(&'a ExtractSelection),
	/// A part of a source that has not been read to its end.
	Chunk(BroadChunkKind),
}
impl<'a> Mode<'a> {
	fn selection(self) -> Option<&'a ExtractSelection> {
		match self {
			Self::Selection(selection) => Some(selection),
			Self::Everything | Self::Reconcile | Self::Chunk(_) => None,
		}
	}
	fn tier(self) -> DetailTier {
		match self {
			Self::Selection(selection) => selection.tier,
			Self::Chunk(BroadChunkKind::Identities) => DetailTier::SystemCoordinates,
			Self::Everything | Self::Reconcile | Self::Chunk(BroadChunkKind::Details) => {
				DetailTier::BodyMaterials
			}
		}
	}
	fn check_bytes(self, scanned: u64) -> Result<()> {
		match self {
			Self::Selection(selection) => ensure!(
				scanned <= selection.max_bytes,
				"prepared source exceeds frozen byte budget"
			),
			Self::Chunk(_) => ensure!(
				scanned <= MAX_CHUNK_BYTES,
				"broad chunk exceeds finite byte budget"
			),
			Self::Everything | Self::Reconcile => {}
		}
		Ok(())
	}
	fn check_records(self, systems: u64, bodies: u64) -> Result<()> {
		match self {
			Self::Selection(selection) => ensure!(
				systems <= MAX_SYSTEMS && bodies <= selection.max_bodies,
				"prepared source exceeds frozen record budget"
			),
			Self::Chunk(_) => ensure!(
				systems <= MAX_SYSTEMS && bodies <= MAX_CHUNK_BODIES,
				"broad chunk exceeds finite record/body budget"
			),
			Self::Everything | Self::Reconcile => {}
		}
		Ok(())
	}
	fn is_chunk(self) -> bool {
		matches!(self, Self::Chunk(_))
	}
	/// Whether an import covers the sphere that its manifest describes, provided that
	/// every record had an identity.
	fn covers_source(self) -> bool {
		matches!(self, Self::Everything)
	}
}

async fn import(db: &mut PgConnection, directory: &Path, mode: Mode<'_>) -> Result<ImportReceipt> {
	let extract = PreparedExtract::read(directory, mode.selection(), mode.is_chunk())?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL TIME ZONE 'UTC'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	// Serialize prototype writers to keep identity/coordinate checks deterministic.
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut *tx)
		.await?;
	let mut import = Import::begin(&mut tx, &extract, mode).await?;
	let mut reader = JsonlReader::new(
		File::open(directory.join("systems.jsonl"))?,
		MAX_RECORD_BYTES,
		None,
	)?;
	while let Some(line) = reader.read_record()? {
		import.import_record(&mut tx, &line).await?;
	}
	ensure!(
		reader.finish()?.sha256 == extract.output,
		"extract checksum mismatch; transaction rolled back"
	);
	let receipt = import.finish(&mut tx).await?;
	tx.commit().await?;
	Ok(receipt)
}

/// What an import counted so far.
#[derive(Default)]
struct Counts {
	systems: u64,
	bodies: u64,
	scanned_bytes: u64,
	discarded: u64,
	merged: u64,
	rehydrated: u64,
	audited: u64,
}

/// One running import. Every method works in the transaction that `import` opened.
struct Import<'a> {
	extract: &'a PreparedExtract,
	mode: Mode<'a>,
	tier: DetailTier,
	/// Key of the artifact in the catalog.
	key: String,
	already_loaded: bool,
	/// Catalog generation that this import publishes.
	generation: i64,
	seen: BTreeSet<SystemAddress>,
	counts: Counts,
}

/// What an earlier import of the same artifact left in the catalog for one system.
enum EarlierImport {
	/// There was none, or its result doesn't matter.
	None,
	Retained,
	Evicted,
	/// The coverage evidence is missing, or of an older kind.
	Unaudited,
}

/// A body whose game identity is known, with its source record as JSON.
struct IdentifiedBody {
	id: edd_domain::GameBodyId,
	observation: BodyObservation,
	/// Without the fields that the import's tier leaves out.
	admitted: Value,
	complete: Value,
}

impl<'a> Import<'a> {
	async fn begin(
		db: &mut PgConnection,
		extract: &'a PreparedExtract,
		mode: Mode<'a>,
	) -> Result<Self> {
		if extract.quarantine.is_some() {
			ensure!(
				sqlx::query_scalar::<_, bool>(
					"SELECT EXISTS(SELECT 1 FROM edda_catalog.schema_migration WHERE \
					version=34)"
				)
				.fetch_one(&mut *db)
				.await?,
				"partial disposition format3 requires migration34"
			);
		}
		let PreparedExtract {
			provider,
			source,
			output,
			revision,
			families,
			snapshot,
			..
		} = extract;
		// Preserve pre-revision artifact references while separating future parser runs.
		let prior: Option<String> = sqlx::query_scalar(
			"SELECT artifact_key FROM edda_catalog.source_artifact \
			WHERE provider=$1 AND source_sha256=$2 AND output_sha256=$3 \
			AND normalizer_revision=$4 AND source_snapshot_key=$5 \
			AND (SELECT jsonb_agg(v ORDER BY v) FROM (SELECT DISTINCT v FROM \
			jsonb_array_elements(coalesce(manifest->'projection_families',\
			'[\"system\",\"body\"]'::jsonb)) v) family_set)=$6 \
			ORDER BY artifact_key LIMIT 1",
		)
		.bind(provider)
		.bind(source)
		.bind(output)
		.bind(revision)
		.bind(snapshot)
		.bind(families)
		.fetch_optional(&mut *db)
		.await?;
		let already_loaded = prior.is_some();
		let key = prior.unwrap_or_else(|| {
			format!(
				"{:x}",
				Sha256::digest(format!(
					"{provider}:{snapshot}:{output}:{revision}:{families}"
				))
			)
		});
		let generation = increment_catalog_generation(catalog_generation(db).await?)?;
		if !already_loaded {
			sqlx::query(
				"INSERT INTO edda_catalog.source_artifact(artifact_key,provider,\
				source_sha256,output_sha256,manifest,coverage_status,normalizer_revision,\
				source_snapshot_key) \
				VALUES($1,$2,$3,$4,edda_catalog.public_source_manifest($5),'partial',$6,$7)",
			)
			.bind(&key)
			.bind(provider)
			.bind(source)
			.bind(output)
			.bind(Json(&extract.manifest))
			.bind(revision)
			.bind(snapshot)
			.execute(&mut *db)
			.await?;
		}
		Ok(Self {
			extract,
			mode,
			tier: mode.tier(),
			key,
			already_loaded,
			generation,
			seen: BTreeSet::new(),
			counts: Counts::default(),
		})
	}

	/// Reads one line of the extract and merges its system, if it is wanted.
	async fn import_record(&mut self, db: &mut PgConnection, line: &[u8]) -> Result<()> {
		self.counts.scanned_bytes += line.len() as u64;
		self.mode.check_bytes(self.counts.scanned_bytes)?;
		let row: RegionalSystem = serde_json::from_slice(line)?;
		// Preserve the prepared normalized DTO's numeric representation for
		// the same database-canonical pre-tier proof used by the closed port.
		let original: Value = serde_json::from_slice(line)?;
		let mut system = row.system;
		let record = serde_json::to_value(&system)?;
		ensure!(
			system.provider == self.extract.provider,
			"record provider differs from artifact"
		);
		system.position_ly = system
			.position_ly
			.map(edd_domain::PositionLy::validate)
			.transpose()?;
		self.counts.systems += 1;
		self.counts.bodies += system.bodies.as_ref().map_or(0, Vec::len) as u64;
		self.mode
			.check_records(self.counts.systems, self.counts.bodies)?;
		if let Some(selection) = self.mode.selection()
			&& !system
				.system_address
				.is_some_and(|id| selection.systems.contains(&id))
		{
			self.counts.discarded += 1;
			return Ok(());
		}
		let Some(address) = identity::address(db, &system).await? else {
			return identity::quarantine(
				db,
				&self.key,
				"system",
				None,
				system.provider_id.as_deref(),
				record,
				"unresolved_provider_system_identity",
			)
			.await;
		};
		system.system_address = Some(address);
		ensure!(
			self.seen.insert(address),
			"duplicate canonical system in one artifact requires explicit reconciliation"
		);
		ensure!(
			!system.name.is_empty() && system.name.len() <= 512,
			"invalid public system name"
		);
		match self.earlier_import(db, address).await? {
			EarlierImport::None => {}
			EarlierImport::Retained => return Ok(()),
			EarlierImport::Evicted => self.counts.rehydrated += 1,
			EarlierImport::Unaudited => self.counts.audited += 1,
		}
		self.counts.merged += 1;
		self.merge_system(db, address, system, &record, &original)
			.await
	}

	/// What an earlier import of this artifact left in the catalog for a system.
	async fn earlier_import(
		&self,
		db: &mut PgConnection,
		address: SystemAddress,
	) -> Result<EarlierImport> {
		if !self.already_loaded || matches!(self.mode, Mode::Reconcile) {
			return Ok(EarlierImport::None);
		}
		let retained = sqlx::query(
			"SELECT count(*) AS tiers,coalesce(bool_or(c.status='evicted'),false) AS evicted,\
			coalesce(bool_or(c.selection_policy='legacy-exact-source-system-v1'),false) \
			AS legacy FROM edda_catalog.source_system_coverage c \
			JOIN edda_catalog.system_catalog s ON s.id=c.system_id \
			WHERE c.artifact_key=$1 \
			AND s.system_address=($2::text)::numeric AND c.tier=$3",
		)
		.bind(&self.key)
		.bind(address.to_string())
		.bind(self.tier.as_str())
		.fetch_one(db)
		.await?;
		Ok(if retained.get("evicted") {
			EarlierImport::Evicted
		} else if retained.get::<i64, _>("tiers") > 0 && !retained.get::<bool, _>("legacy") {
			EarlierImport::Retained
		} else {
			EarlierImport::Unaudited
		})
	}

	/// `record` is the system as JSON, and `original` the whole line it came from.
	async fn merge_system(
		&self,
		db: &mut PgConnection,
		address: SystemAddress,
		mut system: SystemObservation,
		record: &Value,
		original: &Value,
	) -> Result<()> {
		let id: i64 = sqlx::query_scalar(
			"INSERT INTO edda_catalog.system_catalog(system_address,canonical_name) \
			VALUES(($1::text)::numeric,$2) ON CONFLICT(system_address) \
			DO UPDATE SET system_address=EXCLUDED.system_address \
			RETURNING id",
		)
		.bind(address.to_string())
		.bind(&system.name)
		.fetch_one(&mut *db)
		.await?;
		sqlx::query(
			"INSERT INTO edda_catalog.system_name_alias(system_id,normalized_name,\
			observed_name,artifact_key) VALUES($1,lower($2),$2,$3) \
			ON CONFLICT DO NOTHING",
		)
		.bind(id)
		.bind(&system.name)
		.bind(&self.key)
		.execute(&mut *db)
		.await?;
		identity::record_system(db, &self.key, id, &system).await?;
		identity::resolve_quarantine(db, &self.key, record, id, None).await?;

		let supplied = system
			.bodies
			.take()
			.filter(|_| self.tier != DetailTier::SystemCoordinates);
		let mut bodies = Vec::new();
		let mut unresolved = false;
		if let Some(supplied) = supplied {
			let count = supplied.len();
			bodies = self.identify_bodies(db, id, supplied, original).await?;
			unresolved = bodies.len() < count;
			system.bodies = Some(bodies.iter().map(|body| body.observation.clone()).collect());
		}
		let drafts = coverage::ImportScope {
			tier: self.tier,
			families: &self.extract.families,
			quarantined: self.extract.quarantine.is_some(),
			chunk: self.mode.is_chunk(),
		}
		.drafts(&system, unresolved)?;
		sqlx::query("INSERT INTO edda_catalog.system_source VALUES($1,$2) ON CONFLICT DO NOTHING")
			.bind(&self.key)
			.bind(id)
			.execute(&mut *db)
			.await?;
		for body in &bodies {
			self.merge_body(db, id, body).await?;
		}
		sqlx::query(
			"INSERT INTO edda_catalog.body_parent_observation(artifact_key,system_id,\
			child_body_id,depth,parent_kind,parent_game_body_id,parent_body_id) \
			SELECT o.artifact_key,b.system_id,b.id,p.ordinality::integer-1,e.key,\
			e.value::numeric,parent.id \
			FROM edda_catalog.body_observation o \
			JOIN edda_catalog.body_catalog b ON b.id=o.body_id \
			CROSS JOIN LATERAL jsonb_array_elements(o.source_parent_chain) WITH ORDINALITY \
			p(value,ordinality) \
			CROSS JOIN LATERAL jsonb_each_text(p.value) e(key,value) \
			LEFT JOIN edda_catalog.body_catalog parent ON parent.system_id=b.system_id \
			AND parent.game_body_id::numeric=e.value::numeric \
			WHERE o.artifact_key=$1 AND b.system_id=$2 \
			ON CONFLICT DO NOTHING",
		)
		.bind(&self.key)
		.bind(id)
		.execute(&mut *db)
		.await?;
		let position_observed_at = system.position_ly.and(system.observed_at.as_deref());
		coverage::record(
			db,
			&self.key,
			id,
			self.generation,
			position_observed_at,
			drafts,
			self.extract.quarantine.is_some(),
		)
		.await?;
		projection::activate(
			db,
			&self.key,
			id,
			self.tier != DetailTier::SystemCoordinates,
		)
		.await?;
		identity::project_system(db, id, self.generation).await?;
		identity::validate_selected_tree(db, id).await
	}

	/// Finds the game identity of each body. A body without one is quarantined and
	/// left out of the result.
	async fn identify_bodies(
		&self,
		db: &mut PgConnection,
		system: i64,
		bodies: Vec<BodyObservation>,
		original: &Value,
	) -> Result<Vec<IdentifiedBody>> {
		let mut identified = Vec::with_capacity(bodies.len());
		for (ordinal, mut body) in bodies.into_iter().enumerate() {
			// Prove the complete original normalization before admission
			// strips composition. It cannot be reconstructed from retained
			// rows after tier selection or eviction.
			let complete = original["system"]["bodies"]
				.get(ordinal)
				.context("original normalized body missing")?
				.clone();
			if self.tier == DetailTier::BodyDetails {
				body.material_percent = None;
			}
			let admitted = serde_json::to_value(&body)?;
			body.game_body_id =
				identity::game_body_id(db, &self.extract.provider, system, &body).await?;
			let Some(id) = body.game_body_id else {
				identity::quarantine(
					db,
					&self.key,
					"body",
					Some(system),
					body.provider_id.as_deref(),
					admitted,
					"unresolved_provider_body_identity",
				)
				.await?;
				continue;
			};
			identified.push(IdentifiedBody {
				id,
				observation: body,
				admitted,
				complete,
			});
		}
		Ok(identified)
	}

	#[expect(
		clippy::too_many_lines,
		reason = "Its statements are more than its lines used to show; it should be split"
	)]
	async fn merge_body(
		&self,
		db: &mut PgConnection,
		system: i64,
		IdentifiedBody {
			id: game_id,
			observation: body,
			admitted,
			complete,
		}: &IdentifiedBody,
	) -> Result<()> {
		let game_id = i64::try_from(game_id.0).context("game body ID outside supported range")?;
		let id: Option<i64> = sqlx::query_scalar(
			"INSERT INTO edda_catalog.body_catalog AS existing(system_id,game_body_id,body_address,canonical_name)
			 VALUES($1,$2,($3::text)::numeric,$4)
			 ON CONFLICT(system_id,game_body_id) DO UPDATE
			 SET body_address=COALESCE(existing.body_address,EXCLUDED.body_address)
			 WHERE existing.body_address IS NULL
			    OR EXCLUDED.body_address IS NULL
			    OR existing.body_address=EXCLUDED.body_address
			 RETURNING id",
		)
		.bind(system)
		.bind(game_id)
		.bind(body.body_address.map(|id| id.to_string()))
		.bind(&body.name)
		.fetch_optional(&mut *db)
		.await?;
		let id = id.context(
			"body address conflict requires explicit reconciliation; no observation attached",
		)?;
		ensure!(
			!body.name.is_empty() && body.name.len() <= 512,
			"invalid public body name"
		);
		sqlx::query(
			"INSERT INTO edda_catalog.body_name_alias(body_id,observed_name,artifact_key) \
			VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
		)
		.bind(id)
		.bind(&body.name)
		.bind(&self.key)
		.execute(&mut *db)
		.await?;
		identity::record_body(db, &self.key, system, id, &self.extract.provider, body).await?;
		identity::resolve_quarantine(db, &self.key, admitted, system, Some(id)).await?;
		let parents = body
			.parents
			.as_ref()
			.map(serde_json::to_value)
			.transpose()?
			.map(Json);
		sqlx::query(
			"INSERT INTO edda_catalog.body_observation(artifact_key,body_id,observed_name,\
			landable,arrival_distance_ls,temperature_k,observed_at,source_parent_chain,\
			materials_supplied,body_type,sub_type,materials_retained,normalized_body_sha256) \
			VALUES($1,$2,$3,$4,$5,$6,($7::text)::timestamptz,$8,$9,$10,$11,$12,\
			encode(sha256(convert_to('normalized-body-v1:'||edda_retention.import_body_shape($13::jsonb,\
			'body_materials')::text,'UTF8')),'hex')) ON CONFLICT(artifact_key,body_id) \
			DO UPDATE SET \
			normalized_body_sha256=COALESCE(edda_catalog.body_observation.normalized_body_sha256,\
			EXCLUDED.normalized_body_sha256),\
			materials_retained=edda_catalog.body_observation.materials_retained \
			OR EXCLUDED.materials_retained,materials_supplied=CASE WHEN \
			EXCLUDED.materials_retained THEN EXCLUDED.materials_supplied ELSE \
			edda_catalog.body_observation.materials_supplied END,\
			body_type=COALESCE(edda_catalog.body_observation.body_type,EXCLUDED.body_type),\
			sub_type=COALESCE(edda_catalog.body_observation.sub_type,EXCLUDED.sub_type) \
			WHERE edda_catalog.body_observation.normalized_body_sha256 IS NULL \
			OR NOT edda_catalog.body_observation.materials_retained \
			OR edda_catalog.body_observation.body_type IS NULL \
			OR edda_catalog.body_observation.sub_type IS NULL",
		)
		.bind(&self.key)
		.bind(id)
		.bind(&body.name)
		.bind(body.landable)
		.bind(
			body.arrival_distance_ls
				.map(edd_domain::ArrivalDistanceLs::get),
		)
		.bind(
			body.surface_temperature_k
				.map(edd_domain::TemperatureK::get),
		)
		.bind(&body.observed_at)
		.bind(parents)
		.bind(body.material_percent.is_some())
		.bind(&body.body_type)
		.bind(&body.sub_type)
		.bind(self.tier == DetailTier::BodyMaterials)
		.bind(complete)
		.execute(&mut *db)
		.await?;
		for (material, percent) in body.material_percent.iter().flatten() {
			let statement = if edd_domain::MaterialKey::new(material)?
				.raw_grade()
				.is_some()
			{
				"INSERT INTO edda_catalog.body_material_observation \
				VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING"
			} else {
				"INSERT INTO edda_catalog.unresolved_material_observation(artifact_key,\
				body_id,provider_material_key,percent) VALUES($1,$2,$3,$4) \
				ON CONFLICT DO NOTHING"
			};
			sqlx::query(statement)
				.bind(&self.key)
				.bind(id)
				.bind(material)
				.bind(percent.get())
				.execute(&mut *db)
				.await?;
		}
		Ok(())
	}

	/// Checks that the extract was what its manifest and the request promised, and
	/// publishes a new catalog generation if anything changed.
	async fn finish(self, db: &mut PgConnection) -> Result<ImportReceipt> {
		let manifest = &self.extract.manifest;
		ensure!(
			manifest["systems_selected"].as_u64() == Some(self.counts.systems)
				&& manifest["bodies_selected"].as_u64() == Some(self.counts.bodies),
			"extract count mismatch"
		);
		if let Some(selection) = self.mode.selection() {
			ensure!(
				self.seen == selection.systems,
				"prepared source does not contain the entire frozen scope"
			);
		}
		if self.counts.merged > 0 || !self.already_loaded {
			sqlx::query("UPDATE edda_catalog.catalog_state SET generation=$1 WHERE singleton")
				.bind(self.generation)
				.execute(&mut *db)
				.await?;
		}
		let pending = sqlx::query(
			"SELECT count(*) FILTER(WHERE entity_kind='system' AND resolved_system_id IS \
			NULL) AS systems,count(*) FILTER(WHERE entity_kind='body' AND resolved_body_id \
			IS NULL) AS bodies \
			FROM edda_catalog.unresolved_public_entity \
			WHERE artifact_key=$1",
		)
		.bind(&self.key)
		.fetch_one(&mut *db)
		.await?;
		let unresolved_systems = u64::try_from(pending.get::<i64, _>("systems"))?;
		let unresolved_bodies = u64::try_from(pending.get::<i64, _>("bodies"))?;
		if !self.already_loaded
			&& self.mode.covers_source()
			&& self.extract.quarantine.is_none()
			&& unresolved_systems == 0
			&& unresolved_bodies == 0
		{
			regional_coverage::record_source_sphere(
				db,
				&self.key,
				manifest,
				&self.extract.families,
			)
			.await?;
		}
		Ok(ImportReceipt {
			artifact_key: self.key,
			already_loaded: self.already_loaded,
			rehydrated_systems: self.counts.rehydrated,
			audited_systems: self.counts.audited,
			systems: self.counts.systems,
			bodies: self.counts.bodies,
			scanned_bytes: self.counts.scanned_bytes,
			discarded_systems: self.counts.discarded,
			merged_systems: self.counts.merged,
			coverage: ImportCoverage::Partial,
			unresolved_systems,
			unresolved_bodies,
			quarantined_records: None,
			source_eof_verified: None,
			normalization_complete: None,
		})
	}
}
