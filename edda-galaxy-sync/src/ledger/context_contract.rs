//! Compilable prepayment/wire contract only. No allocator or owner capability.
//! Compiled under tests; no CLI path supplies a nonzero context reservation.
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const MAX_LEDGER: usize = 65_536;
const MAX_SIDECAR: usize = 16_384;
const DESCRIPTOR_VERSION: &str = "context-prepaid-descriptor-v1";
const PUBLICATION_VERSION: &str = "context-prepaid-publication-v1";
fn digest(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Declared coverage only; shape validation does not attest a physical allocator.
#[expect(
	clippy::struct_field_names,
	reason = "serialized allocation fields retain their explicit byte units"
)]
struct Envelope {
	domain_bytes: Option<u64>,
	external_bytes: Option<u64>,
	retired_overlap_bytes: Option<u64>,
	response_bytes: Option<u64>,
	allocator_overhead_bytes: Option<u64>,
}
impl Envelope {
	fn peak(&self) -> Result<u64> {
		[
			self.domain_bytes,
			self.external_bytes,
			self.retired_overlap_bytes,
			self.response_bytes,
			self.allocator_overhead_bytes,
		]
		.into_iter()
		.try_fold(0u64, |sum, part| {
			sum.checked_add(part.context("unknown allocation envelope component")?)
				.context("allocation envelope overflow")
		})
	}
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
	index_entries: u32,
	queue_jobs: u32,
	handle_slots: u32,
	read_pages: u32,
	read_artifacts: u32,
	read_encoded_bytes: u64,
	proof_matches: u32,
	segment_records: u32,
	segment_bytes: u64,
	snapshot_bytes: u64,
}
impl Configuration {
	fn valid(&self) -> bool {
		(1..=16384).contains(&self.index_entries)
			&& (1..=64).contains(&self.queue_jobs)
			&& (1..=1024).contains(&self.handle_slots)
			&& (1..=64).contains(&self.read_pages)
			&& (1..=256).contains(&self.read_artifacts)
			&& (1..=64 * 1024 * 1024).contains(&self.read_encoded_bytes)
			&& (1..=64).contains(&self.proof_matches)
			&& (1..=16384).contains(&self.segment_records)
			&& (1..=16 * 1024 * 1024).contains(&self.segment_bytes)
			&& (1..=1024 * 1024).contains(&self.snapshot_bytes)
	}
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
	version: String,
	installation: String,
	database_name: String,
	database_oid: u32,
	endpoint_fingerprint: String,
	server_started_at: String,
	epoch: String,
	context_policy: String,
	allocator_profile: String,
	configuration: Configuration,
	envelope: Envelope,
	prepaid_peak_bytes: u64,
}
impl Descriptor {
	fn validate(&self) -> Result<()> {
		ensure!(
			self.version == DESCRIPTOR_VERSION
				&& !self.database_name.is_empty()
				&& self.database_name.len() <= 63
				&& !self.database_name.chars().any(char::is_control)
				&& self.database_oid > 0,
			"invalid reservation identity"
		);
		ensure!(
			[
				&self.installation,
				&self.endpoint_fingerprint,
				&self.epoch,
				&self.context_policy,
				&self.allocator_profile
			]
			.into_iter()
			.all(|v| digest(v)),
			"invalid reservation fingerprint"
		);
		ensure!(
			self.server_started_at.len() <= 64
				&& edda_galaxy_contract::normalized_time(Some(&self.server_started_at))?.as_deref()
					== Some(self.server_started_at.as_str()),
			"reservation server clock must be canonical"
		);
		ensure!(
			self.configuration.valid(),
			"unbounded reservation configuration"
		);
		ensure!(
			self.prepaid_peak_bytes > 0 && self.envelope.peak()? == self.prepaid_peak_bytes,
			"reservation peak differs from envelope"
		);
		ensure!(
			self.prepaid_peak_bytes
				.checked_add(MARKET_IN_FLIGHT_BYTES)
				.context("reservation overflow")?
				<= MARKET_BUDGET_BYTES,
			"reservation consumes backend reserve"
		);
		Ok(())
	}
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
	version: String,
	descriptor: Descriptor,
	ledger_sha256: String,
	physical_staging_bytes: u64,
	physical_minus_sql_delta: u64,
}
/// Exact-byte and shape matching only. No Clone/Serialize/activation API.
/// Even a matching receipt does NOT attest accounting, freshness or ownership.
struct WireMatched {
	charges: VerifiedCharges,
	descriptor: Descriptor,
}
fn known(charges: &VerifiedCharges) -> Result<()> {
	ensure!(
		[
			charges.latest_history_bytes,
			charges.staging_bytes,
			charges.backup_bytes,
			charges.overall_other_bytes,
			charges.free_bytes
		]
		.into_iter()
		.all(|n| n.is_some()),
		"unknown ledger component"
	);
	Ok(())
}
fn staging(physical: u64, delta: u64, prepaid: u64) -> Result<u64> {
	physical
		.checked_add(delta)
		.and_then(|n| n.checked_add(prepaid))
		.context("staging overflow")
}
fn seal(
	computed: &Computed,
	descriptor: &Descriptor,
	physical: u64,
	delta: u64,
) -> Result<(Vec<u8>, Vec<u8>)> {
	descriptor.validate()?;
	known(&computed.charges)?;
	ensure!(
		computed.charges.staging_bytes
			== Some(staging(physical, delta, descriptor.prepaid_peak_bytes)?),
		"reservation staging split differs"
	);
	ensure!(
		computed.audit["context_prepaid_reservation"] == descriptor.prepaid_peak_bytes
			&& computed.audit["staging_components"]
				== json!({"physical_external":physical,"physical_minus_sql_delta":delta,"non_filesystem_context":descriptor.prepaid_peak_bytes}),
		"producer reservation evidence differs"
	);
	let ledger = encode(&computed.charges, MAX_LEDGER)?;
	let sidecar = encode(
		&Publication {
			version: PUBLICATION_VERSION.into(),
			descriptor: descriptor.clone(),
			ledger_sha256: format!("{:x}", Sha256::digest(&ledger)),
			physical_staging_bytes: physical,
			physical_minus_sql_delta: delta,
		},
		MAX_SIDECAR,
	)?;
	Ok((ledger, sidecar))
}
fn match_wire(ledger: &[u8], sidecar: &[u8], expected: &Descriptor) -> Result<WireMatched> {
	ensure!(
		ledger.len() <= MAX_LEDGER && sidecar.len() <= MAX_SIDECAR,
		"reservation publication byte bound"
	);
	expected.validate()?;
	let publication: Publication = serde_json::from_slice(sidecar)?;
	publication.descriptor.validate()?;
	ensure!(
		publication.version == PUBLICATION_VERSION && publication.descriptor == *expected,
		"reservation epoch/configuration/profile differs"
	);
	ensure!(
		digest(&publication.ledger_sha256)
			&& publication.ledger_sha256 == format!("{:x}", Sha256::digest(ledger)),
		"reservation ledger digest differs"
	);
	let charges: VerifiedCharges = serde_json::from_slice(ledger)?;
	known(&charges)?;
	ensure!(
		charges.staging_bytes
			== Some(staging(
				publication.physical_staging_bytes,
				publication.physical_minus_sql_delta,
				expected.prepaid_peak_bytes
			)?),
		"reservation charge omitted or misstated"
	);
	Ok(WireMatched {
		charges,
		descriptor: publication.descriptor,
	})
}

fn allocation() -> inventory::Allocation {
	inventory::Allocation {
		filesystem_f: 100_000,
		physical_market_d: 40_000,
		external_market_e: 10_000,
		history: 4000,
		staging: 3000,
		backup: 3000,
		..Default::default()
	}
}
fn descriptor() -> Descriptor {
	Descriptor {
		version: DESCRIPTOR_VERSION.into(),
		installation: "11".repeat(32),
		database_name: "synthetic".into(),
		database_oid: 1,
		endpoint_fingerprint: "22".repeat(32),
		server_started_at: "2026-11-01T00:00:00.000000000Z".into(),
		epoch: "33".repeat(32),
		context_policy: "44".repeat(32),
		allocator_profile: "55".repeat(32),
		configuration: Configuration {
			index_entries: 16,
			queue_jobs: 2,
			handle_slots: 16,
			read_pages: 4,
			read_artifacts: 8,
			read_encoded_bytes: 1024 * 1024,
			proof_matches: 2,
			segment_records: 64,
			segment_bytes: 2 * 1024 * 1024,
			snapshot_bytes: 1024 * 1024,
		},
		envelope: Envelope {
			domain_bytes: Some(1000),
			external_bytes: Some(2000),
			retired_overlap_bytes: Some(500),
			response_bytes: Some(500),
			allocator_overhead_bytes: Some(96),
		},
		prepaid_peak_bytes: 4096,
	}
}
fn computed(peak: Option<u64>) -> Result<Computed> {
	calculate_with_context(
		&allocation(),
		20_000,
		30_000,
		Reservations {
			limit: &StorageLimit::default(),
			remaining_download: 777,
			context_prepaid: peak,
		},
		100 * 1024 * 1024 * 1024,
		"2026-11-01T00:00:00.000000000Z",
		"2026-11-01T00:01:00.000000000Z",
	)
}
#[test]
fn non_filesystem_prepayment_enters_both_caps_exactly_once() -> Result<()> {
	let base = calculate(
		&allocation(),
		20_000,
		30_000,
		777,
		100 * 1024 * 1024 * 1024,
		"2026-11-01T00:00:00.000000000Z",
		"2026-11-01T00:01:00.000000000Z",
	)?;
	let zero = computed(Some(0))?;
	ensure!(
		encode(&base.charges, MAX_LEDGER)? == encode(&zero.charges, MAX_LEDGER)?
			&& base.audit == zero.audit
	);
	let extra = computed(Some(4096))?;
	ensure!(
		extra.charges.staging_bytes == Some(27096)
			&& extra.charges.overall_other_bytes == base.charges.overall_other_bytes
	);
	let total = |c: &Computed| -> u64 {
		30_000
			+ c.charges.latest_history_bytes.unwrap()
			+ c.charges.staging_bytes.unwrap()
			+ c.charges.backup_bytes.unwrap()
			+ MARKET_IN_FLIGHT_BYTES
	};
	ensure!(total(&extra) - total(&base) == 4096);
	ensure!(
		(extra.charges.overall_other_bytes.unwrap() + total(&extra))
			- (base.charges.overall_other_bytes.unwrap() + total(&base))
			== 4096
	);
	ensure!(
		extra.audit["allocation"]["filesystem_f"] == 100_000
			&& extra.audit["allocation"]["external_market_e"] == 10000
	);
	Ok(())
}
#[test]
fn prepayment_unknown_overflow_and_fixed_ceiling_refusals() -> Result<()> {
	ensure!(
		computed(None).is_err()
			&& computed(Some(u64::MAX)).is_err()
			&& computed(Some(MARKET_BUDGET_BYTES)).is_err()
	);
	let market_edge = MARKET_BUDGET_BYTES - MARKET_IN_FLIGHT_BYTES - 60_000;
	ensure!(computed(Some(market_edge)).is_ok() && computed(Some(market_edge + 1)).is_err());
	let r = Reservations {
		limit: &StorageLimit::default(),
		remaining_download: 0,
		context_prepaid: Some(4096),
	};
	ensure!(calculate_with_context(&allocation(), 20_000, 30_000, r, MARGIN, "a", "b").is_err());
	let r = Reservations {
		limit: &StorageLimit::default(),
		remaining_download: OVERALL_CEILING_BYTES
			- MARGIN
			- 50_000
			- MARKET_IN_FLIGHT_BYTES
			- 4000
			- 3000
			- 23000
			- 30000,
		context_prepaid: Some(0),
	};
	let edge = calculate_with_context(&allocation(), 20000, 30000, r, u64::MAX, "a", "b")?;
	ensure!(
		edge.charges.overall_other_bytes.unwrap()
			+ 30000
			+ 4000
			+ 3000
			+ 23000
			+ MARKET_IN_FLIGHT_BYTES
			== OVERALL_CEILING_BYTES
	);
	let r = Reservations {
		limit: &StorageLimit::default(),
		remaining_download: r.remaining_download,
		context_prepaid: Some(1),
	};
	ensure!(calculate_with_context(&allocation(), 20000, 30000, r, u64::MAX, "a", "b").is_err());
	Ok(())
}
#[test]
fn exact_ledger_sidecar_binding_preserves_legacy_wire() -> Result<()> {
	let expected = descriptor();
	expected.validate()?;
	let (ledger, sidecar) = seal(
		&computed(Some(expected.prepaid_peak_bytes))?,
		&expected,
		3000,
		20000,
	)?;
	let matched = match_wire(&ledger, &sidecar, &expected)?;
	ensure!(matched.descriptor == expected && matched.charges.staging_bytes == Some(27096));
	let _: VerifiedCharges = serde_json::from_slice(&ledger)?;
	let mut altered = ledger.clone();
	altered.push(b' ');
	ensure!(match_wire(&altered, &sidecar, &expected).is_err());
	let old = computed(Some(0))?;
	ensure!(seal(&old, &expected, 3000, 20000).is_err());
	let old_ledger = encode(&old.charges, MAX_LEDGER)?;
	let mut old_sidecar: Value = serde_json::from_slice(&sidecar)?;
	old_sidecar["ledger_sha256"] = json!(format!("{:x}", Sha256::digest(&old_ledger)));
	ensure!(
		match_wire(&old_ledger, &serde_json::to_vec(&old_sidecar)?, &expected).is_err(),
		"old valid lower-charge ledger accepted under active descriptor"
	);
	for malformed in [
		{
			let mut v: Value = serde_json::from_slice(&ledger)?;
			v["unknown"] = json!(1);
			serde_json::to_vec(&v)?
		},
		{
			let mut v: Value = serde_json::from_slice(&ledger)?;
			v["backup_bytes"] = Value::Null;
			serde_json::to_vec(&v)?
		},
		{
			let mut v = ledger.clone();
			v.pop();
			v.extend_from_slice(br#", "staging_bytes":27096}"#);
			v
		},
	] {
		let mut wrapper: Value = serde_json::from_slice(&sidecar)?;
		wrapper["ledger_sha256"] = json!(format!("{:x}", Sha256::digest(&malformed)));
		ensure!(match_wire(&malformed, &serde_json::to_vec(&wrapper)?, &expected).is_err());
	}
	let mut unknown = computed(Some(4096))?;
	unknown.charges.backup_bytes = None;
	ensure!(seal(&unknown, &expected, 3000, 20000).is_err());
	Ok(())
}
#[test]
fn reservation_metadata_and_missing_coverage_fail_closed() -> Result<()> {
	let expected = descriptor();
	let (ledger, sidecar) = seal(&computed(Some(4096))?, &expected, 3000, 20000)?;
	let changes: [fn(&mut Descriptor); 7] = [
		|d| d.epoch = "66".repeat(32),
		|d| d.allocator_profile = "66".repeat(32),
		|d| d.context_policy = "66".repeat(32),
		|d| d.database_oid = 2,
		|d| d.configuration.queue_jobs = 3,
		|d| d.envelope.external_bytes = None,
		|d| d.configuration.handle_slots = 0,
	];
	for change in changes {
		let mut wrong = expected.clone();
		change(&mut wrong);
		ensure!(match_wire(&ledger, &sidecar, &wrong).is_err());
	}
	let mut value: Value = serde_json::from_slice(&sidecar)?;
	value["unknown"] = json!(true);
	ensure!(match_wire(&ledger, &serde_json::to_vec(&value)?, &expected).is_err());
	value = serde_json::from_slice(&sidecar)?;
	value["physical_staging_bytes"] = json!(0);
	ensure!(match_wire(&ledger, &serde_json::to_vec(&value)?, &expected).is_err());
	let mut duplicate = sidecar.clone();
	duplicate.pop();
	duplicate.extend_from_slice(br#", "version":"context-prepaid-publication-v1"}"#);
	ensure!(match_wire(&ledger, &duplicate, &expected).is_err());
	ensure!(
		match_wire(&vec![b' '; MAX_LEDGER + 1], &sidecar, &expected).is_err()
			&& match_wire(&ledger, &vec![b' '; MAX_SIDECAR + 1], &expected).is_err()
	);
	let mut invalid = expected.clone();
	invalid.envelope.allocator_overhead_bytes = Some(u64::MAX);
	ensure!(invalid.validate().is_err());
	invalid = expected.clone();
	invalid.prepaid_peak_bytes = 0;
	ensure!(invalid.validate().is_err());
	Ok(())
}
