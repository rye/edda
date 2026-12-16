//! Backend-only market lifecycle. Callers provide normalized, resolved identities;
//! no directory admission, transport capture, credentials or application activation.
//!
//! Allocation checks are cooperative. Deletes/rollback never imply reclaimed
//! blocks. A postcheck failure returns an error and rolls back logical changes;
//! the next operation measures the still allocated blocks again.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, TimeDelta};
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use edda_galaxy_contract::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
#[path = "markets_codec.rs"]
mod value_codec;
use sqlx::{Connection, PgConnection, Row};

const OVERALL_MARGIN_BYTES: u64 = 20 * 1024 * 1024 * 1024;

/// Disjoint, externally verified charges. None means unknown and refuses writes.
/// `overall_other_bytes` includes source, WAL, rollback and the 20 GiB margin,
/// excluding the market relations and the three market file charges below.
/// The lead owns collecting these measurements under its filesystem ledger lock.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
/// File-ledger selector. None means all markets at/before the expiry cutoff;
/// Some means this market's payloads at/before the eviction clock. No file I/O.
#[derive(Serialize, Debug, Clone)]
pub struct FileCleanup {
	pub market: Option<MarketKey>,
	pub observed_through: String,
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct ReceiptClocks {
	pub captured_at: Option<String>,
	pub received_at: Option<String>,
}
#[derive(Debug)]
pub struct MaintenanceReport {
	pub expired_heads: u64,
	pub evicted_markets: u64,
	/// Only committed removals; caller maps these keys to its one-pool file ledger.
	pub cleanup: Vec<FileCleanup>,
	pub payload_target_reached: bool,
	pub allocation: AllocationReport,
}
#[derive(Debug, Clone, Serialize)]
pub struct CommodityMatch {
	pub key: MarketKey,
	pub system: SystemKey,
	pub station_name: Option<String>,
	pub observed_at: String,
	pub distance_ly: f64,
	pub values: CommodityValues,
	pub system_name: Option<Fact<String>>,
	pub position_ly: Fact<PositionLy>,
	pub station_type: Option<Fact<String>>,
	pub support: BTreeSet<Support>,
	pub market_position: Fact<SystemKey>,
}
#[derive(Debug)]
pub struct HistoryGap {
	pub kind: String,
	pub first: String,
	pub last: String,
}
#[derive(Debug)]
pub struct HistoryReport {
	pub observations: Vec<MarketObservation>,
	pub auxiliary: Vec<AuxiliaryMarketObservation>,
	pub gaps: Vec<HistoryGap>,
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
	fn check(
		&self,
		now: &str,
		relation_bytes: u64,
		ceiling_bytes: Option<u64>,
	) -> Result<AllocationReport> {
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
			ceiling_bytes.is_none_or(|ceiling| overall <= ceiling),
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

/// Sum each ordinary market table's total size once. `pg_total_relation_size`
/// includes its heap, FSM/VM, indexes and TOAST (including TOAST indexes).
/// Do not sum `pg_toast` or index catalog rows separately.
///
/// # Errors
/// Returns an error if the market allocation cannot be measured or represented as a byte count.
pub async fn allocated_bytes(db: &mut PgConnection) -> Result<u64> {
	let bytes: i64 = sqlx::query_scalar("SELECT coalesce(sum(pg_total_relation_size(c.oid)),0)::bigint FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_market' AND c.relkind='r'")
		.fetch_one(db).await?;
	Ok(bytes.try_into()?)
}
async fn allocation(db: &mut PgConnection, charges: &VerifiedCharges) -> Result<AllocationReport> {
	audit_allocation_with_ceiling(db, charges, Some(OVERALL_CEILING_BYTES)).await
}

/// Read-only sync-root admission with an explicit overall ceiling policy.
/// The market cap, ledger freshness, and measured reserve still apply.
///
/// # Errors
/// Returns an error if allocation cannot be measured or the ledger exceeds the admission bounds.
pub async fn audit_allocation_with_ceiling(
	db: &mut PgConnection,
	charges: &VerifiedCharges,
	ceiling_bytes: Option<u64>,
) -> Result<AllocationReport> {
	let now: String = sqlx::query_scalar(
		"SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(&mut *db)
	.await?;
	charges.check(&now, allocated_bytes(db).await?, ceiling_bytes)
}

/// Read-only cooperative admission audit. Uses the same fresh-charge, market
/// allocation, fixed overall ceiling and reserve rules as writers and queries.
/// It takes no writer locks, changes no clocks and claims no filesystem quota.
///
/// # Errors
/// Returns an error if verified charges or the locked market allocation cannot be validated.
pub async fn audit_allocation(
	db: &mut PgConnection,
	charges: &VerifiedCharges,
) -> Result<AllocationReport> {
	allocation(db, charges).await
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
		let head =
			MarketHead {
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
								value: super::codec::decode_preserving_numbers(
									&value_codec::payload("commodity", value, false)?,
								)?,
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

fn auxiliary_kind(kind: AuxiliaryMarketKind) -> &'static str {
	match kind {
		AuxiliaryMarketKind::Shipyard => "shipyard",
		AuxiliaryMarketKind::Outfitting => "outfitting",
	}
}
struct Snapshot<'a> {
	key: MarketKey,
	kind: &'a str,
	location: SystemKey,
	fact: Fact<Value>,
}
impl Snapshot<'_> {
	fn digest(&self) -> Result<String> {
		semantic_hash(&(self.location, &self.fact.value))
	}
	fn bytes(&self, physical: bool) -> Result<usize> {
		let observation = if self.kind == "commodity" {
			CommerceObservation::Commodity(MarketObservation {
				key: self.key,
				location: self.location,
				snapshot: Fact {
					value: super::codec::decode_preserving_numbers(&self.fact.value)?,
					observed_at: self.fact.observed_at.clone(),
					support: self.fact.support.clone(),
				},
			})
		} else {
			CommerceObservation::Auxiliary(AuxiliaryMarketObservation {
				key: self.key,
				location: self.location,
				kind: match self.kind {
					"shipyard" => AuxiliaryMarketKind::Shipyard,
					"outfitting" => AuxiliaryMarketKind::Outfitting,
					_ => anyhow::bail!("invalid auxiliary kind"),
				},
				snapshot: self.fact.clone(),
			})
		};
		if physical {
			encoded_bytes(&physical_input(&observation)?, MARKET_MAX_SNAPSHOT_BYTES)
		} else {
			encoded_bytes(&observation, MARKET_MAX_SNAPSHOT_BYTES)
		}
	}
}
async fn receipts(
	db: &mut PgConnection,
	snapshot: &Snapshot<'_>,
	time: &str,
	digest: &str,
	clocks: &BTreeMap<String, ReceiptClocks>,
) -> Result<()> {
	for witness in &snapshot.fact.support {
		let supplied = clocks
			.get(&witness.record_sha256)
			.cloned()
			.unwrap_or_default();
		let captured = normalized_time(supplied.captured_at.as_deref())?;
		let received = normalized_time(supplied.received_at.as_deref())?;
		sqlx::query("INSERT INTO edda_market.receipt VALUES(decode($1,'hex'),$2::edda_galaxy_v1.world,$3,$4,$5,decode($6,'hex'),$7,$8) ON CONFLICT(source_digest,world,market_id,kind,observed_at,observation_digest) DO UPDATE SET captured_at=least(edda_market.receipt.captured_at COLLATE \"C\",excluded.captured_at COLLATE \"C\"),received_at=least(edda_market.receipt.received_at COLLATE \"C\",excluded.received_at COLLATE \"C\")")
			.bind(&witness.record_sha256).bind(world(snapshot.key.world)).bind(snapshot.key.market_id.to_string()).bind(snapshot.kind).bind(time).bind(digest).bind(captured).bind(received).execute(&mut *db).await?;
	}
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "payload retention, history and head updates share the established write order"
)]
async fn snapshot(
	db: &mut PgConnection,
	mut input: Snapshot<'_>,
	clock: &MarketClock,
	clocks: &BTreeMap<String, ReceiptClocks>,
	write_bytes: &mut usize,
) -> Result<MarketDisposition> {
	input.fact.validate()?;
	ensure!(
		input.key.world == input.location.world,
		"cross-world market location"
	);
	input.bytes(false)?;
	input.bytes(true)?;
	let eligibility = clock.classify_observation(input.fact.observed_at.as_deref())?;
	if eligibility != MarketDisposition::Applied {
		return Ok(eligibility);
	}
	let time = normalized_time(input.fact.observed_at.as_deref())?.unwrap();
	input.fact.observed_at = Some(time.clone());
	let digest = input.digest()?;
	// The SQL predicate pins world/market/kind before the common rank kernel.
	let row=sqlx::query("SELECT h.observed_at::text,encode(h.digest,'hex') AS digest,h.payload_time IS NOT NULL AS retained,o.payload,o.system_address::text,o.support FROM edda_market.head h LEFT JOIN edda_market.observation o ON (o.world,o.market_id,o.kind,o.observed_at,o.digest)=(h.world,h.market_id,h.kind,h.payload_time,h.payload_digest) WHERE h.world=$1::edda_galaxy_v1.world AND h.market_id=$2 AND h.kind=$3")
		.bind(world(input.key.world)).bind(input.key.market_id.to_string()).bind(input.kind).fetch_optional(&mut *db).await?;
	let disposition = if input.kind == "commodity" {
		let observation = MarketObservation {
			key: input.key,
			location: input.location,
			snapshot: Fact {
				value: super::codec::decode_preserving_numbers(&input.fact.value)?,
				observed_at: Some(time.clone()),
				support: input.fact.support.clone(),
			},
		};
		MarketHead::reconcile(load_head(db, input.key).await?, observation, clock)?.1
	} else if let Some(row) = &row {
		let at: String = row.try_get("observed_at")?;
		let hash: String = row.try_get("digest")?;
		ensure!(
			normalized_time(Some(&at))?.as_deref() == Some(at.as_str()),
			"noncanonical auxiliary head time"
		);
		if let Some(payload) = row.try_get::<Option<Value>, _>("payload")? {
			let retained = Snapshot {
				key: input.key,
				kind: input.kind,
				location: SystemKey {
					world: input.key.world,
					address: row.try_get::<String, _>("system_address")?.parse()?,
				},
				fact: Fact {
					value: value_codec::payload(input.kind, payload, false)?,
					observed_at: Some(at.clone()),
					support: serde_json::from_value(row.try_get("support")?)?,
				},
			};
			retained.fact.validate()?;
			retained.bytes(false)?;
			retained.bytes(true)?;
			ensure!(
				retained.digest()? == hash,
				"auxiliary head payload hash mismatch"
			);
		}
		match compare_observation_rank(Some(&at), &hash, Some(&time), &digest)? {
			std::cmp::Ordering::Less => MarketDisposition::Older,
			std::cmp::Ordering::Equal => {
				if row.try_get::<bool, _>("retained")? {
					MarketDisposition::Equivalent
				} else {
					MarketDisposition::EvictedReplay
				}
			}
			std::cmp::Ordering::Greater => MarketDisposition::Applied,
		}
	} else {
		MarketDisposition::Applied
	};
	if disposition == MarketDisposition::EvictedReplay {
		return Ok(disposition);
	}
	if disposition == MarketDisposition::Older
		&& row.as_ref().is_some_and(|r| !r.get::<bool, _>("retained"))
	{
		return Ok(disposition);
	}
	identity(db, input.key, clock).await?;
	let existing:Option<Value>=sqlx::query_scalar("SELECT support FROM edda_market.observation WHERE world=$1::edda_galaxy_v1.world AND market_id=$2 AND kind=$3 AND observed_at=$4 AND digest=decode($5,'hex')")
		.bind(world(input.key.world)).bind(input.key.market_id.to_string()).bind(input.kind).bind(&time).bind(&digest).fetch_optional(&mut *db).await?;
	if let Some(existing) = existing {
		input
			.fact
			.support
			.extend(serde_json::from_value::<std::collections::BTreeSet<Support>>(existing)?);
	}
	input.fact.validate()?;
	let bytes = input.bytes(false)?.max(input.bytes(true)?);
	*write_bytes = write_bytes.checked_add(bytes).context("batch overflow")?;
	ensure!(
		*write_bytes <= MARKET_MAX_BATCH_BYTES,
		"reconciled market batch exceeds 8 MiB"
	);
	let payload = value_codec::payload(input.kind, input.fact.value.clone(), true)?;
	sqlx::query("INSERT INTO edda_market.observation VALUES($1::edda_galaxy_v1.world,$2,$3,$4,decode($5,'hex'),$6,$7,$8,$9) ON CONFLICT(world,market_id,kind,observed_at,digest) DO UPDATE SET support=excluded.support,canonical_bytes=excluded.canonical_bytes")
		.bind(world(input.key.world)).bind(input.key.market_id.to_string()).bind(input.kind).bind(&time).bind(&digest).bind(input.location.address.to_string()).bind(payload).bind(i32::try_from(bytes)?).bind(serde_json::to_value(&input.fact.support)?).execute(&mut *db).await?;
	receipts(db, &input, &time, &digest, clocks).await?;
	if disposition == MarketDisposition::Applied {
		sqlx::query("INSERT INTO edda_market.head(world,market_id,kind,observed_at,digest,payload_time,payload_digest) VALUES($1::edda_galaxy_v1.world,$2,$3,$4,decode($5,'hex'),$4,decode($5,'hex')) ON CONFLICT(world,market_id,kind) DO UPDATE SET observed_at=excluded.observed_at,digest=excluded.digest,payload_time=excluded.payload_time,payload_digest=excluded.payload_digest")
			.bind(world(input.key.world)).bind(input.key.market_id.to_string()).bind(input.kind).bind(&time).bind(&digest).execute(&mut *db).await?;
	}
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
				support: input.fact.support,
			}),
		},
		clock,
	)
	.await?;
	Ok(disposition)
}
fn physical_input(input: &CommerceObservation) -> Result<Value> {
	let mut value = serde_json::to_value(input)?;
	let kind = match input {
		CommerceObservation::Commodity(_) => "commodity",
		CommerceObservation::Auxiliary(aux) => auxiliary_kind(aux.kind),
		CommerceObservation::Context(_) => return Ok(value),
	};
	let payload = &mut value["observation"]["snapshot"]["value"];
	*payload = value_codec::payload(kind, payload.take(), true)?;
	Ok(value)
}

/// Atomic bounded admission for all normalized snapshot kinds and context.
///
/// # Errors
/// Returns an error if the batch, clock, allocation, or database operation fails validation.
pub async fn ingest(
	db: &mut PgConnection,
	inputs: &[CommerceObservation],
	now: &str,
	charges: &VerifiedCharges,
) -> Result<WriteReport> {
	ingest_with_receipts(db, inputs, now, charges, None).await
}

/// Receipt clocks are original evidence keyed by `Support.record_sha256`, never
/// processing time or freshness. Replay preserves the earliest known clock.
///
/// # Errors
/// Returns an error if the batch, receipt clocks, allocation, or database operation is invalid.
pub async fn ingest_with_receipts(
	db: &mut PgConnection,
	inputs: &[CommerceObservation],
	now: &str,
	charges: &VerifiedCharges,
	clocks: Option<&BTreeMap<String, ReceiptClocks>>,
) -> Result<WriteReport> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	let report = ingest_tx(&mut tx, inputs, now, charges, clocks).await?;
	tx.commit().await?;
	Ok(report)
}

/// Join an explicitly SQLx-owned import transaction through a savepoint. The
/// caller acquires `MARKET_ADVISORY_LOCK` before any directory/root locks; neither
/// this release nor a storage release is durable before the outer checkpoint commit.
///
/// # Errors
/// Returns an error if an input, receipt clock, or allocation is invalid, or the transaction
/// cannot apply the writes.
#[expect(
	clippy::too_many_lines,
	reason = "expiry, allocation and application share the market lock and transaction order"
)]
pub async fn ingest_tx(
	tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
	inputs: &[CommerceObservation],
	now: &str,
	charges: &VerifiedCharges,
	clocks: Option<&BTreeMap<String, ReceiptClocks>>,
) -> Result<WriteReport> {
	let empty = BTreeMap::new();
	let clocks = clocks.unwrap_or(&empty);
	ensure!(clocks.len() <= 4096, "receipt clock count bound exceeded");
	let receipt_bytes = encoded_bytes(clocks, MARKET_MAX_BATCH_BYTES)?;
	for (digest, clocks) in clocks {
		ensure!(
			digest.len() == 64
				&& digest
					.bytes()
					.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
			"invalid source receipt digest"
		);
		normalized_time(clocks.captured_at.as_deref())?;
		normalized_time(clocks.received_at.as_deref())?;
	}
	let mut bytes = receipt_bytes;
	let mut physical_bytes = receipt_bytes;
	for input in inputs {
		physical_bytes = physical_bytes
			.checked_add(encoded_bytes(
				&physical_input(input)?,
				MARKET_MAX_SNAPSHOT_BYTES,
			)?)
			.context("batch overflow")?;
		bytes = bytes
			.checked_add(encoded_bytes(input, MARKET_MAX_SNAPSHOT_BYTES)?)
			.context("batch overflow")?;
	}
	ensure!(
		bytes <= MARKET_MAX_BATCH_BYTES && physical_bytes <= MARKET_MAX_BATCH_BYTES,
		"market batch exceeds 8 MiB"
	);
	ensure!(
		inputs.len() <= 4096,
		"market batch observation count exceeds bound"
	);
	let reversed: bool = sqlx::query_scalar("WITH own AS (SELECT ((classid::bigint<<32)|objid::bigint) AS key,mode FROM pg_catalog.pg_locks WHERE pid=pg_catalog.pg_backend_pid() AND locktype='advisory' AND objsubid=1 AND granted) SELECT EXISTS(SELECT 1 FROM own WHERE key=$1) AND NOT EXISTS(SELECT 1 FROM own WHERE key=$2 AND mode='ExclusiveLock')")
		.bind(DIRECTORY_ADVISORY_LOCK).bind(MARKET_ADVISORY_LOCK).fetch_one(&mut **tx).await?;
	ensure!(
		!reversed,
		"market lock must precede directory locks in an import transaction"
	);
	let mut tx = sqlx::Acquire::begin(tx).await?;
	let clock = lock_clock(&mut tx, now, charges).await?;
	let mut dispositions = Vec::new();
	let mut write_bytes = receipt_bytes;
	for input in inputs {
		match input {
			CommerceObservation::Commodity(input) => dispositions.push(
				snapshot(
					&mut tx,
					Snapshot {
						key: input.key,
						kind: "commodity",
						location: input.location,
						fact: Fact {
							value: serde_json::to_value(&input.snapshot.value)?,
							observed_at: input.snapshot.observed_at.clone(),
							support: input.snapshot.support.clone(),
						},
					},
					&clock,
					clocks,
					&mut write_bytes,
				)
				.await?,
			),
			CommerceObservation::Context(input) => {
				write_bytes = write_bytes
					.checked_add(encoded_bytes(input, MARKET_MAX_SNAPSHOT_BYTES)?)
					.context("batch overflow")?;
				ensure!(
					write_bytes <= MARKET_MAX_BATCH_BYTES,
					"reconciled market batch exceeds 8 MiB"
				);
				context(&mut tx, input, &clock).await?;
			}
			CommerceObservation::Auxiliary(input) => {
				ensure!(
					!input.snapshot.value.is_null(),
					"missing/null auxiliary payload; defer source observation"
				);
				dispositions.push(
					snapshot(
						&mut tx,
						Snapshot {
							key: input.key,
							kind: auxiliary_kind(input.kind),
							location: input.location,
							fact: input.snapshot.clone(),
						},
						&clock,
						clocks,
						&mut write_bytes,
					)
					.await?,
				);
			}
		}
	}
	let identities: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.identity")
		.fetch_one(&mut *tx)
		.await?;
	ensure!(
		u64::try_from(identities).is_ok_and(|n| n <= MARKET_MAX_HEADS),
		"market metadata cap exhausted"
	);
	// Validation must not change constraint modes in the outer caller. Match
	// the storage writer's rollback-only probe rather than releasing that SET.
	let mut probe = sqlx::Acquire::begin(&mut tx).await?;
	sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
		.execute(&mut *probe)
		.await?;
	probe.rollback().await?;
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
/// At most 4096 market evictions per call; repeat when `payload_target_reached` is false.
/// Cleanup selectors describe committed payload removals, never filesystem actions.
///
/// # Errors
/// Returns an error for invalid maintenance bounds, allocation failures, or database errors.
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
	let mut cleanup = vec![FileCleanup {
		market: None,
		observed_through: deadline.clone(),
	}];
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
	let stale:Vec<(String,String)>=sqlx::query_as("SELECT a.world::text,a.market_id::text FROM edda_market.access a WHERE a.last_access COLLATE \"C\"<=$1 COLLATE \"C\" AND NOT EXISTS(SELECT 1 FROM edda_market.head h WHERE (h.world,h.market_id)=(a.world,a.market_id)) AND NOT EXISTS(SELECT 1 FROM edda_market.position p WHERE (p.world,p.market_id)=(a.world,a.market_id) AND p.observed_at COLLATE \"C\">$1 COLLATE \"C\")").bind(&deadline).fetch_all(&mut *tx).await?;
	for (w, id) in stale {
		for table in ["position", "station_context", "access", "identity"] {
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"DELETE FROM edda_market.{table} WHERE world=$1::edda_galaxy_v1.world AND market_id=$2"
			)))
			.bind(&w)
			.bind(&id)
			.execute(&mut *tx)
			.await?;
		}
	}
	let mut evicted_markets = 0;
	let mut payload_target_reached = false;
	while evicted_markets < 4096 {
		let retained: i64 = sqlx::query_scalar(
			"SELECT coalesce(sum(canonical_bytes),0)::bigint FROM edda_market.observation",
		)
		.fetch_one(&mut *tx)
		.await?;
		if u64::try_from(retained).is_ok_and(|n| n <= retained_payload_target) {
			payload_target_reached = true;
			break;
		}
		let row=sqlx::query("SELECT a.world::text,a.market_id::text FROM edda_market.access a WHERE EXISTS(SELECT 1 FROM edda_market.observation o WHERE (o.world,o.market_id)=(a.world,a.market_id)) ORDER BY a.last_access COLLATE \"C\",a.world,a.market_id LIMIT 1").fetch_one(&mut *tx).await?;
		let key = MarketKey {
			world: serde_json::from_value(Value::String(row.try_get("world")?))?,
			market_id: row.try_get::<String, _>("market_id")?.parse()?,
		};
		evict(&mut tx, key).await?;
		cleanup.push(FileCleanup {
			market: Some(key),
			observed_through: clock.high_water.clone(),
		});
		encoded_bytes(&cleanup, 2 * 1024 * 1024)?;
		allocation(&mut tx, charges).await?;
		evicted_markets += 1;
	}
	sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
		.execute(&mut *tx)
		.await?;
	let allocation = allocation(&mut tx, charges).await?;
	tx.commit().await?;
	Ok(MaintenanceReport {
		expired_heads,
		evicted_markets,
		cleanup,
		payload_target_reached,
		allocation,
	})
}

/// Sole commodity backend: exact-head current view before stock/radius/LIMIT.
/// One owned repeatable-read transaction, with only approved bookkeeping writes.
///
/// # Errors
/// Returns an error if the query or market evidence is invalid, allocation cannot be verified,
/// or SQL fails.
pub async fn query(
	db: &mut PgConnection,
	selected_world: World,
	query: &CommodityQuery,
	charges: &VerifiedCharges,
) -> Result<Vec<CommodityMatch>> {
	Ok(query_page(db, selected_world, query, charges)
		.await?
		.matches)
}
struct QueryPage {
	matches: Vec<CommodityMatch>,
	index_coverage: IndexCoverage,
	detail_coverage: DetailCoverage,
}
async fn query_page(
	db: &mut PgConnection,
	selected_world: World,
	query: &CommodityQuery,
	charges: &VerifiedCharges,
) -> Result<QueryPage> {
	for attempt in 0..3 {
		match query_once(db, selected_world, query, charges).await {
			Err(error)
				if attempt < 2
					&& error
						.downcast_ref::<sqlx::Error>()
						.and_then(sqlx::Error::as_database_error)
						.is_some_and(|e| e.code().as_deref() == Some("40001")) => {}
			result => return result,
		}
	}
	unreachable!()
}
async fn query_once(
	db: &mut PgConnection,
	selected_world: World,
	query: &CommodityQuery,
	charges: &VerifiedCharges,
) -> Result<QueryPage> {
	query_page_boundary(
		db,
		selected_world,
		query,
		charges,
		std::future::ready(Ok(())),
	)
	.await
}
// One private pause between candidate lookup and directory reconciliation proves
// the request snapshot against a concurrent legacy overlay writer.
#[expect(
	clippy::too_many_lines,
	reason = "clock, allocation, coverage and results must share the transaction snapshot and proof boundary"
)]
async fn query_page_boundary<F: std::future::Future<Output = Result<()>>>(
	db: &mut PgConnection,
	selected_world: World,
	query: &CommodityQuery,
	charges: &VerifiedCharges,
	boundary: F,
) -> Result<QueryPage> {
	ensure!(
		query.side.is_buy(),
		"commodity sell search requires the legacy galaxy layout"
	);
	ensure!(
		query.min_pad.is_none() && query.max_arrival_ls.is_none() && !query.allow_inferred_pads,
		"commodity station capability filters require the legacy galaxy layout"
	);
	ensure!(
		query
			.center_ly
			.iter()
			.all(|n| n.is_finite() && n.abs() <= 1e7)
			&& query.radius_ly.is_finite()
			&& (0.0..=100_000.0).contains(&query.radius_ly),
		"invalid commodity centre/radius"
	);
	ensure!(
		(1..=1000).contains(&query.limit),
		"commodity result limit must be 1..1000"
	);
	let commodity = super::super::symbol(&query.commodity);
	ensure!(
		!commodity.is_empty() && query.commodity.len() <= 128,
		"invalid commodity"
	);
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(MARKET_ADVISORY_LOCK)
		.execute(&mut *tx)
		.await?;
	allocation(&mut tx, charges).await?;
	sqlx::query(
		"UPDATE edda_market.control SET clock_high_water=edda_market.effective_now() WHERE singleton",
	)
	.execute(&mut *tx)
	.await?;
	let now: String = sqlx::query_scalar("SELECT edda_market.effective_now()")
		.fetch_one(&mut *tx)
		.await?;
	let max_market_age = u64::try_from(MARKET_MAX_AGE_SECONDS)?;
	let max_age = query
		.max_age_seconds
		.unwrap_or(max_market_age)
		.min(max_market_age);
	let oldest = (DateTime::parse_from_rfc3339(&now)?
		- TimeDelta::seconds(i64::try_from(max_age)?))
	.to_rfc3339_opts(SecondsFormat::Nanos, true);
	let mut after = String::new();
	let mut result: Vec<CommodityMatch> = Vec::new();
	let mut boundary = Some(boundary);
	loop {
		let rows = sqlx::query(include_str!("commodity_candidates.sql"))
			.bind(world(selected_world))
			.bind(&commodity)
			.bind(&oldest)
			.bind(query.center_ly[0])
			.bind(query.center_ly[1])
			.bind(query.center_ly[2])
			.bind(query.radius_ly)
			.bind(query.min_stock.to_string())
			.bind(query.include_carriers)
			.bind(&after)
			.fetch_all(&mut *tx)
			.await?;
		let done = rows.len() < 32;
		if let Some(pause) = boundary.take() {
			pause.await?;
		}
		for row in rows {
			after = row.try_get("market_id")?;
			let key = MarketKey {
				world: selected_world,
				market_id: after.parse()?,
			};
			let system = SystemKey {
				world: selected_world,
				address: row.try_get::<String, _>("system_address")?.parse()?,
			};
			let (system_name, position) = super::read::effective_directory(&mut tx, system).await?;
			let Some(position_ly) = position else {
				continue;
			};
			let p = position_ly.value;
			let distance_ly = ((p.x - query.center_ly[0]).powi(2)
				+ (p.y - query.center_ly[1]).powi(2)
				+ (p.z - query.center_ly[2]).powi(2))
			.sqrt();
			if distance_ly > query.radius_ly {
				continue;
			}
			let market_position = Fact {
				value: system,
				observed_at: row.try_get("position_time")?,
				support: serde_json::from_value(row.try_get("position_support")?)?,
			};
			market_position.validate()?;
			result.push(CommodityMatch {
				key,
				system,
				system_name,
				position_ly,
				station_name: row.try_get("station_name")?,
				observed_at: row.try_get("observed_at")?,
				distance_ly,
				values: super::codec::decode_preserving_numbers(&value_codec::commodity_values(
					row.try_get("values")?,
					false,
				)?)?,
				station_type: row
					.try_get::<Option<Value>, _>("station_type")?
					.map(serde_json::from_value)
					.transpose()?,
				support: serde_json::from_value(row.try_get("support")?)?,
				market_position,
			});
			result.sort_by(|a, b| {
				a.distance_ly
					.total_cmp(&b.distance_ly)
					.then_with(|| {
						a.system
							.address
							.to_string()
							.cmp(&b.system.address.to_string())
					})
					.then_with(|| {
						a.key
							.market_id
							.to_string()
							.cmp(&b.key.market_id.to_string())
					})
			});
			result.truncate(query.limit as usize);
			encoded_bytes(&result, MARKET_MAX_BATCH_BYTES)?;
		}
		if done {
			break;
		}
	}
	for hit in &result {
		sqlx::query("UPDATE edda_market.access SET last_access=greatest(last_access COLLATE \"C\",$3 COLLATE \"C\") WHERE world=$1::edda_galaxy_v1.world AND market_id=$2")
			.bind(world(selected_world)).bind(hit.key.market_id.to_string()).bind(&now).execute(&mut *tx).await?;
	}
	allocation(&mut tx, charges).await?;
	let (index_coverage, detail_coverage) = super::coverage::load(&mut tx, selected_world).await?;
	tx.commit().await?;
	Ok(QueryPage {
		matches: result,
		index_coverage,
		detail_coverage,
	})
}

#[cfg(test)]
async fn query_boundary<F: std::future::Future<Output = Result<()>>>(
	db: &mut PgConnection,
	selected_world: World,
	query: &CommodityQuery,
	charges: &VerifiedCharges,
	boundary: F,
) -> Result<Vec<CommodityMatch>> {
	Ok(
		query_page_boundary(db, selected_world, query, charges, boundary)
			.await?
			.matches,
	)
}

/// Existing application response shape with canonical support and independent
/// coverage. The caller supplies the short-lived measured allocation ledger.
///
/// # Errors
/// Returns an error if the query or stored market evidence is invalid, or SQL or serialization
/// fails.
pub async fn find_commodity(
	db: &mut PgConnection,
	q: &CommodityQuery,
	charges: &VerifiedCharges,
) -> Result<Value> {
	let page = query_page(db, World::Live, q, charges).await?;
	let results: Vec<Value> = page.matches.into_iter().map(|m| {
		let p = m.position_ly.value;
		serde_json::json!({"system_address":m.system.address,"system_name":m.system_name.as_ref().map(|f| &f.value),
			"coords":[p.x,p.y,p.z],"distance_ly":m.distance_ly,"market_id":m.key.market_id,
			"station_name":m.station_name,"station_type":m.station_type.map(|f|f.value),
			"commodity":{"stock":m.values.stock,"demand":m.values.demand,"buyPrice":m.values.buy_price,"sellPrice":m.values.sell_price,"extensions":m.values.extensions},
			"stock":m.values.stock,"timestamp":m.observed_at,"provenance":m.support,
			"position_provenance":m.market_position,"system_provenance":{"name":m.system_name,"coords":m.position_ly},
			"provenance_format":"canonical-support-v1","coverage":"partial"})
	}).collect();
	let response = serde_json::json!({"results":results,"world":"live","coverage":"partial",
		"index_coverage":page.index_coverage,"detail_coverage":page.detail_coverage,
		"limitations":["Retained observations only; market coverage is partial and availability is not live.","Observations expire after 30 days and may be evicted earlier; older history is never a stock fallback."],"query":q});
	encoded_bytes(&response, MARKET_MAX_BATCH_BYTES)?;
	Ok(response)
}

/// Bounded page of retained commodity and auxiliary history with the coarse gaps and cutoff.
/// No fallback is ever performed from this report into the commodity resolver.
///
/// # Errors
/// Returns an error if the limit is out of range or the history cannot be read or decoded.
pub async fn history(db: &mut PgConnection, key: MarketKey, limit: u32) -> Result<HistoryReport> {
	ensure!(limit <= 256, "history page bound exceeded");
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.execute(&mut *tx)
		.await?;
	let age_cutoff = sqlx::query_scalar("SELECT edda_market.age_cutoff()")
		.fetch_one(&mut *tx)
		.await?;
	let rows=sqlx::query("SELECT kind,observed_at::text,system_address::text,payload,support,encode(digest,'hex') AS digest FROM edda_market.retained_history WHERE world=$1::edda_galaxy_v1.world AND market_id=$2 ORDER BY observed_at COLLATE \"C\" DESC,digest DESC LIMIT $3").bind(world(key.world)).bind(key.market_id.to_string()).bind(i64::from(limit)).fetch_all(&mut *tx).await?;
	let mut observations = Vec::new();
	let mut auxiliary = Vec::new();
	for row in rows {
		let kind: String = row.try_get("kind")?;
		let location = SystemKey {
			world: key.world,
			address: row.try_get::<String, _>("system_address")?.parse()?,
		};
		let fact = Fact {
			value: value_codec::payload(&kind, row.try_get("payload")?, false)?,
			observed_at: Some(row.try_get("observed_at")?),
			support: serde_json::from_value(row.try_get("support")?)?,
		};
		fact.validate()?;
		ensure!(
			semantic_hash(&(location, &fact.value))? == row.try_get::<String, _>("digest")?,
			"market history payload hash mismatch"
		);
		if kind == "commodity" {
			observations.push(MarketObservation {
				key,
				location,
				snapshot: Fact {
					value: super::codec::decode_preserving_numbers(&fact.value)?,
					observed_at: fact.observed_at,
					support: fact.support,
				},
			});
		} else {
			auxiliary.push(AuxiliaryMarketObservation {
				key,
				location,
				kind: match kind.as_str() {
					"shipyard" => AuxiliaryMarketKind::Shipyard,
					"outfitting" => AuxiliaryMarketKind::Outfitting,
					_ => anyhow::bail!("invalid auxiliary kind"),
				},
				snapshot: fact,
			});
		}
	}
	let gap_rows=sqlx::query("SELECT kind,gap_first::text,gap_last::text FROM edda_market.head WHERE world=$1::edda_galaxy_v1.world AND market_id=$2 AND gap_first IS NOT NULL").bind(world(key.world)).bind(key.market_id.to_string()).fetch_all(&mut *tx).await?;
	let gaps = gap_rows
		.into_iter()
		.map(|r| {
			Ok(HistoryGap {
				kind: r.try_get("kind")?,
				first: r.try_get("gap_first")?,
				last: r.try_get("gap_last")?,
			})
		})
		.collect::<Result<Vec<_>>>()?;
	tx.commit().await?;
	Ok(HistoryReport {
		observations,
		auxiliary,
		gaps,
		age_cutoff,
		complete: false,
	})
}

#[cfg(test)]
#[path = "commodity_tests.rs"]
mod commodity_tests;
#[cfg(test)]
#[path = "markets_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "market_transaction_tests.rs"]
mod transaction_tests;

#[cfg(test)]
#[path = "query_coverage_tests.rs"]
mod coverage_tests;
