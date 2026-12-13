//! Lead-owned conversion boundary prototype. Retained system records only, no overlay.
use super::*;
#[cfg(test)]
use crate::test_footprint as footprint;
use edda_galaxy_contract::{Fact, RecordDigestScope, Support, SystemAddress, SystemKey, World};
use sqlx::{Postgres, Transaction};

const MAX_ENCODED: usize = MAX_DECODED + MIB;
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reference {
	pub key: SystemKey,
	/// SHA of the exact decoded legacy chunk envelope, not original dump bytes.
	pub chunk: String,
	pub ordinal: u8,
}
pub(crate) struct Retained {
	pub reference: Reference,
	pub system: Value,
	/// Legacy identity-keyed paths -> [normalized winning clock, original source].
	pub stamps: BTreeMap<String, Value>,
}
pub(crate) struct Field<T> {
	pub fact: Fact<T>,
	/// Pointer in the expanded {system,stamps} envelope, not the original dump.
	pub retained_pointer: String,
	pub stamp_key: String,
}
fn stamp_path(system: &Value, pointer: &str) -> Result<String> {
	ensure!(
		pointer.starts_with('/') && pointer.len() <= 4096,
		"invalid retained field pointer"
	);
	let tokens: Vec<String> = pointer[1..]
		.split('/')
		.map(|token| {
			let mut chars = token.chars();
			let mut decoded = String::new();
			while let Some(c) = chars.next() {
				decoded.push(if c == '~' {
					match chars.next() {
						Some('0') => '~',
						Some('1') => '/',
						_ => anyhow::bail!("invalid retained pointer escape"),
					}
				} else {
					c
				});
			}
			Ok(decoded)
		})
		.collect::<Result<_>>()?;
	ensure!(tokens.len() <= 128, "retained field pointer depth bound");
	let mut index = 0;
	let mut value = system;
	let mut logical = String::new();
	while index < tokens.len() {
		let field = &tokens[index];
		value = value
			.as_object()
			.and_then(|object| object.get(field))
			.context("retained field absent")?;
		logical = path(&logical, field);
		index += 1;
		if index == tokens.len() {
			return Ok(logical);
		}
		if field == "bodies" || field == "stations" {
			let array_index = tokens[index].parse::<usize>()?;
			ensure!(
				array_index.to_string() == tokens[index],
				"noncanonical retained array index"
			);
			value = value
				.as_array()
				.and_then(|array| array.get(array_index))
				.context("retained member absent")?;
			logical = path(&logical, &member_key(value, field == "bodies")?);
			index += 1;
			ensure!(index < tokens.len(), "legacy member has no container stamp");
		} else {
			ensure!(
				["signals", "market", "shipyard", "outfitting"].contains(&field.as_str())
					&& value.is_object(),
				"cannot descend inside an atomic retained field"
			);
		}
	}
	anyhow::bail!("retained field absent")
}
/// Canonical value mapping remains source-specific. This builds only the
/// original retained field's clock/support; it never infers snapshot boundaries.
pub(crate) fn field<T>(
	record: &Retained,
	stamp_key: &str,
	value_pointer: &str,
	value: T,
) -> Result<Field<T>> {
	ensure!(
		record.reference.key.world == World::Live
			&& id(&record.system["id64"])? == record.reference.key.address.to_string(),
		"legacy field record identity mismatch"
	);
	ensure!(
		stamp_key.starts_with('/') && value_pointer.starts_with('/'),
		"legacy field requires explicit keyed and retained paths"
	);
	ensure!(
		stamp_path(&record.system, value_pointer)? == stamp_key,
		"retained pointer and legacy stamp key disagree"
	);
	let original = record
		.system
		.pointer(value_pointer)
		.context("retained field absent")?;
	let stamp = record
		.stamps
		.get(stamp_key)
		.context("legacy field stamp absent")?;
	let pair = stamp.as_array().context("invalid legacy field stamp")?;
	ensure!(pair.len() == 2, "invalid legacy field stamp");
	let time = pair[0].as_str().context("legacy field clock missing")?;
	let source = pair[1].as_str().context("legacy field source missing")?;
	let witness = edda_galaxy_contract::semantic_hash(&(
		record.reference.key,
		stamp_key,
		original,
		time,
		source,
	))?;
	let observed_at = if time == "0001-01-01T00:00:00.000000000Z" {
		None
	} else {
		edda_galaxy_contract::normalized_time(Some(time))?
	};
	let fact = Fact {
		value,
		observed_at,
		support: [Support {
			source: source.into(),
			source_schema: "edda-legacy-baseline-expanded-v36".into(),
			transformation: "edda-legacy-field-v1".into(),
			artifact_sha256: None,
			record_sha256: witness,
			record_digest_scope: RecordDigestScope::LegacyObservation,
			source_path: format!(
				"/stamps/{}",
				stamp_key.replace('~', "~0").replace('/', "~1")
			),
			original_timestamp: Some(time.into()),
		}]
		.into(),
	};
	fact.validate()?;
	Ok(Field {
		fact,
		retained_pointer: format!("/system{value_pointer}"),
		stamp_key: stamp_key.into(),
	})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
	system: Value,
	stamps: BTreeMap<String, Value>,
}
fn decode_verified(
	payload: &[u8],
	chunk: &str,
	raw_bytes: i32,
	entries: i32,
	ordinal: i32,
	address: SystemAddress,
) -> Result<Retained> {
	ensure!(
		payload.len() <= MAX_ENCODED,
		"legacy encoded chunk exceeds bound"
	);
	ensure!(
		raw_bytes > 0 && usize::try_from(raw_bytes).is_ok_and(|n| n <= MAX_DECODED),
		"invalid legacy decoded length"
	);
	ensure!(
		(1..=64).contains(&entries) && (0..entries).contains(&ordinal),
		"invalid legacy member envelope"
	);
	let ordinal = u8::try_from(ordinal)?;
	ensure!(
		chunk.len() == 64
			&& chunk
				.bytes()
				.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
		"invalid legacy chunk digest"
	);
	let mut decoder = flate2::bufread::GzDecoder::new(payload);
	let mut raw = Vec::new();
	decoder
		.by_ref()
		.take(u64::try_from(raw_bytes)? + 1)
		.read_to_end(&mut raw)?;
	ensure!(
		raw.len() == usize::try_from(raw_bytes)?,
		"legacy decoded length mismatch"
	);
	// The extra read forces CRC/trailer verification, including the zero-length
	// boundary. Legacy store() writes exactly one gzip member with no tail.
	let mut extra = [0u8; 1];
	ensure!(
		decoder.read(&mut extra)? == 0 && decoder.into_inner().is_empty(),
		"legacy compressed tail or extra member"
	);
	ensure!(
		format!("{:x}", Sha256::digest(&raw)) == chunk,
		"legacy chunk digest mismatch"
	);
	let encoded: Vec<Envelope> = serde_json::from_slice(&raw)?;
	ensure!(
		encoded.len() == usize::try_from(entries)?,
		"legacy member count mismatch"
	);
	let mut identities = BTreeSet::new();
	let mut chosen = None;
	for (index, record) in encoded.into_iter().enumerate() {
		let found = id(&record.system["id64"])?;
		let canonical: SystemAddress = found.parse()?;
		ensure!(
			identities.insert(canonical),
			"duplicate legacy chunk identity"
		);
		if index == usize::from(ordinal) {
			ensure!(
				canonical == address,
				"legacy reference points to another system"
			);
			let original_stamps = record.stamps.clone();
			let expanded = unpack(StoredRecord {
				system: record.system,
				stamps: record.stamps,
			})?;
			ensure!(
				pack(&expanded).stamps == original_stamps,
				"unsupported or noncanonical legacy stamp envelope"
			);
			chosen = Some(expanded);
		}
	}
	let chosen = chosen.context("legacy member missing")?;
	Ok(Retained {
		reference: Reference {
			key: SystemKey {
				world: World::Live,
				address,
			},
			chunk: chunk.into(),
			ordinal,
		},
		system: chosen.system,
		stamps: chosen.stamps,
	})
}

/// A joined immutable reference/payload read in the caller's repeatable snapshot.
/// This acquires no writer lock and never calls old `read_system/read_body` overlays.
/// Conversion still needs the established old exclusion and a reference recheck
/// before its own new-state/progress commit; a token is not a source-byte witness.
pub(crate) async fn read(
	tx: &mut Transaction<'_, Postgres>,
	address: SystemAddress,
) -> Result<Option<Retained>> {
	let isolation: String = sqlx::query_scalar("SELECT current_setting('transaction_isolation')")
		.fetch_one(&mut **tx)
		.await?;
	ensure!(
		matches!(isolation.as_str(), "repeatable read" | "serializable"),
		"legacy conversion read requires a repeatable snapshot"
	);
	let row=sqlx::query("SELECT s.chunk,s.ordinal,c.raw_bytes,c.entries,octet_length(c.payload) AS encoded_bytes,CASE WHEN octet_length(c.payload)<=$2 THEN c.payload END AS payload FROM edda_galaxy.system_record_location s JOIN edda_galaxy.system_record_chunk c ON c.hash=s.chunk WHERE s.address=$1")
		.bind(address.to_string()).bind(i32::try_from(MAX_ENCODED)?).fetch_optional(&mut **tx).await?;
	row.map(|row| {
		ensure!(
			usize::try_from(row.try_get::<i32, _>("encoded_bytes")?)
				.is_ok_and(|n| n <= MAX_ENCODED),
			"legacy encoded chunk exceeds bound"
		);
		decode_verified(
			&row.try_get::<Vec<u8>, _>("payload")?,
			&row.try_get::<String, _>("chunk")?,
			row.try_get("raw_bytes")?,
			row.try_get("entries")?,
			row.try_get("ordinal")?,
			address,
		)
	})
	.transpose()
}

#[cfg(test)]
mod tests {
	use super::*;
	fn fixture() -> Result<(Vec<u8>, String, i32)> {
		let mut record = Record::default();
		let fixture: Value = serde_json::from_str(include_str!(
			"../../edda-galaxy-contract/tests/fixtures/legacy-baseline-fields.json"
		))?;
		let raw = &fixture["system"];
		reconcile(
			&mut record.system,
			raw,
			&mut record.stamps,
			"",
			"2026-10-18T00:00:00.000000000Z",
			"legacy-source",
			&mut ReplayClock::new("2026-10-19T00:00:00.000000000Z"),
		)?;
		for (path, stamp) in fixture["stamp_overrides"].as_object().unwrap() {
			record.stamps.insert(path.clone(), stamp.clone());
		}
		let encoded = serde_json::to_vec(&vec![pack(&record)])?;
		let hash = format!("{:x}", Sha256::digest(&encoded));
		let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
		gzip.write_all(&encoded)?;
		Ok((
			gzip.finish()?,
			hash,
			i32::try_from(encoded.len()).expect("bounded fixture value"),
		))
	}
	#[test]
	fn exact_retained_values_and_identity_keyed_stamps_survive() -> Result<()> {
		let (gzip, hash, len) = fixture()?;
		let read = decode_verified(&gzip, &hash, len, 1, 0, SystemAddress::new(u64::MAX))?;
		assert_eq!(read.reference.key.world, World::Live);
		assert_eq!(read.reference.chunk, hash);
		assert_eq!(read.reference.ordinal, 0);
		assert_eq!(
			read.system["future/a~b"]["scientific"].to_string(),
			"0.000007"
		);
		assert_eq!(
			read.stamps["/bodies/body:1/name"],
			json!(["2026-11-01T00:00:00.000000000Z", "newer-source"])
		);
		assert!(read.stamps.contains_key("/future~1a~0b"));
		assert!(
			read.stamps
				.contains_key("/bodies/body:1/stations/55/market/commodities")
		);
		assert!(!read.stamps.contains_key("/bodies/0/name"));
		assert!(!read.stamps.contains_key("/bodies/body:1/stations"));
		Ok(())
	}
	#[test]
	fn damaged_or_mismatched_envelopes_refuse() -> Result<()> {
		let (gzip, hash, len) = fixture()?;
		let address = SystemAddress::new(u64::MAX);
		for (digest, bytes, entries, ordinal, id) in [
			("00".repeat(32), len, 1, 0, address),
			(hash.clone(), len + 1, 1, 0, address),
			(hash.clone(), len - 1, 1, 0, address),
			(hash.clone(), len, 2, 0, address),
			(hash.clone(), len, 1, -1, address),
			(hash.clone(), len, 1, 1, address),
			(hash.clone(), len, 1, 0, SystemAddress::new(1)),
		] {
			ensure!(
				decode_verified(&gzip, &digest, bytes, entries, ordinal, id).is_err(),
				"bad envelope accepted"
			);
		}
		for changed in [
			gzip[..gzip.len() - 1].to_vec(),
			[gzip.clone(), vec![0]].concat(),
			[gzip.clone(), gzip.clone()].concat(),
		] {
			ensure!(
				decode_verified(&changed, &hash, len, 1, 0, address).is_err(),
				"bad gzip accepted"
			);
		}
		let mut changed = gzip;
		let n = changed.len();
		changed[n - 8] ^= 1;
		assert!(decode_verified(&changed, &hash, len, 1, 0, address).is_err());
		Ok(())
	}
	#[test]
	fn unsupported_metadata_and_duplicate_members_refuse() -> Result<()> {
		let (gzip, _, _) = fixture()?;
		let mut raw = Vec::new();
		GzDecoder::new(&gzip[..]).read_to_end(&mut raw)?;
		let original: Value = serde_json::from_slice(&raw)?;
		for case in 0..4 {
			let mut value = original.clone();
			match case {
				0 => value[0]["unknown_envelope"] = json!(true),
				1 => value[0]["stamps"][""]["x"]["name"] = json!("not an index"),
				2 => value[0]["stamps"]["/unused"] = json!({"v":[["unknown","future"]],"x":{}}),
				3 => {
					let duplicate = value[0].clone();
					value.as_array_mut().unwrap().push(duplicate);
				}
				_ => unreachable!(),
			}
			let raw = serde_json::to_vec(&value)?;
			let hash = format!("{:x}", Sha256::digest(&raw));
			let mut encoded = GzEncoder::new(Vec::new(), Compression::fast());
			encoded.write_all(&raw)?;
			let count =
				i32::try_from(value.as_array().unwrap().len()).expect("bounded fixture value");
			ensure!(
				decode_verified(
					&encoded.finish()?,
					&hash,
					i32::try_from(raw.len()).expect("bounded fixture value"),
					count,
					0,
					SystemAddress::new(u64::MAX)
				)
				.is_err(),
				"unsupported legacy metadata accepted: {case}"
			);
		}
		Ok(())
	}
	#[test]
	fn field_support_uses_winning_stamp_and_stays_stable_across_references() -> Result<()> {
		let (gzip, hash, len) = fixture()?;
		let mut retained = decode_verified(&gzip, &hash, len, 1, 0, SystemAddress::new(u64::MAX))?;
		let original = field(
			&retained,
			"/bodies/body:1/name",
			"/bodies/0/name",
			String::from("Body"),
		)?;
		ensure!(
			original.fact.observed_at.as_deref() == Some("2026-11-01T00:00:00.000000000Z"),
			"borrowed raw updateTime rather than retained stamp"
		);
		ensure!(
			original.stamp_key == "/bodies/body:1/name"
				&& original.retained_pointer == "/system/bodies/0/name",
			"field paths conflated"
		);
		let support = original.fact.support.first().unwrap();
		let expected: Value = serde_json::from_str(include_str!(
			"../../edda-galaxy-contract/tests/fixtures/legacy-baseline-fields.json"
		))?;
		assert_eq!(
			support.record_sha256,
			expected["expected"]["body_name"]["record_sha256"]
		);
		ensure!(
			support.source == "newer-source"
				&& support.record_digest_scope == RecordDigestScope::LegacyObservation
				&& support.artifact_sha256.is_none(),
			"fabricated original raw witness"
		);
		ensure!(
			support.source_path == "/stamps/~1bodies~1body:1~1name",
			"legacy stamp reference lost"
		);
		// A new retained layout/reference is not a new observation of this field.
		retained.reference.chunk = "00".repeat(32);
		retained.reference.ordinal = 1;
		retained.system["bodies"]
			.as_array_mut()
			.unwrap()
			.insert(0, json!({"bodyId":0}));
		let relocated = field(
			&retained,
			"/bodies/body:1/name",
			"/bodies/1/name",
			String::from("Body"),
		)?;
		ensure!(
			original.fact == relocated.fact
				&& original.retained_pointer != relocated.retained_pointer,
			"reference/layout changed observation identity"
		);
		retained.stamps.insert(
			"/name".into(),
			json!(["0001-01-01T00:00:00.000000000Z", "unknown-time-source"]),
		);
		retained.system["timestamps"] = json!({"name":"2026-11-02T00:00:00Z"});
		let unknown = field(&retained, "/name", "/name", String::from("Kept"))?;
		ensure!(
			unknown.fact.observed_at.is_none()
				&& unknown
					.fact
					.support
					.first()
					.unwrap()
					.original_timestamp
					.as_deref()
					== Some("0001-01-01T00:00:00.000000000Z"),
			"unknown legacy clock replaced with raw/override time"
		);
		assert_eq!(
			unknown.fact.support.first().unwrap().record_sha256,
			expected["expected"]["unknown_name"]["record_sha256"]
		);
		assert!(
			field(
				&retained,
				"/bodies/body:1/stations",
				"/bodies/1/stations",
				()
			)
			.is_err()
		);
		assert!(field(&retained, "/absent", "/name", ()).is_err());
		assert!(field(&retained, "/name", "/absent", ()).is_err());
		assert!(field(&retained, "/name", "/date", ()).is_err());
		assert!(field(&retained, "/bodies/body:1/name", "/bodies/01/name", ()).is_err());
		assert!(field(&retained, "/future~1a~0b", "/future~1a~0b/scientific", ()).is_err());
		Ok(())
	}

	#[tokio::test]
	#[ignore = "exact retained read bridge; 2 retained and 1 overlay synthetic records; owned PG <=256 MiB/180 seconds"]
	async fn retained_reference_and_stamps_share_snapshot() -> Result<()> {
		tokio::time::timeout(Duration::from_secs(180), async {
			let mut pg = IsolatedPostgres::start().await?;
			let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
			let result = tokio::select! {r=proof(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
			println!("{}",json!({"proof":"retained_record_read_bridge","cluster":monitor.summary()}));
			drop(monitor);
			pg.stop().await?;
			result
		})
		.await??;
		Ok(())
	}
	async fn proof(pg: &IsolatedPostgres) -> Result<()> {
		let database = pg.create_database().await?;
		let mut writer = database.connect().await?;
		crate::tiered::migrate_tiered(&mut writer).await?;
		let mut raw = json!({"id64":u64::MAX,"name":"Original","date":"2026-10-18T00:00:00Z","coords":{"x":0,"y":0,"z":0},"population":1});
		crate::ingest_spansh_chunk(&mut writer, &[raw.clone()], "old-source").await?;
		let mut reader = database.connect().await?;
		let mut tx = reader.begin().await?;
		sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
			.execute(&mut *tx)
			.await?;
		let address = SystemAddress::new(u64::MAX);
		let before = read(&mut tx, address)
			.await?
			.context("retained record missing")?;
		raw["date"] = json!("2026-11-01T00:00:00Z");
		raw["population"] = json!(2);
		crate::ingest_spansh_chunk(&mut writer, &[raw], "new-source").await?;
		let old = read(&mut tx, address)
			.await?
			.context("old snapshot lost source")?;
		ensure!(
			old.reference == before.reference
				&& old.system == before.system
				&& old.stamps == before.stamps,
			"legacy reference/payload/stamps mixed snapshots"
		);
		tx.commit().await?;
		let overlay = json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0.0"},"message":{"event":"Location","timestamp":"2026-11-02T00:00:00Z","SystemAddress":u64::MAX,"StarSystem":"Overlay only","StarPos":[0,0,0]}});
		crate::ingest_eddn(&mut writer, &overlay, "newer-overlay").await?;
		assert_eq!(
			crate::read_system(&mut writer, u64::MAX).await?.unwrap()["name"],
			"Overlay only"
		);
		let mut tx = reader.begin().await?;
		sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
			.execute(&mut *tx)
			.await?;
		let new = read(&mut tx, address)
			.await?
			.context("new retained record missing")?;
		ensure!(
			new.reference != before.reference
				&& new.system["name"] == "Original"
				&& new.system["population"] == 2
				&& new.stamps["/population"][1] == "new-source",
			"fresh snapshot lost newer retained facts"
		);
		assert!(read(&mut tx, SystemAddress::new(0)).await?.is_none());
		tx.commit().await?;
		let mut tx = reader.begin().await?;
		assert!(read(&mut tx, address).await.is_err());
		tx.rollback().await?;
		pg.assert_storage_bound()?;
		println!(
			"{}",
			json!({"proof":"retained_record_read_values","synthetic_system_records":2,"synthetic_overlay_records":1,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?,"no_overlay_projection":true})
		);
		reader.close().await?;
		writer.close().await?;
		Ok(())
	}
}
