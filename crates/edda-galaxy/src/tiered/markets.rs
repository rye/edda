//! Backend-only market lifecycle. Callers provide normalized, resolved identities;
//! no directory admission, transport capture, credentials or application activation.
//!
//! Allocation checks are cooperative. Deletes/rollback never imply reclaimed
//! blocks. A postcheck failure returns an error and rolls back logical changes;
//! the next operation measures the still allocated blocks again.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, TimeDelta};
use edda_galaxy_contract::*;
use serde_json::Value;
use sqlx::{Connection, PgConnection, Row};

const OVERALL_MARGIN_BYTES: u64 = 20 * 1024 * 1024 * 1024;

/// Disjoint, externally verified charges. None means unknown and refuses writes.
/// `overall_other_bytes` includes source, WAL, rollback and the 20 GiB margin,
/// excluding the market relations and the three market file charges below.
/// The lead owns collecting these measurements under its filesystem ledger lock.
#[derive(Debug, Clone)]
pub struct VerifiedCharges {
	pub measured_at: String,
	pub valid_until: String,
	pub latest_history_bytes: Option<u64>,
	pub staging_bytes: Option<u64>,
	pub backup_bytes: Option<u64>,
	pub overall_other_bytes: Option<u64>,
	pub free_bytes: Option<u64>,
}
#[derive(Debug, Clone)]
pub struct AllocationReport {
	pub relation_bytes: u64,
	pub external_bytes: u64,
	pub total_bytes: u64,
}
#[derive(Debug)]
pub struct WriteReport {
	pub dispositions: Vec<MarketDisposition>,
	pub allocation: AllocationReport,
}
#[derive(Debug)]
pub struct MaintenanceReport {
	pub expired_heads: u64,
	pub evicted_markets: u64,
	pub allocation: AllocationReport,
}
#[derive(Debug, Clone)]
pub struct CommodityMatch {
	pub key: MarketKey,
	pub system: SystemKey,
	pub station_name: Option<String>,
	pub observed_at: String,
	pub distance_ly: f64,
	pub values: CommodityValues,
}
#[derive(Debug)]
pub struct HistoryReport {
	pub observations: Vec<MarketObservation>,
	pub gaps: Vec<(String, String)>,
	pub age_cutoff: String,
	/// Retention gaps and the directory never establish source completeness.
	pub complete: bool,
}

fn world(world: World) -> &'static str {
	match world {
		World::Live => "live",
		World::Legacy => "legacy",
		World::Unknown => "unknown",
	}
}
fn cutoff(clock: &MarketClock) -> Result<String> {
	Ok((DateTime::parse_from_rfc3339(&clock.high_water)?
		- TimeDelta::seconds(MARKET_MAX_AGE_SECONDS))
	.to_rfc3339_opts(SecondsFormat::Nanos, true))
}
impl VerifiedCharges {
	fn check(&self, now: &str, relation_bytes: u64) -> Result<AllocationReport> {
		let measured = normalized_time(Some(&self.measured_at))?.unwrap();
		let until = normalized_time(Some(&self.valid_until))?.unwrap();
		ensure!(
			DateTime::parse_from_rfc3339(&until)? - DateTime::parse_from_rfc3339(&measured)?
				<= TimeDelta::seconds(60),
			"external ledger validity exceeds 60 seconds"
		);
		ensure!(
			measured.as_str() <= now && now <= until.as_str(),
			"stale external allocation ledger"
		);
		let external_bytes = [
			self.latest_history_bytes,
			self.staging_bytes,
			self.backup_bytes,
		]
		.into_iter()
		.try_fold(0u64, |sum, n| {
			sum.checked_add(n.context("unknown external market charge")?)
				.context("allocation overflow")
		})?;
		let total_bytes = relation_bytes
			.checked_add(external_bytes)
			.context("allocation overflow")?;
		ensure!(
			total_bytes
				.checked_add(MARKET_IN_FLIGHT_BYTES)
				.context("allocation overflow")?
				<= MARKET_BUDGET_BYTES,
			"market reserve exhausted; stop admission (deletion is not reclamation)"
		);
		ensure!(
			self.overall_other_bytes
				.context("unknown overall allocation")?
				>= OVERALL_MARGIN_BYTES,
			"overall ledger omits reserved 20 GiB margin"
		);
		let overall = total_bytes
			.checked_add(
				self.overall_other_bytes
					.context("unknown overall allocation")?,
			)
			.and_then(|n| n.checked_add(MARKET_IN_FLIGHT_BYTES))
			.context("allocation overflow")?;
		ensure!(
			overall <= OVERALL_CEILING_BYTES,
			"overall allocation exhausted"
		);
		ensure!(
			self.free_bytes.context("unknown free space")?
				>= MARKET_IN_FLIGHT_BYTES + OVERALL_MARGIN_BYTES,
			"insufficient free space reserve and overall margin"
		);
		Ok(AllocationReport {
			relation_bytes,
			external_bytes,
			total_bytes,
		})
	}
}

/// Sum each ordinary market table's total size once. pg_total_relation_size
/// includes its heap, FSM/VM, indexes and TOAST (including TOAST indexes).
/// Do not sum pg_toast or index catalog rows separately.
pub async fn allocated_bytes(db: &mut PgConnection) -> Result<u64> {
	let bytes: i64 = sqlx::query_scalar("SELECT coalesce(sum(pg_total_relation_size(c.oid)),0)::bigint FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_market' AND c.relkind='r'")
		.fetch_one(db).await?;
	Ok(bytes.try_into()?)
}
async fn allocation(db: &mut PgConnection, charges: &VerifiedCharges) -> Result<AllocationReport> {
	let now: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut *db)
	.await?;
	charges.check(&now, allocated_bytes(db).await?)
}
async fn lock_clock(
	db: &mut PgConnection,
	now: &str,
	charges: &VerifiedCharges,
) -> Result<MarketClock> {
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(MARKET_ADVISORY_LOCK)
		.execute(&mut *db)
		.await?;
	allocation(db, charges).await?;
	let now = normalized_time(Some(now))?.unwrap();
	let old: Option<String> = sqlx::query_scalar(
		"SELECT clock_high_water::text FROM edda_market.control WHERE singleton FOR UPDATE",
	)
	.fetch_optional(&mut *db)
	.await?;
	let mut clock = MarketClock::new(&now)?;
	if let Some(old) = old {
		clock.advance(&old)?;
	}
	// Never allow a caller-controlled fixture clock to lower the production floor.
	let actual: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut *db)
	.await?;
	clock.advance(&actual)?;
	sqlx::query("INSERT INTO edda_market.control(singleton,budget_bytes,clock_high_water) VALUES(true,1073741824,$1) ON CONFLICT(singleton) DO UPDATE SET clock_high_water=excluded.clock_high_water")
		.bind(&clock.high_water).execute(db).await?;
	Ok(clock)
}
async fn identity(db: &mut PgConnection, key: MarketKey, clock: &MarketClock) -> Result<()> {
	sqlx::query(
		"INSERT INTO edda_market.identity VALUES($1::edda_galaxy_v1.world,$2) ON CONFLICT DO NOTHING",
	)
	.bind(world(key.world))
	.bind(key.market_id.to_string())
	.execute(&mut *db)
	.await?;
	sqlx::query("INSERT INTO edda_market.access VALUES($1::edda_galaxy_v1.world,$2,$3) ON CONFLICT(world,market_id) DO UPDATE SET last_access=greatest(edda_market.access.last_access COLLATE \"C\",excluded.last_access COLLATE \"C\")").bind(world(key.world)).bind(key.market_id.to_string()).bind(&clock.high_water).execute(db).await?;
	Ok(())
}
async fn context(
	db: &mut PgConnection,
	incoming: &MarketContext,
	clock: &MarketClock,
) -> Result<()> {
	incoming.validate()?;
	identity(db, incoming.key, clock).await?;
	let row = sqlx::query("SELECT name,station_type,carrier_docking_access FROM edda_market.station_context WHERE world=$1::edda_galaxy_v1.world AND market_id=$2").bind(world(incoming.key.world)).bind(incoming.key.market_id.to_string()).fetch_optional(&mut *db).await?;
	let decode = |name: &str| -> Result<Option<Fact<String>>> {
		row.as_ref()
			.map(|r| r.try_get::<Option<Value>, _>(name))
			.transpose()?
			.flatten()
			.map(serde_json::from_value)
			.transpose()
			.map_err(Into::into)
	};
	let mut current = MarketContext {
		key: incoming.key,
		name: decode("name")?,
		station_type: decode("station_type")?,
		carrier_docking_access: decode("carrier_docking_access")?,
		location: load_position(db, incoming.key).await?,
	};
	current.reconcile(incoming)?;
	sqlx::query("INSERT INTO edda_market.station_context VALUES($1::edda_galaxy_v1.world,$2,$3,$4,$5) ON CONFLICT(world,market_id) DO UPDATE SET name=excluded.name,station_type=excluded.station_type,carrier_docking_access=excluded.carrier_docking_access")
		.bind(world(current.key.world)).bind(current.key.market_id.to_string())
		.bind(current.name.as_ref().map(serde_json::to_value).transpose()?).bind(current.station_type.as_ref().map(serde_json::to_value).transpose()?).bind(current.carrier_docking_access.as_ref().map(serde_json::to_value).transpose()?).execute(&mut *db).await?;
	if let Some(position) = current.location {
		sqlx::query("INSERT INTO edda_market.position VALUES($1::edda_galaxy_v1.world,$2,$3,$4,decode($5,'hex'),$6) ON CONFLICT(world,market_id) DO UPDATE SET system_address=excluded.system_address,observed_at=excluded.observed_at,digest=excluded.digest,support=excluded.support")
			.bind(world(current.key.world)).bind(current.key.market_id.to_string()).bind(position.value.address.to_string()).bind(normalized_time(position.observed_at.as_deref())?).bind(semantic_hash(&position.value)?).bind(serde_json::to_value(&position.support)?).execute(db).await?;
	}
	Ok(())
}
async fn load_position(db: &mut PgConnection, key: MarketKey) -> Result<Option<Fact<SystemKey>>> {
	let row = sqlx::query("SELECT system_address::text,observed_at::text,support FROM edda_market.position WHERE world=$1::edda_galaxy_v1.world AND market_id=$2").bind(world(key.world)).bind(key.market_id.to_string()).fetch_optional(db).await?;
	row.map(|r| {
		Ok(Fact {
			value: SystemKey {
				world: key.world,
				address: r.try_get::<String, _>("system_address")?.parse()?,
			},
			observed_at: r.try_get("observed_at")?,
			support: serde_json::from_value(r.try_get("support")?)?,
		})
	})
	.transpose()
}
async fn load_head(db: &mut PgConnection, key: MarketKey) -> Result<Option<MarketHead>> {
	let row = sqlx::query("SELECT h.observed_at::text,encode(h.digest,'hex') AS digest,o.system_address::text,o.payload,o.support FROM edda_market.head h LEFT JOIN edda_market.observation o ON (o.world,o.market_id,o.kind,o.observed_at,o.digest)=(h.world,h.market_id,h.kind,h.payload_time,h.payload_digest) WHERE h.world=$1::edda_galaxy_v1.world AND h.market_id=$2 AND h.kind='commodity'").bind(world(key.world)).bind(key.market_id.to_string()).fetch_optional(db).await?;
	row.map(|r| {
		let observed_at: String = r.try_get("observed_at")?;
		let payload: Option<Value> = r.try_get("payload")?;
		let head = MarketHead {
			key,
			observed_at: observed_at.clone(),
			digest: r.try_get("digest")?,
			payload: payload
				.map(|value| -> Result<_> {
					Ok(MarketObservation {
						key,
						location: SystemKey {
							world: key.world,
							address: r.try_get::<String, _>("system_address")?.parse()?,
						},
						snapshot: Fact {
							value: serde_json::from_value(value)?,
							observed_at: Some(observed_at),
							support: serde_json::from_value(r.try_get("support")?)?,
						},
					})
				})
				.transpose()?,
		};
		head.validate()?;
		Ok(head)
	})
	.transpose()
}

// Until a shared market Value codec is approved, fail closed on unknown numeric
// payloads whose JSONB normalization could change semantic hashes. No competing
// physical codec or silent loss is introduced in this bounded implementation.
fn safe_json(value: &Value) -> Result<()> {
	match value {
		Value::Number(_) => {
			anyhow::bail!("market extension numeric codec requires lead contract decision")
		}
		Value::Array(a) => {
			for v in a {
				safe_json(v)?;
			}
		}
		Value::Object(o) => {
			for v in o.values() {
				safe_json(v)?;
			}
		}
		_ => (),
	}
	Ok(())
}
fn safe_snapshot(snapshot: &CommoditySnapshot) -> Result<()> {
	for v in snapshot.extensions.values().chain(
		snapshot
			.commodities
			.values()
			.flat_map(|v| v.extensions.values()),
	) {
		safe_json(v)?;
	}
	Ok(())
}
async fn commodity(
	db: &mut PgConnection,
	input: &MarketObservation,
	clock: &MarketClock,
) -> Result<MarketDisposition> {
	safe_snapshot(&input.snapshot.value)?;
	let current = load_head(db, input.key).await?;
	let (head, disposition) = MarketHead::reconcile(current, input.clone(), clock)?;
	if matches!(
		disposition,
		MarketDisposition::Future
			| MarketDisposition::UnknownTime
			| MarketDisposition::Expired
			| MarketDisposition::EvictedReplay
	) {
		return Ok(disposition);
	}
	identity(db, input.key, clock).await?;
	let time = normalized_time(input.snapshot.observed_at.as_deref())?.unwrap();
	let digest = input.payload_digest()?;
	// Older payloads are still historical observations unless the current marker
	// was evicted; no old payload is allowed to rehydrate a market after eviction.
	let head = head.unwrap();
	if head.payload.is_none() {
		return Ok(disposition);
	}
	let mut support = input.snapshot.support.clone();
	let existing:Option<Value>=sqlx::query_scalar("SELECT support FROM edda_market.observation WHERE world=$1::edda_galaxy_v1.world AND market_id=$2 AND kind='commodity' AND observed_at=$3 AND digest=decode($4,'hex')").bind(world(input.key.world)).bind(input.key.market_id.to_string()).bind(&time).bind(&digest).fetch_optional(&mut *db).await?;
	if let Some(existing) = existing {
		support.extend(serde_json::from_value::<std::collections::BTreeSet<Support>>(existing)?);
	}
	let supported = Fact {
		value: input.snapshot.value.clone(),
		observed_at: Some(time.clone()),
		support,
	};
	supported.validate()?;
	let bytes = encoded_bytes(&supported, MARKET_MAX_SNAPSHOT_BYTES)?;
	sqlx::query("INSERT INTO edda_market.observation VALUES($1::edda_galaxy_v1.world,$2,'commodity',$3,decode($4,'hex'),$5,$6,$7,$8) ON CONFLICT(world,market_id,kind,observed_at,digest) DO UPDATE SET support=excluded.support,canonical_bytes=excluded.canonical_bytes")
		.bind(world(input.key.world)).bind(input.key.market_id.to_string()).bind(&time).bind(&digest).bind(input.location.address.to_string()).bind(serde_json::to_value(&supported.value)?).bind(bytes as i32).bind(serde_json::to_value(&supported.support)?).execute(&mut *db).await?;
	for witness in &input.snapshot.support {
		sqlx::query("INSERT INTO edda_market.receipt(source_digest,world,market_id,kind,observed_at,observation_digest,received_at) VALUES(decode($1,'hex'),$2::edda_galaxy_v1.world,$3,'commodity',$4,decode($5,'hex'),to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z') ON CONFLICT DO NOTHING")
			.bind(&witness.record_sha256).bind(world(input.key.world)).bind(input.key.market_id.to_string()).bind(&time).bind(&digest).execute(&mut *db).await?;
	}
	sqlx::query("INSERT INTO edda_market.head(world,market_id,kind,observed_at,digest,payload_time,payload_digest) VALUES($1::edda_galaxy_v1.world,$2,'commodity',$3,decode($4,'hex'),$3,decode($4,'hex')) ON CONFLICT(world,market_id,kind) DO UPDATE SET observed_at=excluded.observed_at,digest=excluded.digest,payload_time=excluded.payload_time,payload_digest=excluded.payload_digest")
		.bind(world(head.key.world)).bind(head.key.market_id.to_string()).bind(&head.observed_at).bind(&head.digest).execute(&mut *db).await?;
	context(
		db,
		&MarketContext {
			key: input.key,
			name: None,
			station_type: None,
			carrier_docking_access: None,
			location: Some(Fact {
				value: input.location,
				observed_at: Some(time),
				support: input.snapshot.support.clone(),
			}),
		},
		clock,
	)
	.await?;
	Ok(disposition)
}

/// Atomic bounded admission. Auxiliary observations defer until the lead freezes
/// their digest/reducer interface; no alternate ranking implementation is used.
pub async fn ingest(
	db: &mut PgConnection,
	inputs: &[CommerceObservation],
	now: &str,
	charges: &VerifiedCharges,
) -> Result<WriteReport> {
	let mut bytes = 0usize;
	for input in inputs {
		bytes = bytes
			.checked_add(encoded_bytes(input, MARKET_MAX_SNAPSHOT_BYTES)?)
			.context("batch overflow")?;
	}
	ensure!(
		bytes <= MARKET_MAX_BATCH_BYTES,
		"market batch exceeds 8 MiB"
	);
	ensure!(
		inputs.len() <= 4096,
		"market batch observation count exceeds bound"
	);
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	let clock = lock_clock(&mut tx, now, charges).await?;
	let mut dispositions = Vec::new();
	for input in inputs {
		match input {
			CommerceObservation::Commodity(input) => {
				dispositions.push(commodity(&mut tx, input, &clock).await?)
			}
			CommerceObservation::Context(input) => {
				context(&mut tx, input, &clock).await?;
			}
			CommerceObservation::Auxiliary(_) => {
				anyhow::bail!("auxiliary head digest/reducer requires lead contract decision")
			}
		}
	}
	let identities: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.identity")
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		identities as u64 <= MARKET_MAX_HEADS,
		"market metadata cap exhausted"
	);
	sqlx::raw_sql("SET CONSTRAINTS ALL IMMEDIATE")
		.execute(&mut *tx)
		.await?;
	let allocation = allocation(&mut tx, charges).await?;
	tx.commit().await?;
	Ok(WriteReport {
		dispositions,
		allocation,
	})
}

async fn evict(db: &mut PgConnection, key: MarketKey) -> Result<()> {
	// Store coarse gaps before deleting payloads. Marker rank remains unchanged.
	sqlx::query("UPDATE edda_market.head h SET payload_time=NULL,payload_digest=NULL,gap_first=least(h.gap_first COLLATE \"C\",g.first COLLATE \"C\"),gap_last=greatest(h.gap_last COLLATE \"C\",g.last COLLATE \"C\") FROM (SELECT kind,min(observed_at COLLATE \"C\") first,max(observed_at COLLATE \"C\") last FROM edda_market.observation WHERE world=$1::edda_galaxy_v1.world AND market_id=$2 GROUP BY kind) g WHERE h.world=$1::edda_galaxy_v1.world AND h.market_id=$2 AND h.kind=g.kind")
		.bind(world(key.world)).bind(key.market_id.to_string()).execute(&mut *db).await?;
	sqlx::query(
		"DELETE FROM edda_market.observation WHERE world=$1::edda_galaxy_v1.world AND market_id=$2",
	)
	.bind(world(key.world))
	.bind(key.market_id.to_string())
	.execute(db)
	.await?;
	Ok(())
}
/// Expire markers only after persisting the clock floor. Eviction target is an
/// explicit retained canonical-payload target, never a claim of reclaimed blocks.
/// Physical over-budget states refuse admission and require operator reclamation.
pub async fn maintain(
	db: &mut PgConnection,
	now: &str,
	charges: &VerifiedCharges,
	retained_payload_target: u64,
) -> Result<MaintenanceReport> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	let clock = lock_clock(&mut tx, now, charges).await?;
	let deadline = cutoff(&clock)?;
	let expired_heads = sqlx::query(
		"DELETE FROM edda_market.head WHERE observed_at COLLATE \"C\"<=$1 COLLATE \"C\"",
	)
	.bind(&deadline)
	.execute(&mut *tx)
	.await?
	.rows_affected();
	sqlx::query(
		"DELETE FROM edda_market.observation WHERE observed_at COLLATE \"C\"<=$1 COLLATE \"C\"",
	)
	.bind(&deadline)
	.execute(&mut *tx)
	.await?;
	// Bound orphaned names/positions/access, including context-only markets.
	let stale:Vec<(String,String)>=sqlx::query_as("SELECT a.world::text,a.market_id::text FROM edda_market.access a WHERE a.last_access COLLATE \"C\"<=$1 COLLATE \"C\" AND NOT EXISTS(SELECT 1 FROM edda_market.head h WHERE (h.world,h.market_id)=(a.world,a.market_id))").bind(&deadline).fetch_all(&mut *tx).await?;
	for (w, id) in stale {
		for table in ["position", "station_context", "access", "identity"] {
			sqlx::query(&format!(
				"DELETE FROM edda_market.{table} WHERE world=$1::edda_galaxy_v1.world AND market_id=$2"
			))
			.bind(&w)
			.bind(&id)
			.execute(&mut *tx)
			.await?;
		}
	}
	let mut evicted_markets = 0;
	loop {
		let retained: i64 = sqlx::query_scalar(
			"SELECT coalesce(sum(canonical_bytes),0)::bigint FROM edda_market.observation",
		)
		.fetch_one(&mut *tx)
		.await?;
		if retained as u64 <= retained_payload_target {
			break;
		}
		let row=sqlx::query("SELECT a.world::text,a.market_id::text FROM edda_market.access a WHERE EXISTS(SELECT 1 FROM edda_market.observation o WHERE (o.world,o.market_id)=(a.world,a.market_id)) ORDER BY a.last_access COLLATE \"C\",a.world,a.market_id LIMIT 1").fetch_one(&mut *tx).await?;
		evict(
			&mut tx,
			MarketKey {
				world: serde_json::from_value(Value::String(row.try_get("world")?))?,
				market_id: row.try_get::<String, _>("market_id")?.parse()?,
			},
		)
		.await?;
		evicted_markets += 1;
	}
	sqlx::raw_sql("SET CONSTRAINTS ALL IMMEDIATE")
		.execute(&mut *tx)
		.await?;
	let allocation = allocation(&mut tx, charges).await?;
	tx.commit().await?;
	Ok(MaintenanceReport {
		expired_heads,
		evicted_markets,
		allocation,
	})
}

/// Sole commodity backend: exact-head current view before stock/radius/LIMIT.
/// One owned repeatable-read transaction, with only approved bookkeeping writes.
pub async fn query(
	db: &mut PgConnection,
	selected_world: World,
	query: &CommodityQuery,
	charges: &VerifiedCharges,
) -> Result<Vec<CommodityMatch>> {
	ensure!(
		query.center_ly.iter().all(|n| n.is_finite())
			&& query.radius_ly.is_finite()
			&& query.radius_ly >= 0.0,
		"invalid commodity centre/radius"
	);
	ensure!(query.limit <= 1000, "commodity result limit exceeds bound");
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(MARKET_ADVISORY_LOCK)
		.execute(&mut *tx)
		.await?;
	allocation(&mut tx, charges).await?;
	// UPDATE requires no INSERT or broad write grant for the query role.
	sqlx::raw_sql(
		"UPDATE edda_market.control SET clock_high_water=edda_market.effective_now() WHERE singleton",
	)
	.execute(&mut *tx)
	.await?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut *tx)
		.await?;
	let max_age = query
		.max_age_seconds
		.unwrap_or(MARKET_MAX_AGE_SECONDS as u64)
		.min(MARKET_MAX_AGE_SECONDS as u64);
	let oldest = (DateTime::parse_from_rfc3339(&now)? - TimeDelta::seconds(max_age as i64))
		.to_rfc3339_opts(SecondsFormat::Nanos, true);
	let rows=sqlx::query("WITH candidates AS MATERIALIZED (SELECT c.*,sqrt(power(i.x-$4,2)+power(i.y-$5,2)+power(i.z-$6,2)) AS distance FROM edda_market.current c JOIN edda_galaxy_v1.system_index i ON (i.world,i.address)=(c.world,c.system_address) WHERE c.world=$1::edda_galaxy_v1.world AND c.kind='commodity') SELECT market_id::text,system_address::text,station_name,observed_at::text,payload->'commodities'->$2 AS values,distance FROM candidates WHERE observed_at COLLATE \"C\">$3 COLLATE \"C\" AND (payload->'commodities'->$2->>'stock')::numeric >= $7::numeric AND distance<=$8 AND ($9 OR coalesce(station_type->>'value','') NOT IN ('Fleet Carrier','FleetCarrier')) ORDER BY distance,market_id COLLATE \"C\" LIMIT $10")
		.bind(world(selected_world)).bind(&query.commodity).bind(oldest).bind(query.center_ly[0]).bind(query.center_ly[1]).bind(query.center_ly[2]).bind(query.min_stock.to_string()).bind(query.radius_ly).bind(query.include_carriers).bind(query.limit as i64).fetch_all(&mut *tx).await?;
	let mut result = Vec::new();
	for row in rows {
		let key = MarketKey {
			world: selected_world,
			market_id: row.try_get::<String, _>("market_id")?.parse()?,
		};
		sqlx::query("UPDATE edda_market.access SET last_access=greatest(last_access COLLATE \"C\",$3 COLLATE \"C\") WHERE world=$1::edda_galaxy_v1.world AND market_id=$2").bind(world(selected_world)).bind(key.market_id.to_string()).bind(&now).execute(&mut *tx).await?;
		result.push(CommodityMatch {
			key,
			system: SystemKey {
				world: selected_world,
				address: row.try_get::<String, _>("system_address")?.parse()?,
			},
			station_name: row.try_get("station_name")?,
			observed_at: row.try_get("observed_at")?,
			distance_ly: row.try_get("distance")?,
			values: serde_json::from_value(row.try_get("values")?)?,
		});
	}
	allocation(&mut tx, charges).await?;
	tx.commit().await?;
	Ok(result)
}

/// Bounded page of retained commodity history with the coarse gaps and cutoff.
/// No fallback is ever performed from this report into the commodity resolver.
pub async fn history(db: &mut PgConnection, key: MarketKey, limit: u32) -> Result<HistoryReport> {
	ensure!(limit <= 256, "history page bound exceeded");
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.execute(&mut *tx)
		.await?;
	let age_cutoff = sqlx::query_scalar("SELECT edda_market.age_cutoff()")
		.fetch_one(&mut *tx)
		.await?;
	let rows=sqlx::query("SELECT observed_at::text,system_address::text,payload,support FROM edda_market.retained_history WHERE world=$1::edda_galaxy_v1.world AND market_id=$2 AND kind='commodity' ORDER BY observed_at COLLATE \"C\" DESC,digest DESC LIMIT $3").bind(world(key.world)).bind(key.market_id.to_string()).bind(limit as i64).fetch_all(&mut *tx).await?;
	let mut observations = Vec::new();
	for row in rows {
		observations.push(MarketObservation {
			key,
			location: SystemKey {
				world: key.world,
				address: row.try_get::<String, _>("system_address")?.parse()?,
			},
			snapshot: Fact {
				value: serde_json::from_value(row.try_get("payload")?)?,
				observed_at: Some(row.try_get("observed_at")?),
				support: serde_json::from_value(row.try_get("support")?)?,
			},
		});
	}
	let gaps=sqlx::query_as("SELECT gap_first::text,gap_last::text FROM edda_market.head WHERE world=$1::edda_galaxy_v1.world AND market_id=$2 AND kind='commodity' AND gap_first IS NOT NULL").bind(world(key.world)).bind(key.market_id.to_string()).fetch_all(&mut *tx).await?;
	tx.commit().await?;
	Ok(HistoryReport {
		observations,
		gaps,
		age_cutoff,
		complete: false,
	})
}

#[cfg(test)]
#[path = "markets_tests.rs"]
mod tests;
