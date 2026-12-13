//! Compressed baseline snapshots. Relational rows scale with systems, not bodies.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use sqlx::postgres::PgQueryResult;
use std::{
	io::{Read, Write},
	sync::Arc,
	time::{Duration, Instant},
};

#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod precedence_tests;

pub(crate) const BASELINE_WRITE_LOCK: i64 = 3_671_360_037;

const MIB: usize = 1024 * 1024;
pub(crate) const MAX_DECODED: usize = 64 * MIB;
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct Record {
	pub(crate) system: Value,
	// Field stamps stay inside the compressed payload, never in body/index rows.
	pub(crate) stamps: BTreeMap<String, Value>,
}
#[derive(Serialize, Deserialize)]
struct StoredRecord {
	system: Value,
	stamps: BTreeMap<String, Value>,
}
fn pack(record: &Record) -> StoredRecord {
	let mut groups = BTreeMap::<String, Map<String, Value>>::new();
	for (p, stamp) in &record.stamps {
		let (scope, field) = p.rsplit_once('/').expect("field path");
		groups
			.entry(scope.into())
			.or_default()
			.insert(field.into(), stamp.clone());
	}
	StoredRecord {
		system: record.system.clone(),
		stamps: groups
			.into_iter()
			.map(|(p, m)| (p, compact_provenance(&m.into())))
			.collect(),
	}
}
fn unpack(stored: StoredRecord) -> Result<Record> {
	fn walk(
		value: &Value,
		prefix: &str,
		groups: &BTreeMap<String, Value>,
		stamps: &mut BTreeMap<String, Value>,
	) -> Result<()> {
		for (field, value) in value
			.as_object()
			.context("stored member must be an object")?
		{
			let p = path(prefix, field);
			if field == "bodies" || field == "stations" {
				for member in value
					.as_array()
					.context("stored members must be an array")?
				{
					walk(
						member,
						&path(&p, &member_key(member, field == "bodies")?),
						groups,
						stamps,
					)?;
				}
			} else if ["signals", "market", "shipyard", "outfitting"].contains(&field.as_str())
				&& value.is_object()
				&& (!is_body_count_map(prefix, field)
					|| groups.contains_key(&p)
					|| !groups.contains_key(prefix))
			{
				walk(value, &p, groups, stamps)?;
			} else {
				let group = groups.get(prefix).context("missing stored stamp group")?;
				let encoded = field.replace('~', "~0").replace('/', "~1");
				let index = usize::try_from(group["x"][encoded].as_u64().unwrap_or(0))
					.context("missing stored stamp")?;
				let stamp = group["v"].get(index).context("missing stored stamp")?;
				ensure!(
					stamp
						.as_array()
						.is_some_and(|a| a.len() == 2 && a.iter().all(Value::is_string)),
					"invalid stored stamp"
				);
				stamps.insert(p, stamp.clone());
			}
		}
		Ok(())
	}
	let mut stamps = BTreeMap::new();
	walk(&stored.system, "", &stored.stamps, &mut stamps)?;
	Ok(Record {
		system: stored.system,
		stamps,
	})
}
#[test]
fn stored_stamp_index_cannot_wrap_to_existing_entry() -> Result<()> {
	let stored = serde_json::from_value(json!({
		"system": {"name": "Synthetic"},
		"stamps": {"": {"v": [["2026-11-01T00:00:00Z", "fixture"]], "x": {"name": 1_u64 << 32}}}
	}))?;
	let Err(error) = unpack(stored) else {
		anyhow::bail!("out-of-range stamp index selected an existing stamp");
	};
	assert_eq!(error.to_string(), "missing stored stamp");
	Ok(())
}
pub(crate) fn path(parent: &str, field: &str) -> String {
	format!("{parent}/{}", field.replace('~', "~0").replace('/', "~1"))
}
pub(crate) fn stations(system: &Value) -> Result<Vec<(String, &Value)>> {
	fn add<'a>(
		stations: &mut Vec<(String, &'a Value)>,
		prefix: &str,
		member: &'a Value,
	) -> Result<()> {
		for station in member["stations"].as_array().into_iter().flatten() {
			stations.push((path(prefix, &member_key(station, false)?), station));
		}
		Ok(())
	}
	let mut stations = Vec::new();
	if let Some(bodies) = system.get("bodies").filter(|v| !v.is_null()) {
		for body in bodies.as_array().context("bodies must be an array")? {
			if body["stations"].as_array().is_some_and(|s| !s.is_empty()) {
				add(
					&mut stations,
					&path(&path("/bodies", &member_key(body, true)?), "stations"),
					body,
				)?;
			}
		}
	}
	add(&mut stations, "/stations", system)?;
	Ok(stations)
}

fn retained_station_patches<'a>(
	records: impl IntoIterator<Item = &'a Record>,
) -> Result<Vec<Patch>> {
	let mut patches = Vec::new();
	for record in records {
		patches.extend(crate::stations::retained_patches(
			&record.system,
			&record.stamps,
			false,
		)?);
	}
	Ok(patches)
}

fn source_time(value: &Value) -> Result<String> {
	value
		.get("updateTime")
		.or_else(|| value.get("date"))
		.filter(|v| !v.is_null())
		.map(timestamp)
		.transpose()
		.map(|v| v.unwrap_or_else(|| crate::UNKNOWN_SPANSH_TIME.into()))
}
fn member_key(value: &Value, bodies: bool) -> Result<String> {
	if bodies {
		if let Some(v) = value.get("bodyId").filter(|v| !v.is_null()) {
			return Ok(format!("body:{}", id(v)?));
		}
		return Ok(format!("id64:{}", id(&value["id64"])?));
	}
	id(&value["id"])
}
fn is_body_count_map(prefix: &str, field: &str) -> bool {
	field == "signals"
		&& prefix
			.strip_prefix("/bodies/")
			.and_then(|member| member.split_once('/'))
			.is_some_and(|(_, wrapper)| wrapper == "signals")
}
fn replace_body_counts(
	current: &mut Value,
	value: &Value,
	stamps: &mut BTreeMap<String, Value>,
	prefix: &str,
	time: &str,
	source: &str,
) -> u64 {
	let p = path(prefix, "signals");
	let legacy_time = stamps
		.get(&path(prefix, "updateTime"))
		.and_then(|stamp| stamp[0].as_str())
		.unwrap_or("");
	let previous = stamps.get(&p).and_then(|stamp| stamp[0].as_str());
	let decision = if previous.is_none() && time >= legacy_time {
		// A complete map supersedes the legacy key-by-key aggregate.
		Precedence::Incoming
	} else {
		observation_precedence(
			time,
			value,
			previous.unwrap_or(legacy_time),
			&current["signals"],
		)
	};
	match decision {
		Precedence::Incoming => {
			let children = format!("{p}/");
			let obsolete: Vec<_> = stamps
				.range(children.clone()..)
				.map(|(key, _)| key)
				.take_while(|key| key.starts_with(&children))
				.cloned()
				.collect();
			for key in obsolete {
				stamps.remove(&key);
			}
			current["signals"] = value.clone();
			stamps.insert(p, json!([time, source]));
		}
		Precedence::Older => return 1,
		Precedence::Keep => {}
	}
	0
}
fn clear_stale_genera(current: &mut Value, stamps: &mut BTreeMap<String, Value>, prefix: &str) {
	if is_body_count_map(prefix, "signals")
		&& let Some(count_time) = stamps
			.get(&path(prefix, "signals"))
			.and_then(|stamp| stamp[0].as_str())
		&& !crate::signals::has_biology(&current["signals"])
	{
		let genus_path = path(prefix, "genuses");
		if stamps
			.get(&genus_path)
			.and_then(|stamp| stamp[0].as_str())
			.is_some_and(|time| time <= count_time)
		{
			current
				.as_object_mut()
				.expect("reconciled object")
				.remove("genuses");
			stamps.remove(&genus_path);
		}
	}
}
// Replays may run with an earlier wall clock. Preserve the latest source
// timestamp of the certified batch, including nested baseline fields.
struct ReplayClock<'a> {
	latest: &'a str,
	maximum: String,
	complete: bool,
}

impl<'a> ReplayClock<'a> {
	fn new(latest: &'a str) -> Self {
		Self {
			latest,
			maximum: String::new(),
			complete: true,
		}
	}

	fn admit(&mut self, time: &str) -> bool {
		let admitted = !beyond_tolerance(time, self.latest);
		self.complete &= admitted;
		if admitted && time > self.maximum.as_str() {
			time.clone_into(&mut self.maximum);
		}
		admitted
	}
}

// Bump SPANSH_PROJECTION_VERSION when this reducer changes.
fn reconcile(
	current: &mut Value,
	incoming: &Value,
	stamps: &mut BTreeMap<String, Value>,
	prefix: &str,
	time: &str,
	source: &str,
	clock: &mut ReplayClock<'_>,
) -> Result<u64> {
	if !current.is_object() {
		*current = json!({});
	}
	let mut dropped = 0;
	for (field, value) in incoming
		.as_object()
		.context("baseline member must be an object")?
	{
		if value.is_null()
			|| (field == "genuses"
				&& is_body_count_map(prefix, "signals")
				&& value.as_array().is_some_and(Vec::is_empty))
		{
			// FSS lists provide no new genus evidence.
			continue;
		}
		let p = path(prefix, field);
		if field == "bodies" || field == "stations" {
			let bodies = field == "bodies";
			let mut members = BTreeMap::new();
			for old in current[field].as_array().into_iter().flatten() {
				members.insert(member_key(old, bodies)?, (old.clone(), false));
			}
			let incoming = value
				.as_array()
				.context("baseline members must be an array")?;
			for member in incoming {
				let key = member_key(member, bodies)?;
				let t = source_time(member)?;
				if !clock.admit(&t) {
					continue;
				}
				let (current_member, seen) = members
					.entry(key.clone())
					.or_insert_with(|| (json!({}), false));
				// A newer duplicate member can make its earlier occurrence
				// count as a rejection on a later replay.
				clock.complete &= !std::mem::replace(seen, true);
				dropped += reconcile(
					current_member,
					member,
					stamps,
					&path(&p, &key),
					&t,
					source,
					clock,
				)?;
			}
			if !members.is_empty() || incoming.is_empty() {
				current[field] = members
					.into_values()
					.map(|(member, _)| member)
					.collect::<Vec<_>>()
					.into();
			}
		} else if is_body_count_map(prefix, field) && value.is_object() {
			dropped += replace_body_counts(current, value, stamps, prefix, time, source);
		} else if ["signals", "market", "shipyard", "outfitting"].contains(&field.as_str())
			&& value.is_object()
		{
			let t = source_time(value)?;
			if clock.admit(&t) {
				dropped += reconcile(&mut current[field], value, stamps, &p, &t, source, clock)?;
			}
		} else {
			let previous_time = stamps.get(&p).and_then(|v| v[0].as_str()).unwrap_or("");
			match observation_precedence(time, value, previous_time, &current[field]) {
				Precedence::Incoming => {
					current[field] = value.clone();
					stamps.insert(p, json!([time, source]));
				}
				Precedence::Older => dropped += 1,
				Precedence::Keep => {}
			}
		}
	}
	clear_stale_genera(current, stamps, prefix);
	Ok(dropped)
}
pub(crate) fn decode(payload: &[u8]) -> Result<Vec<Record>> {
	let mut decoded = Vec::new();
	GzDecoder::new(payload)
		.take((MAX_DECODED + 1) as u64)
		.read_to_end(&mut decoded)?;
	ensure!(
		decoded.len() <= MAX_DECODED,
		"baseline decoded chunk exceeds bound"
	);
	serde_json::from_slice::<Vec<StoredRecord>>(&decoded)?
		.into_iter()
		.map(unpack)
		.collect()
}
pub(crate) async fn record(db: &mut PgConnection, address: &str) -> Result<Option<Record>> {
	let row = sqlx::query("SELECT c.payload,s.ordinal FROM edda_galaxy.baseline_system s JOIN edda_galaxy.baseline_chunk c ON c.hash=s.chunk WHERE s.address=$1")
		.bind(address).fetch_optional(db).await?;
	row.map(|r| {
		let ordinal = usize::try_from(r.get::<i32, _>(1)).context("invalid baseline ordinal")?;
		decode(&r.get::<Vec<u8>, _>(0))?
			.into_iter()
			.nth(ordinal)
			.context("invalid baseline ordinal")
	})
	.transpose()
}
type Membership = BTreeMap<String, (String, i32)>;

fn select_chunk_records(
	payload: &[u8],
	locations: impl IntoIterator<Item = (String, i32)>,
) -> Result<Vec<(String, i32, Record)>> {
	let decoded = decode(payload)?;
	locations
		.into_iter()
		.map(|(address, ordinal)| {
			let record = decoded
				.get(usize::try_from(ordinal).context("invalid baseline ordinal")?)
				.context("invalid baseline ordinal")?;
			Ok((address, ordinal, record.clone()))
		})
		.collect()
}

// Map each SQL row to its selected records before collecting the results,
// so unselected data from up to 64 old chunks is never retained in memory.
async fn chunk_records(
	db: &mut PgConnection,
	addresses: &[&str],
) -> Result<(Membership, BTreeMap<String, Record>)> {
	if addresses.is_empty() {
		return Ok((Membership::new(), BTreeMap::new()));
	}
	let rows = sqlx::query(
		"SELECT c.hash,c.payload,m.addresses,m.ordinals
		 FROM (
			SELECT chunk,array_agg(address ORDER BY address) AS addresses,
			       array_agg(ordinal ORDER BY address) AS ordinals
			FROM edda_galaxy.baseline_system WHERE address=ANY($1) GROUP BY chunk
		 ) m JOIN edda_galaxy.baseline_chunk c ON c.hash=m.chunk",
	)
	.bind(addresses)
	.map(|row: sqlx::postgres::PgRow| -> Result<_> {
		let hash: &str = row.get(0);
		let addresses: Vec<String> = row.get(2);
		let ordinals: Vec<i32> = row.get(3);
		let selected =
			select_chunk_records(row.get::<&[u8], _>(1), addresses.into_iter().zip(ordinals))?;
		Ok(selected
			.into_iter()
			.map(|(address, ordinal, record)| (address, (hash.to_owned(), ordinal), record))
			.collect::<Vec<_>>())
	})
	.fetch_all(db)
	.await?;
	let mut membership = Membership::new();
	let mut records = BTreeMap::new();
	for row in rows {
		for (address, location, record) in row? {
			membership.insert(address.clone(), location);
			records.insert(address, record);
		}
	}
	Ok((membership, records))
}

// Split membership and payload reads so their costs are measured separately.
async fn prepare_records(
	db: &mut PgConnection,
	addresses: &[&str],
) -> Result<(Membership, BTreeMap<String, Record>)> {
	if addresses.is_empty() {
		return Ok((Membership::new(), BTreeMap::new()));
	}
	let locations: Vec<(String, String, i32)> = measure(
		Phase::PrepareLookup,
		sqlx::query_as(
			"SELECT address, chunk, ordinal FROM edda_galaxy.baseline_system WHERE address=ANY($1)",
		)
		.bind(addresses)
		.fetch_all(&mut *db),
		|rows: &Vec<_>| rows.len() as u64,
	)
	.await?;
	let mut by_chunk = BTreeMap::<String, Vec<(String, i32)>>::new();
	let mut membership = Membership::new();
	for (address, hash, ordinal) in locations {
		membership.insert(address.clone(), (hash.clone(), ordinal));
		by_chunk.entry(hash).or_default().push((address, ordinal));
	}
	let mut records = BTreeMap::new();
	if !by_chunk.is_empty() {
		let distinct = by_chunk.len() as u64;
		let hashes: Vec<_> = by_chunk.keys().cloned().collect();
		measure(
			Phase::PreparePayload,
			async {
				let rows = sqlx::query(
					"SELECT hash, payload FROM edda_galaxy.baseline_chunk WHERE hash=ANY($1)",
				)
				.bind(&hashes)
				.map(|row: sqlx::postgres::PgRow| -> Result<()> {
					let hash: &str = row.get(0);
					let locations = by_chunk.remove(hash).context("unexpected baseline chunk")?;
					for (address, _, record) in
						select_chunk_records(row.get::<&[u8], _>(1), locations)?
					{
						records.insert(address, record);
					}
					Ok(())
				})
				.fetch_all(&mut *db)
				.await?;
				for row in rows {
					row?;
				}
				// Maintenance can remove an old payload between the two reads.
				anyhow::ensure!(
					by_chunk.is_empty(),
					"baseline payload changed during preparation"
				);
				Ok::<_, anyhow::Error>(())
			},
			|()| distinct,
		)
		.await?;
	}

	Ok((membership, records))
}

async fn write_membership(
	db: &mut PgConnection,
	addresses: &[&str],
	chunk: &str,
	replay: Option<(&SpanshSourceBatch, (&str, &str))>,
) -> Result<PgQueryResult, sqlx::Error> {
	let (incoming, digests, anchor, proof) =
		replay.map_or((&[][..], &[][..], None, None), |(source, evidence)| {
			(
				source.addresses.as_slice(),
				source.digests.as_ref(),
				Some(source.addresses[0].as_str()),
				Some(source.proof(evidence)),
			)
		});
	sqlx::query(
		"INSERT INTO edda_galaxy.baseline_system(address,chunk,ordinal,source_digest,source_batch)
		 SELECT m.address,$2,m.ordinal-1,decode(i.digest,'hex'),CASE WHEN m.address=$5 THEN $6::text[] END
		 FROM unnest($1::text[]) WITH ORDINALITY AS m(address,ordinal)
		 LEFT JOIN unnest($3::text[], $4::text[]) i(address,digest) USING (address)
		 ON CONFLICT(address) DO UPDATE SET chunk=excluded.chunk,ordinal=excluded.ordinal,
		 source_digest=excluded.source_digest,source_batch=excluded.source_batch",
	)
	.bind(addresses)
	.bind(chunk)
	.bind(incoming)
	.bind(digests)
	.bind(anchor)
	.bind(proof.as_ref().map(<[&str; 3]>::as_slice))
	.execute(db)
	.await
}

/// The exact object digests and ordered boundaries of one parser batch.
pub struct SpanshSourceBatch {
	addresses: Vec<String>,
	digests: Arc<[String]>,
	batch_digest: String,
}

impl SpanshSourceBatch {
	/// Build an ordered proof for the current Spansh projection.
	///
	/// # Errors
	/// Returns an error if the records, addresses, or digests are invalid.
	pub fn new(systems: &[Value], digests: Arc<[String]>) -> Result<Self> {
		Self::with_projection_version(systems, digests, SPANSH_PROJECTION_VERSION)
	}

	fn with_projection_version(
		systems: &[Value],
		digests: Arc<[String]>,
		version: u32,
	) -> Result<Self> {
		ensure!(
			systems.len() == digests.len() && !systems.is_empty(),
			"invalid Spansh digest batch"
		);
		let addresses: Vec<_> = systems
			.iter()
			.map(|value| id(&value["id64"]))
			.collect::<Result<_>>()?;
		let mut unique = addresses.clone();
		unique.sort_unstable();
		ensure!(
			!unique.windows(2).any(|pair| pair[0] == pair[1]),
			"duplicate system in chunk"
		);
		let mut hash = Sha256::new();
		hash.update(b"edda-legacy-spansh-replay");
		hash.update(version.to_be_bytes());
		for digest in digests.iter() {
			ensure!(
				digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
				"invalid Spansh SHA-256"
			);
			hash.update(digest);
		}
		Ok(Self {
			addresses,
			digests,
			batch_digest: format!("{:x}", hash.finalize()),
		})
	}

	/// Every individual digest must match and the exact batch must still have evidence.
	///
	/// # Errors
	/// Returns an error if the database cannot check the proof.
	pub async fn is_replay(&self, db: &mut PgConnection) -> Result<bool> {
		self.is_replay_at(db, &latest_observation_time(SystemTime::now().into()))
			.await
	}

	async fn is_replay_at(&self, db: &mut PgConnection, latest: &str) -> Result<bool> {
		Ok(sqlx::query_scalar(
			"SELECT EXISTS (
				SELECT FROM edda_galaxy.baseline_system first
				JOIN edda_galaxy.evidence e ON e.hash=first.source_batch[2]
				WHERE first.address=$3 AND first.source_batch[1]=$4
				  AND first.source_batch[3] COLLATE \"C\" <= $5
			) AND NOT EXISTS (
				SELECT FROM unnest($1::text[], $2::text[]) incoming(address,digest)
				LEFT JOIN edda_galaxy.baseline_system s USING (address)
				WHERE s.source_digest IS DISTINCT FROM decode(incoming.digest, 'hex')
			)",
		)
		.bind(&self.addresses)
		.bind(self.digests.as_ref())
		.bind(&self.addresses[0])
		.bind(&self.batch_digest)
		.bind(latest)
		.fetch_one(db)
		.await?)
	}

	fn proof<'a>(&'a self, (evidence, cutoff): (&'a str, &'a str)) -> [&'a str; 3] {
		[&self.batch_digest, evidence, cutoff]
	}

	// An unchanged chunk has no membership upsert. Refresh its proof only
	// when the metadata actually differs.
	async fn store(
		&self,
		db: &mut PgConnection,
		addresses: &[&str],
		evidence: Option<(&str, &str)>,
	) -> Result<()> {
		let proof = evidence.map(|evidence| self.proof(evidence));
		sqlx::query(
			"UPDATE edda_galaxy.baseline_system s
			 SET source_digest=CASE WHEN $4::text[] IS NOT NULL THEN decode(incoming.digest, 'hex') END,
			     source_batch=CASE WHEN s.address=$3 THEN $4 END
			 FROM unnest($1::text[], $2::text[]) incoming(address,digest)
			 WHERE s.address=incoming.address AND s.address=ANY($5)
			   AND (s.source_digest IS DISTINCT FROM CASE WHEN $4 IS NOT NULL THEN decode(incoming.digest, 'hex') END
			        OR s.source_batch IS DISTINCT FROM CASE WHEN s.address=$3 THEN $4 END)",
		)
		.bind(&self.addresses)
		.bind(self.digests.as_ref())
		.bind(&self.addresses[0])
		.bind(proof.as_ref().map(<[&str; 3]>::as_slice))
		.bind(addresses)
		.execute(db)
		.await?;
		Ok(())
	}
}

struct ChunkInput {
	latest_system_date: String,
	invalid_clocks: u64,
	stale_clocks: u64,
	latest: String,
	patches: Vec<Patch>,
	admitted: BTreeMap<String, (usize, String)>,
}

fn chunk_input(systems: &[Value]) -> Result<ChunkInput> {
	// Preparation fixes the tolerance boundary once, potentially a few seconds
	// before writing. The writer and a stale-prefetch retry use that same time.
	chunk_input_at(systems, latest_observation_time(SystemTime::now().into()))
}

fn chunk_input_at(systems: &[Value], latest: String) -> Result<ChunkInput> {
	ensure!(
		!systems.is_empty() && systems.len() <= 64,
		"chunk requires 1..64 systems"
	);
	let raw = serde_json::to_vec(systems)?;
	ensure!(
		raw.len() <= MIB || (systems.len() == 1 && raw.len() <= 16 * MIB),
		"baseline input chunk exceeds byte bound"
	);
	let mut sorted = BTreeMap::new();
	for (index, system) in systems.iter().enumerate() {
		ensure!(
			sorted.insert(id(&system["id64"])?, index).is_none(),
			"duplicate system in chunk"
		);
	}
	let mut patches = Vec::new();
	let mut admitted = BTreeMap::new();
	let mut latest_system_date = String::new();
	let mut invalid_clocks = 0;
	let mut stale_clocks = 0;
	for (address, index) in sorted {
		let system = &systems[index];
		// Project the actual observation, never stamp inherited old fields fresh.
		let mut projected = spansh_patches(system)?;
		let date = source_time(system)?;
		if projected[0].time > latest_system_date {
			latest_system_date.clone_from(&projected[0].time);
		}
		let (time, invalid, stale) = spansh_system_time(system, &projected[0].time, &latest);
		invalid_clocks += invalid;
		stale_clocks += stale;
		projected[0].time.clone_from(&time);
		patches.extend(projected);
		let time = if system["timestamps"].is_object() && !system["date"].is_null() {
			time
		} else {
			date
		};
		if !beyond_tolerance(&time, &latest) {
			admitted.insert(address, (index, time));
		}
	}
	Ok(ChunkInput {
		latest_system_date,
		invalid_clocks,
		stale_clocks,
		latest,
		patches,
		admitted,
	})
}

struct ReplayProof {
	receipt: Receipt,
	cutoff: String,
}

struct ReconciledChunk {
	encoded: Option<EncodedChunk>,
	replay: Option<ReplayProof>,
	dropped: u64,
}

struct ReconciledRecord {
	record: Record,
	changed: bool,
	dropped: u64,
	cutoff: String,
	complete: bool,
}

fn reconcile_record(
	input: &ChunkInput,
	systems: &[Value],
	artifact: &str,
	address: &str,
	old: Option<&Record>,
) -> Result<ReconciledRecord> {
	let (index, time) = &input.admitted[address];
	let mut record = old.cloned().unwrap_or_default();
	let mut clock = ReplayClock::new(&input.latest);
	clock.admit(time);
	let dropped = reconcile(
		&mut record.system,
		&systems[*index],
		&mut record.stamps,
		"",
		time,
		artifact,
		&mut clock,
	)?;
	Ok(ReconciledRecord {
		changed: old != Some(&record),
		record,
		dropped,
		cutoff: clock.maximum,
		complete: clock.complete,
	})
}

fn reconcile_records(
	input: &ChunkInput,
	systems: &[Value],
	artifact: &str,
	addresses: &[&str],
	mut previous: BTreeMap<String, Record>,
) -> Result<BTreeMap<String, ReconciledRecord>> {
	addresses
		.iter()
		.map(|&address| {
			let record = reconcile_record(
				input,
				systems,
				artifact,
				address,
				previous.remove(address).as_ref(),
			)?;
			Ok((address.to_owned(), record))
		})
		.collect()
}

fn finish_reconciliation<'a>(
	input: &ChunkInput,
	system_count: usize,
	results: impl IntoIterator<Item = &'a ReconciledRecord>,
	certify_replay: bool,
) -> Result<ReconciledChunk> {
	let mut clock = ReplayClock::new(&input.latest);
	clock.complete = input.admitted.len() == system_count;
	// A system date outside tolerance suppresses its older scoped clocks.
	clock.admit(&input.latest_system_date);
	for patch in &input.patches {
		clock.admit(&patch.time);
	}
	let mut records = Vec::new();
	let mut changed = false;
	let mut dropped_older_fields = 0;
	for result in results {
		clock.complete &= result.complete;
		if result.cutoff > clock.maximum {
			clock.maximum.clone_from(&result.cutoff);
		}
		changed |= result.changed;
		dropped_older_fields += result.dropped;
		records.push(&result.record);
	}
	let encoded = if changed {
		let mut encoded = encode(records.iter().copied())?;
		encoded.station_patches = retained_station_patches(records.iter().copied())?;
		// Bump SPANSH_PROJECTION_VERSION when these chunk projections change.
		let value_config = crate::body_values::BodyValues::configured()?;
		for record in &records {
			encoded
				.values
				.add(&record.system, &record.stamps, true, &value_config)?;
			crate::signals::retained(&record.system, &record.stamps, true, &mut encoded.signals)?;
		}
		Some(encoded)
	} else {
		None
	};
	// Even a byte-identical retry must account for rejected older baseline fields.
	let replay = if certify_replay && clock.complete && dropped_older_fields == 0 {
		// Retained station patches use their own receipt. The replay marker
		// points at the admitted input batch, including every station observation.
		let mut input_patches: Vec<_> = input.patches.iter().collect();
		order_patches(&mut input_patches);
		Some(ReplayProof {
			receipt: Receipt::new("live", input_patches.into_iter(), None)?,
			cutoff: clock.maximum,
		})
	} else {
		None
	};
	Ok(ReconciledChunk {
		encoded,
		replay,
		dropped: dropped_older_fields,
	})
}

/// A candidate baseline write computed against an unlocked membership snapshot.
pub struct PreparedSpanshChunk {
	systems: Arc<[Value]>,
	artifact: String,
	input: ChunkInput,
	membership: Membership,
	records: BTreeMap<String, ReconciledRecord>,
	reconciled: ReconciledChunk,
	source: Option<Arc<SpanshSourceBatch>>,
}

/// Prepare on a separate connection outside the writer transaction.
///
/// # Errors
/// Returns an error for malformed input, reconciliation failures, or database failures.
pub async fn prepare_spansh_chunk(
	db: &mut PgConnection,
	systems: Arc<[Value]>,
	artifact: String,
) -> Result<PreparedSpanshChunk> {
	prepare(db, systems, artifact, None).await
}

/// Prepare a Spansh chunk and retain its source proof for the writer.
///
/// # Errors
/// Returns an error for malformed input, reconciliation failures, or database failures.
pub async fn prepare_spansh_source_chunk(
	db: &mut PgConnection,
	systems: Arc<[Value]>,
	artifact: String,
	source: Arc<SpanshSourceBatch>,
) -> Result<PreparedSpanshChunk> {
	prepare(db, systems, artifact, Some(source)).await
}

async fn prepare(
	db: &mut PgConnection,
	systems: Arc<[Value]>,
	artifact: String,
	source: Option<Arc<SpanshSourceBatch>>,
) -> Result<PreparedSpanshChunk> {
	let input = chunk_input(&systems)?;
	let addresses: Vec<_> = input.admitted.keys().map(String::as_str).collect();
	let (membership, previous) = prepare_records(db, &addresses).await?;
	prepare_reconciled(systems, artifact, input, membership, previous, source)
}

/// Read the union of admitted addresses once, then reconcile each batch independently.
///
/// # Errors
/// Returns an error for malformed input, reconciliation failures, or database failures.
pub async fn prepare_spansh_group(
	db: &mut PgConnection,
	batches: Vec<Arc<[Value]>>,
	artifact: &str,
) -> Result<Vec<PreparedSpanshChunk>> {
	prepare_spansh_source_group(
		db,
		batches
			.into_iter()
			.map(|systems| SpanshPreparationBatch {
				systems,
				source: None,
			})
			.collect(),
		artifact,
	)
	.await
}

/// One ordered batch and its optional exact-source replay proof.
pub struct SpanshPreparationBatch {
	pub systems: Arc<[Value]>,
	pub source: Option<Arc<SpanshSourceBatch>>,
}

/// Read shared payload for the batches that require preparation, preserving their source proofs.
///
/// # Errors
/// Returns an error for malformed input, reconciliation failures, or database failures.
pub async fn prepare_spansh_source_group(
	db: &mut PgConnection,
	batches: Vec<SpanshPreparationBatch>,
	artifact: &str,
) -> Result<Vec<PreparedSpanshChunk>> {
	if let [SpanshPreparationBatch { systems, source }] = batches.as_slice() {
		return Ok(vec![
			prepare(db, Arc::clone(systems), artifact.to_owned(), source.clone()).await?,
		]);
	}
	let inputs = batches
		.iter()
		.map(|batch| chunk_input(&batch.systems))
		.collect::<Result<Vec<_>>>()?;
	let addresses: BTreeSet<_> = inputs
		.iter()
		.flat_map(|input| input.admitted.keys().map(String::as_str))
		.collect();
	let addresses: Vec<_> = addresses.into_iter().collect();
	let (membership, previous) = prepare_records(db, &addresses).await?;
	batches
		.into_iter()
		.zip(inputs)
		.map(|(SpanshPreparationBatch { systems, source }, input)| {
			let membership = input
				.admitted
				.keys()
				.filter_map(|key| {
					membership
						.get(key)
						.map(|location| (key.clone(), location.clone()))
				})
				.collect();
			let previous = input
				.admitted
				.keys()
				.filter_map(|key| {
					previous
						.get(key)
						.map(|record| (key.clone(), record.clone()))
				})
				.collect();
			prepare_reconciled(
				systems,
				artifact.to_owned(),
				input,
				membership,
				previous,
				source,
			)
		})
		.collect()
}

fn prepare_reconciled(
	systems: Arc<[Value]>,
	artifact: String,
	input: ChunkInput,
	membership: Membership,
	previous: BTreeMap<String, Record>,
	source: Option<Arc<SpanshSourceBatch>>,
) -> Result<PreparedSpanshChunk> {
	let distinct = membership
		.values()
		.map(|(hash, _)| hash)
		.collect::<BTreeSet<_>>();
	write_timing::record_elapsed(
		Phase::PrepareChunks,
		Duration::ZERO,
		distinct.len() as u64,
		false,
	);
	let started = Instant::now();
	let reconciled = (|| {
		let addresses: Vec<_> = input.admitted.keys().map(String::as_str).collect();
		let records = reconcile_records(&input, &systems, &artifact, &addresses, previous)?;
		let chunk =
			finish_reconciliation(&input, systems.len(), records.values(), source.is_some())?;
		Ok::<_, anyhow::Error>((records, chunk))
	})();
	write_timing::record(Phase::PrepareReconcile, started, &reconciled, |_| {
		input.admitted.len() as u64
	});
	let (records, reconciled) = reconciled?;
	Ok(PreparedSpanshChunk {
		systems,
		artifact,
		input,
		membership,
		records,
		reconciled,
		source,
	})
}

/// At most 64 systems and 1 MiB of serialized input; one exceptional system may
/// be at most 16 MiB. Complete admitted raw facts are retained in gzip chunks.
///
/// # Errors
/// Returns an error for unsupported chunk bounds, malformed records, or database failures.
pub async fn ingest_spansh_chunk(
	db: &mut PgConnection,
	systems: &[Value],
	artifact: &str,
) -> Result<IngestReport> {
	let input = chunk_input(systems)?;
	write_chunk(db, systems, artifact, &input, None, None).await
}

/// Ingest a Spansh chunk and update its source proof in the same transaction.
///
/// # Errors
/// Returns an error for unsupported chunk bounds, malformed records, or database failures.
pub async fn ingest_spansh_source_chunk(
	db: &mut PgConnection,
	systems: &[Value],
	artifact: &str,
	source: &SpanshSourceBatch,
) -> Result<IngestReport> {
	let input = chunk_input(systems)?;
	write_chunk(db, systems, artifact, &input, None, Some(source)).await
}

/// Validate the prefetched snapshot under the baseline lock before using it.
///
/// # Errors
/// Returns an error if validation, reconciliation, or the write transaction fails.
pub async fn ingest_prepared_spansh_chunk(
	db: &mut PgConnection,
	chunk: &PreparedSpanshChunk,
) -> Result<IngestReport> {
	write_chunk(
		db,
		&chunk.systems,
		&chunk.artifact,
		&chunk.input,
		Some(chunk),
		chunk.source.as_deref(),
	)
	.await
}

async fn current_membership(db: &mut PgConnection, addresses: &[&str]) -> Result<Membership> {
	if addresses.is_empty() {
		return Ok(Membership::new());
	}
	let rows: Vec<(String, String, i32)> = sqlx::query_as(
		"SELECT address,chunk,ordinal FROM edda_galaxy.baseline_system WHERE address=ANY($1)",
	)
	.bind(addresses)
	.fetch_all(db)
	.await?;
	Ok(rows
		.into_iter()
		.map(|(address, hash, ordinal)| (address, (hash, ordinal)))
		.collect())
}

async fn refresh_prepared(
	db: &mut PgConnection,
	chunk: &PreparedSpanshChunk,
	addresses: &[&str],
) -> Result<Option<(Membership, ReconciledChunk)>> {
	let current = current_membership(db, addresses).await?;
	let moved: Vec<_> = addresses
		.iter()
		.copied()
		.filter(|&address| current.get(address) != chunk.membership.get(address))
		.collect();
	if moved.is_empty() {
		write_timing::record_elapsed(Phase::PrepareHit, Duration::ZERO, 1, false);
		return Ok(None);
	}
	// The caller holds the baseline write lock across validation and lookup.
	// Newly present and removed addresses also have different membership.
	let phase = if moved.len() == addresses.len() {
		Phase::BaselineRebuildFull
	} else {
		Phase::BaselineRebuildPartial
	};
	let reconciled = measure(
		phase,
		async {
			let (membership, previous) = chunk_records(db, &moved).await?;
			ensure!(
				moved
					.iter()
					.all(|&address| membership.get(address) == current.get(address)),
				"baseline payload missing after membership validation"
			);
			let refreshed = reconcile_records(
				&chunk.input,
				&chunk.systems,
				&chunk.artifact,
				&moved,
				previous,
			)?;
			let records = addresses.iter().map(|&address| {
				refreshed
					.get(address)
					.unwrap_or_else(|| &chunk.records[address])
			});
			finish_reconciliation(
				&chunk.input,
				chunk.systems.len(),
				records,
				chunk.source.is_some(),
			)
		},
		|_| moved.len() as u64,
	)
	.await?;
	Ok(Some((current, reconciled)))
}

// Retained fields identical to the incoming observation need only one patch.
fn with_retained_patches(incoming: &[Patch], retained: Vec<Patch>, artifact: &str) -> Vec<Patch> {
	let mut stations = BTreeMap::<_, Vec<_>>::new();
	for patch in incoming.iter().filter(|p| p.kind == "station") {
		stations.entry(patch.key.as_str()).or_default().push(patch);
	}
	let mut patches = incoming.to_vec();
	patches.extend(retained.into_iter().filter(|patch| {
		patch.source.as_deref() != Some(artifact)
			|| !stations
				.get(patch.key.as_str())
				.is_some_and(|observations| {
					observations.iter().any(|observation| {
						observation.time == patch.time
							&& patch
								.data
								.as_object()
								.expect("station patch object")
								.iter()
								.all(|(field, value)| observation.data.get(field) == Some(value))
					})
				})
	}));
	patches
}

#[expect(
	clippy::too_many_lines,
	reason = "baseline membership and its projections share one transaction"
)]
async fn write_chunk(
	db: &mut PgConnection,
	systems: &[Value],
	artifact: &str,
	input: &ChunkInput,
	prepared: Option<&PreparedSpanshChunk>,
	source: Option<&SpanshSourceBatch>,
) -> Result<IngestReport> {
	let mut tx = db.begin().await?;
	// Serialize baseline membership and maintenance with winner selection.
	// Scan value projection takes this lock in shared mode.
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(BASELINE_WRITE_LOCK)
		.execute(&mut *tx)
		.await?;
	let addresses: Vec<_> = input.admitted.keys().map(String::as_str).collect();
	let refreshed;
	let inline;
	let (membership, reconciled) = if let Some(chunk) = prepared {
		refreshed = refresh_prepared(&mut tx, chunk, &addresses).await?;
		refreshed.as_ref().map_or(
			(&chunk.membership, &chunk.reconciled),
			|(membership, reconciled)| (membership, reconciled),
		)
	} else {
		let (membership, previous) = chunk_records(&mut tx, &addresses).await?;
		let records = reconcile_records(input, systems, artifact, &addresses, previous)?;
		let reconciled =
			finish_reconciliation(input, systems.len(), records.values(), source.is_some())?;
		inline = (membership, reconciled);
		(&inline.0, &inline.1)
	};
	let replay = reconciled.replay.as_ref();
	let evidence = replay.map(|proof| (proof.receipt.digest.as_str(), proof.cutoff.as_str()));
	let mode = ApplyMode::Ingest(replay.map(|proof| &proof.receipt));
	let Some(encoded) = &reconciled.encoded else {
		let mut report = apply(
			&mut tx,
			"live",
			&input.patches,
			artifact,
			&input.latest,
			mode,
		)
		.await?;
		report.dropped_older_fields += reconciled.dropped;
		report.invalid_spansh_system_clocks = input.invalid_clocks;
		report.stale_spansh_system_clocks = input.stale_clocks;
		if let Some(source) = source {
			source.store(&mut tx, &addresses, evidence).await?;
		}
		measure(Phase::Commit, tx.commit(), |()| 0).await?;
		return Ok(report);
	};
	let digest = &encoded.digest;
	measure(
		Phase::BaselineChunk,
		insert_chunk(&mut tx, encoded),
		|rows| *rows,
	)
	.await?;
	let mut ref_deltas = BTreeMap::<&str, i32>::new();
	for (hash, _) in membership.values() {
		*ref_deltas.entry(hash).or_default() -= 1;
	}
	measure(
		Phase::BaselineSystem,
		write_membership(&mut tx, &addresses, digest, source.zip(evidence)),
		PgQueryResult::rows_affected,
	)
	.await?;
	*ref_deltas.entry(digest).or_default() += i32::try_from(addresses.len())?;
	let (hashes, deltas): (Vec<_>, Vec<_>) = ref_deltas
		.into_iter()
		.filter(|(_, delta)| *delta != 0)
		.unzip();
	if !hashes.is_empty() {
		sqlx::query(
			"UPDATE edda_galaxy.baseline_chunk c SET refs=c.refs+d.delta
			 FROM unnest($1::text[],$2::integer[]) d(hash,delta) WHERE c.hash=d.hash",
		)
		.bind(&hashes)
		.bind(&deltas)
		.execute(&mut *tx)
		.await?;
	}
	sqlx::query("DELETE FROM edda_galaxy.baseline_chunk WHERE hash IN (SELECT hash FROM edda_galaxy.baseline_chunk WHERE refs=0 ORDER BY hash LIMIT 100)").execute(&mut *tx).await?;
	let mut retained = encoded.station_patches.clone();
	let mut signals = encoded.signals.clone();
	let mut values = encoded.values.clone();
	let value_config = crate::body_values::BodyValues::configured()?;
	measure(
		Phase::BaselineMaintenance,
		compact_fragments(
			&mut tx,
			2,
			&mut retained,
			&mut signals,
			&mut values,
			&value_config,
		),
		|rows| *rows as u64,
	)
	.await?;
	// Lock all station rows once, in the same order as the backfill.
	let combined =
		(!retained.is_empty()).then(|| with_retained_patches(&input.patches, retained, artifact));
	let patches = combined.as_deref().unwrap_or(&input.patches);
	let mut report = apply(&mut tx, "live", patches, artifact, &input.latest, mode).await?;
	report.dropped_older_fields += reconciled.dropped;
	report.invalid_spansh_system_clocks = input.invalid_clocks;
	report.stale_spansh_system_clocks = input.stale_clocks;
	crate::signals::write(&mut tx, signals).await?;
	values.write(&mut tx, &value_config).await?;
	report.classification = "applied";
	report.applied += addresses.len() as u64;
	report.ignored = false;
	report.duplicate = false;
	measure(Phase::Commit, tx.commit(), |()| 0).await?;
	Ok(report)
}
struct EncodedChunk {
	digest: String,
	payload: Vec<u8>,
	raw_bytes: i32,
	raw_system_bytes: i32,
	entries: i32,
	station_patches: Vec<Patch>,
	signals: Vec<crate::signals::Observation>,
	values: crate::body_values::Retained,
}

fn encode<'a>(records: impl ExactSizeIterator<Item = &'a Record> + Clone) -> Result<EncodedChunk> {
	let raw = serde_json::to_vec(&records.clone().map(pack).collect::<Vec<_>>())?;
	ensure!(
		raw.len() <= MAX_DECODED,
		"reconciled baseline chunk exceeds decoded bound"
	);
	let digest = format!("{:x}", Sha256::digest(&raw));
	let entries = i32::try_from(records.len())?;
	let raw_system_bytes: usize = records
		.map(|r| serde_json::to_vec(&r.system).map(|v| v.len()))
		.collect::<std::result::Result<Vec<_>, _>>()?
		.iter()
		.sum();
	let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
	encoder.write_all(&raw)?;
	let payload = encoder.finish()?;
	Ok(EncodedChunk {
		digest,
		payload,
		raw_bytes: i32::try_from(raw.len())?,
		raw_system_bytes: i32::try_from(raw_system_bytes)?,
		entries,
		station_patches: Vec::new(),
		signals: Vec::new(),
		values: crate::body_values::Retained::default(),
	})
}

async fn insert_chunk(db: &mut PgConnection, chunk: &EncodedChunk) -> Result<u64> {
	let stored = sqlx::query("INSERT INTO edda_galaxy.baseline_chunk(hash,payload,raw_bytes,raw_system_bytes,entries) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
		.bind(&chunk.digest).bind(&chunk.payload).bind(chunk.raw_bytes).bind(chunk.raw_system_bytes).bind(chunk.entries).execute(db).await?;
	Ok(stored.rows_affected())
}
async fn store(db: &mut PgConnection, records: &[Record]) -> Result<(String, u64)> {
	let chunk = encode(records.iter())?;
	let rows = insert_chunk(db, &chunk).await?;
	Ok((chunk.digest, rows))
}

// Repack at most two partially superseded chunks per input. This also drains
// fragmentation from earlier inputs; cold winners cannot pin stale raw systems
// indefinitely. The baseline advisory lock covers these index/ref mutations.
async fn compact_fragments(
	db: &mut PgConnection,
	limit: i64,
	patches: &mut Vec<Patch>,
	signals: &mut Vec<crate::signals::Observation>,
	values: &mut crate::body_values::Retained,
	value_config: &crate::body_values::BodyValues,
) -> Result<usize> {
	let chunks:Vec<String>=sqlx::query_scalar("SELECT hash FROM edda_galaxy.baseline_chunk WHERE refs>0 AND refs<entries ORDER BY hash LIMIT $1").bind(limit).fetch_all(&mut *db).await?;
	let count = chunks.len();
	for old in chunks {
		let payload: Vec<u8> =
			sqlx::query_scalar("SELECT payload FROM edda_galaxy.baseline_chunk WHERE hash=$1")
				.bind(&old)
				.fetch_one(&mut *db)
				.await?;
		let decoded = decode(&payload)?;
		let addresses: Vec<String> = decoded
			.iter()
			.map(|r| id(&r.system["id64"]))
			.collect::<Result<_>>()?;
		let live: Vec<(String,i32)>=sqlx::query_as("SELECT address,ordinal FROM edda_galaxy.baseline_system WHERE address=ANY($2) AND chunk=$1 ORDER BY address")
			.bind(&old).bind(addresses).fetch_all(&mut *db).await?;
		let mut decoded: Vec<Option<Record>> = decoded.into_iter().map(Some).collect();
		let mut retained = Vec::new();
		for (_, ordinal) in &live {
			retained.push(
				decoded
					.get_mut(usize::try_from(*ordinal).context("invalid live baseline ordinal")?)
					.and_then(Option::take)
					.context("invalid live baseline ordinal")?,
			);
		}
		patches.extend(retained_station_patches(&retained)?);
		for record in &retained {
			values.add(&record.system, &record.stamps, true, value_config)?;
			crate::signals::retained(&record.system, &record.stamps, true, signals)?;
		}
		let new = store(db, &retained).await?.0;
		let addresses: Vec<_> = live.iter().map(|(address, _)| address.as_str()).collect();
		// Standalone maintenance only requires UPDATE on existing membership.
		let moved = sqlx::query(
			"UPDATE edda_galaxy.baseline_system s SET chunk=$2,ordinal=m.ordinal-1
			 FROM unnest($1::text[]) WITH ORDINALITY AS m(address,ordinal)
			 WHERE s.address=m.address",
		)
		.bind(&addresses)
		.bind(&new)
		.execute(&mut *db)
		.await?
		.rows_affected();
		ensure!(
			moved == live.len() as u64,
			"compaction moved an unexpected number of baseline systems"
		);
		sqlx::query("UPDATE edda_galaxy.baseline_chunk SET refs=refs+$2 WHERE hash=$1")
			.bind(new)
			.bind(i32::try_from(live.len())?)
			.execute(&mut *db)
			.await?;
		sqlx::query("DELETE FROM edda_galaxy.baseline_chunk WHERE hash=$1")
			.bind(old)
			.execute(&mut *db)
			.await?;
	}
	Ok(count)
}
/// Bounded standalone baseline maintenance. Never removes a selected system.
///
/// # Errors
/// Returns an error if the maintenance limit, stored chunk, or database operation is invalid.
pub async fn compact_baseline(db: &mut PgConnection, limit: i64, dry_run: bool) -> Result<Value> {
	ensure!(
		(1..=100).contains(&limit),
		"baseline maintenance limit must be 1..100"
	);
	let mut tx = db.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(BASELINE_WRITE_LOCK)
		.execute(&mut *tx)
		.await?;
	let eligible:i64=sqlx::query_scalar("SELECT count(*) FROM (SELECT 1 FROM edda_galaxy.baseline_chunk WHERE refs>0 AND refs<entries LIMIT $1) c").bind(limit).fetch_one(&mut *tx).await?;
	let repacked = if dry_run {
		0
	} else {
		let mut patches = Vec::new();
		let mut signals = Vec::new();
		let mut values = crate::body_values::Retained::default();
		let value_config = crate::body_values::BodyValues::configured()?;
		let count = compact_fragments(
			&mut tx,
			limit,
			&mut patches,
			&mut signals,
			&mut values,
			&value_config,
		)
		.await?;
		let latest = latest_observation_time(SystemTime::now().into());
		apply(
			&mut tx,
			"live",
			&patches,
			"baseline-compaction",
			&latest,
			ApplyMode::Repack,
		)
		.await?;
		crate::signals::write(&mut tx, signals).await?;
		values.write(&mut tx, &value_config).await?;
		count
	};
	let deleted = if dry_run {
		0
	} else {
		sqlx::query("DELETE FROM edda_galaxy.baseline_chunk WHERE hash IN (SELECT hash FROM edda_galaxy.baseline_chunk WHERE refs=0 ORDER BY hash LIMIT $1)").bind(limit).execute(&mut *tx).await?.rows_affected()
	};
	tx.commit().await?;
	Ok(
		json!({"eligible_fragmented":eligible,"repacked":repacked,"deleted_unreferenced":deleted,"dry_run":dry_run,"limit":limit}),
	)
}
async fn overlay(
	db: &mut PgConnection,
	kind: &str,
	key: &str,
	raw: &mut Value,
	stamps: &BTreeMap<String, Value>,
	prefix: &str,
) -> Result<()> {
	if let Some(row) = sqlx::query(
		"SELECT data,provenance FROM edda_galaxy.entity WHERE world='live' AND kind=$1 AND key=$2",
	)
	.bind(kind)
	.bind(key)
	.fetch_optional(db)
	.await?
	{
		let data: Value = row.get(0);
		let provenance = expand_provenance(&row.get::<Value, _>(1), &data)?;
		if !raw.is_object() {
			*raw = json!({});
		}
		for (field, value) in data.as_object().unwrap() {
			if kind == "body" && field == crate::body_values::SCAN_FIELD {
				continue;
			}
			let time = provenance[field][0].as_str().unwrap_or("");
			let p = path(prefix, field);
			let old = stamps.get(&p).and_then(|v| v[0].as_str()).unwrap_or("");
			if observation_precedence(time, value, old, &raw[field]) == Precedence::Incoming {
				raw[field] = value.clone();
			}
		}
	}
	Ok(())
}
/// Read one baseline chunk lazily and merge newer observed system fields. Bodies
/// and station raw data remain available without per-body relational projections.
pub async fn read_system(db: &mut PgConnection, address: u64) -> Result<Option<Value>> {
	let mut tx = db.begin().await?;
	let address = address.to_string();
	let r = record(&mut tx, &address).await?;
	let mut r = r.unwrap_or_default();
	overlay(&mut tx, "system", &address, &mut r.system, &r.stamps, "").await?;
	tx.commit().await?;
	Ok(r.system.is_object().then_some(r.system))
}
pub async fn read_body(db: &mut PgConnection, address: u64, body_id: u64) -> Result<Option<Value>> {
	let mut tx = db.begin().await?;
	let address = address.to_string();
	let r = record(&mut tx, &address).await?.unwrap_or_default();
	let mut body = r.system["bodies"]
		.as_array()
		.and_then(|a| a.iter().find(|b| b["bodyId"].as_u64() == Some(body_id)))
		.cloned()
		.unwrap_or(Value::Null);
	let prefix = path("/bodies", &format!("body:{body_id}"));
	if let Some(materials) = body["materials"].as_object() {
		body["materials"] = materials
			.iter()
			.map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
			.collect::<Map<_, _>>()
			.into();
	}
	// The nested raw signal wrapper has its own observation timestamp.
	let mut stamps = r.stamps;
	if let Some(time) = stamps
		.get(&path(&path(&prefix, "signals"), "updateTime"))
		.cloned()
	{
		stamps.insert(path(&prefix, "signals"), time);
	}
	overlay(
		&mut tx,
		"body",
		&format!("{address}:{body_id}"),
		&mut body,
		&stamps,
		&prefix,
	)
	.await?;
	tx.commit().await?;
	Ok(body.is_object().then_some(body))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn legacy_signal_leaf_stamps_upgrade_to_a_complete_map() -> Result<()> {
		let old = "2025-01-01T00:00:00.000000000Z";
		let new = "2025-01-02T00:00:00.000000000Z";
		let prefix = "/bodies/body:3/signals";
		let mut record = Record {
			system: json!({"bodies":[{"bodyId":3,"signals":{
				"signals":{"Biological":2,"Geological":1},"genuses":["Stratum"],"updateTime":old
			}}]}),
			stamps: [
				"bodyId",
				"signals/signals/Biological",
				"signals/signals/Geological",
				"signals/genuses",
				"signals/updateTime",
			]
			.into_iter()
			.map(|path| (format!("/bodies/body:3/{path}"), json!([old, "fixture"])))
			.collect(),
		};
		assert_eq!(unpack(pack(&record))?.stamps, record.stamps);
		reconcile(
			&mut record.system["bodies"][0]["signals"],
			&json!({"signals":{"Human":1},"genuses":[]}),
			&mut record.stamps,
			prefix,
			new,
			"fixture",
			&mut ReplayClock::new(new),
		)?;
		let roundtrip = unpack(pack(&record))?;
		assert_eq!(
			roundtrip.system["bodies"][0]["signals"]["signals"],
			json!({"Human":1})
		);
		assert!(
			roundtrip.system["bodies"][0]["signals"]
				.get("genuses")
				.is_none()
		);
		assert_eq!(
			roundtrip.stamps[&format!("{prefix}/signals")],
			json!([new, "fixture"])
		);
		assert!(
			!roundtrip
				.stamps
				.contains_key(&format!("{prefix}/signals/Biological"))
		);
		Ok(())
	}
	#[test]
	fn system_uses_its_oldest_clock_and_ignores_body_clocks() -> Result<()> {
		let input = json!({
			"id64":7,"name":"System","date":"2026-11-01 00:00:00",
			"factions":[],"controllingFaction":{"name":"Faction"},
			"timestamps":{
				"factions":"2026-10-31 23:50:00","powers":"2026-11-01T01:55:00+02:00"
			},
			"bodies":[{
				"bodyId":1,"meanAnomaly":10,"updateTime":"2026-10-30 00:00:00",
				"timestamps":{"meanAnomaly":"2021-10-31T00:00:00Z"}
			}]
		});
		let mut record = Record::default();
		let latest = latest_observation_time("2026-11-01T00:00:00Z".parse()?);
		let chunk = chunk_input(std::slice::from_ref(&input))?;
		let time = &chunk.admitted["7"].1;
		reconcile(
			&mut record.system,
			&input,
			&mut record.stamps,
			"",
			time,
			"dump",
			&mut ReplayClock::new(&latest),
		)?;
		for field in [
			"/id64",
			"/name",
			"/date",
			"/factions",
			"/controllingFaction",
			"/timestamps",
		] {
			assert_eq!(record.stamps[field][0], "2026-10-31T23:50:00.000000000Z");
		}
		for field in ["/bodies/body:1/meanAnomaly", "/bodies/body:1/updateTime"] {
			assert_eq!(record.stamps[field][0], "2026-10-30T00:00:00.000000000Z");
		}
		assert_eq!(&chunk.patches[0].time, time);
		assert_eq!(record.system["timestamps"], input["timestamps"]);
		Ok(())
	}

	#[test]
	fn record_without_attribute_clocks_keeps_legacy_bytes_and_hash() -> Result<()> {
		let input = json!({"date":"2026-11-01 00:00:00","id64":7,"name":"System"});
		let mut record = Record::default();
		let latest = latest_observation_time("2026-11-01T00:00:00Z".parse()?);
		reconcile(
			&mut record.system,
			&input,
			&mut record.stamps,
			"",
			&chunk_input(std::slice::from_ref(&input))?.admitted["7"].1,
			"dump",
			&mut ReplayClock::new(&latest),
		)?;
		let raw = serde_json::to_vec(&[pack(&record)])?;
		let legacy = br#"[{"system":{"date":"2026-11-01 00:00:00","id64":7,"name":"System"},"stamps":{"":{"v":[["2026-11-01T00:00:00.000000000Z","dump"]],"x":{}}}}]"#;
		assert_eq!(raw, legacy);
		assert_eq!(
			format!("{:x}", Sha256::digest(&raw)),
			"80c4c2cba83cb9b10b9031ba28bab042abf9c1c52e80279042dd8e22feda51fe"
		);
		Ok(())
	}

	#[tokio::test]
	#[ignore = "explicit isolated PostgreSQL attribute-clock proof"]
	async fn eddn_factions_win_between_attribute_and_system_times() -> Result<()> {
		let mut pg = edda_test_support::IsolatedPostgres::start().await?;
		let dump = json!({
			"id64":7,"name":"System","date":"2026-11-01 00:00:00",
			"factions":[{"name":"Spansh"}],"controllingFaction":{"name":"Spansh"},
			"timestamps":{"factions":"2026-10-31 23:40:00"}
		});
		// T1 < Te < T2 must favor EDDN; an EDDN observation before T1 is the control.
		for (observed_at, eddn_wins) in [
			("2026-10-31T23:50:00Z", true),
			("2026-10-31T23:30:00Z", false),
		] {
			let eddn = json!({
				"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
				"header":{"gameversion":"4.0.0"},
				"message":{
					"event":"FSDJump","SystemAddress":7,"StarSystem":"System","StarPos":[1,2,3],
					"timestamp":observed_at,
					"Factions":[{"Name":"EDDN"}],"SystemFaction":{"Name":"EDDN"}
				}
			});
			let (factions, controlling) = if eddn_wins {
				(
					&eddn["message"]["Factions"],
					&eddn["message"]["SystemFaction"],
				)
			} else {
				(&dump["factions"], &dump["controllingFaction"])
			};
			for dump_first in [true, false] {
				let mut db = pg.create_database().await?.connect().await?;
				migrate(&mut db).await?;
				if dump_first {
					ingest_spansh_chunk(&mut db, std::slice::from_ref(&dump), "dump").await?;
					ingest_eddn(&mut db, &eddn, "eddn").await?;
				} else {
					ingest_eddn(&mut db, &eddn, "eddn").await?;
					ingest_spansh_chunk(&mut db, std::slice::from_ref(&dump), "dump").await?;
				}
				let result = read_system(&mut db, 7).await?.context("system")?;
				assert_eq!(&result["factions"], factions, "{observed_at} {dump_first}");
				assert_eq!(
					&result["controllingFaction"], controlling,
					"{observed_at} {dump_first}"
				);
			}
		}
		pg.stop().await?;
		Ok(())
	}

	#[test]
	fn invalid_stale_and_future_system_clocks_keep_the_date() -> Result<()> {
		for (date, clocks, invalid, stale, admitted) in [
			(
				"2026-11-01T00:00:00Z",
				json!({"unrelated":"invalid","powers":42,"factions":"2026-10-31T23:55:00Z","powerState":"9999-12-31T23:59:59-01:00"}),
				3,
				0,
				true,
			),
			(
				"2026-11-01T00:00:00Z",
				json!({"factions":"2026-10-31T22:59:59Z"}),
				0,
				1,
				true,
			),
			(
				"2198-01-01T00:00:00Z",
				json!({"factions":"2026-10-31T23:55:00Z"}),
				0,
				0,
				false,
			),
		] {
			let chunk =
				chunk_input(&[json!({"id64":7,"name":"System","date":date,"timestamps":clocks})])?;
			assert_eq!((chunk.invalid_clocks, chunk.stale_clocks), (invalid, stale));
			assert_eq!(!chunk.admitted.is_empty(), admitted);
			assert_eq!(chunk.patches[0].time, timestamp(&json!(date))?);
		}
		Ok(())
	}

	#[test]
	fn baseline_skips_future_members_and_independently_dated_facts() -> Result<()> {
		let latest = latest_observation_time("2026-11-01T00:00:00Z".parse()?);
		let mut current = Value::Null;
		let mut stamps = BTreeMap::new();
		let mut clock = ReplayClock::new(&latest);
		for input in [
			json!({"stations":[{"id":42,"name":"old","updateTime":"2026-10-31T00:00:00Z"}]}),
			json!({"stations":[
				{"id":42,"name":"future","updateTime":"2198-01-01T00:00:00Z"},
				{"id":43,"name":"future new member","updateTime":"2198-01-01T00:00:00Z"}
			]}),
			json!({"stations":[{
				"id":42,"name":"valid","updateTime":"2026-11-01T00:05:00Z",
				"market":{"updateTime":"2198-01-01T00:00:00Z","commodities":[]}
			}]}),
		] {
			reconcile(
				&mut current,
				&input,
				&mut stamps,
				"",
				&source_time(&input)?,
				"test",
				&mut clock,
			)?;
		}
		assert!(!clock.complete);
		assert_eq!(clock.maximum, "2026-11-01T00:05:00.000000000Z");
		assert_eq!(
			current["stations"],
			json!([
				{"id":42,"name":"valid","updateTime":"2026-11-01T00:05:00Z"}
			])
		);
		assert_eq!(
			stamps["/stations/42/name"][0],
			"2026-11-01T00:05:00.000000000Z"
		);
		Ok(())
	}
}

// Conversion boundary is gated independently before runtime consumers use it.
#[cfg(test)]
#[path = "retained_baseline.rs"]
pub(crate) mod retained;
