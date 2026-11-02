//! Owned, bounded current-schema diagnostics; never a population capacity estimate.
use anyhow::{Context, Result, ensure};
use edda_galaxy::tiered::{self, SPANSH_TRANSFORMATION, spansh_directory_with_raw_digest};
use edda_galaxy_contract::*;
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Connection;
use std::{
	collections::{BTreeMap, BTreeSet},
	fs::{self, Metadata, OpenOptions},
	io::Read,
	os::unix::fs::{MetadataExt, OpenOptionsExt},
	path::Path,
	time::{Duration, Instant},
};
#[path = "tiered_measurement/footprint.rs"]
pub mod footprint;
#[path = "../src/parser.rs"]
pub mod parser;
#[path = "tiered_measurement/report.rs"]
pub mod report;
const REPORT: &str = "/Users/kristofer/.t3/worktrees/edda/tiered-galaxy-v1-integrate/.edda/tiered-v1/preflight-5e9bc46.json";
const REPORT_SHA: &str = "a0f58abe2382834f083eea6147ea3df2f74b1049f9e4814e748273d281cfa0aa";
const BATCH_BYTES: usize = 8 * 1024 * 1024;
const FOCUS: [&str; 3] = [
	"edda_galaxy_v1.system_index",
	"edda_galaxy_v1.directory_evidence",
	"edda_galaxy_v1.source_descriptor",
];
fn identity(m: &Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
	(
		m.dev(),
		m.ino(),
		m.len(),
		m.mtime(),
		m.mtime_nsec(),
		m.ctime(),
		m.ctime_nsec(),
	)
}
fn authenticated_headers() -> Result<report::Samples> {
	let path =
		std::env::var_os("EDDA_S9_PREFLIGHT_REPORT").context("explicit S9 report mode required")?;
	ensure!(path == Path::new(REPORT), "S9 report path refused");
	let before = fs::symlink_metadata(REPORT)?;
	ensure!(
		before.file_type().is_file() && before.len() <= report::MAX_REPORT as u64,
		"report type/size refused"
	);
	let file = OpenOptions::new()
		.read(true)
		.custom_flags(libc::O_NOFOLLOW)
		.open(REPORT)?;
	ensure!(
		identity(&file.metadata()?) == identity(&before),
		"report changed at open"
	);
	let mut bytes = Vec::new();
	(&file)
		.take(report::MAX_REPORT as u64 + 1)
		.read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() <= report::MAX_REPORT && bytes.len() as u64 == before.len(),
		"report read bound"
	);
	ensure!(
		identity(&file.metadata()?) == identity(&before)
			&& identity(&fs::symlink_metadata(REPORT)?) == identity(&before),
		"report changed during read"
	);
	ensure!(
		format!("{:x}", Sha256::digest(&bytes)) == REPORT_SHA,
		"report SHA refused"
	);
	let samples = report::validate_headers_only(&bytes, 10000)?;
	ensure!(
		samples.whole.is_empty() && samples.headers.len() == 10000,
		"report header target refused"
	);
	ensure!(
		samples.summary["selection_policy"] == "HashRanked"
			&& samples.summary["index_exclusions"]["excluded_size_or_zero_allowance"] == 0,
		"report selection refused"
	);
	Ok(samples)
}
fn synthetic() -> Result<report::Samples> {
	let mut headers: Vec<report::Witnessed> = Vec::new();
	let mut bytes = 0;
	for i in 0..1000u64 {
		let id = if i >= 997 { i - 996 } else { i + 1 };
		let raw = if i == 997 {
			headers[0].raw.clone()
		} else {
			json!({"id64":id,"name":format!("Generated system {id} {}", "x".repeat((i%80) as usize)),"coords":{"x":(i as f64-500.)*31.125,"y":(i%13) as f64*0.1,"z":(i%173) as f64*-7.25},"date":"2026-10-01T00:00:00Z","timestamps":{"coords":"2026-10-02T01:00:00+01:00"}})
		};
		let encoded = serde_json::to_vec(&raw)?;
		bytes += encoded.len();
		headers.push(report::Witnessed {
			raw,
			digest: format!("{:x}", Sha256::digest(encoded)),
		});
	}
	ensure!(bytes <= 2 * 1024 * 1024, "synthetic byte bound");
	Ok(report::Samples {
		artifact_sha256: "1".repeat(64),
		headers,
		whole: Vec::new(),
		summary: json!({"origin":"generated synthetic headers only","encoded_header_bytes":bytes,"no_source_authority":true}),
	})
}
type DirectoryFacts = (Fact<String>, Fact<PositionLy>, Option<Fact<Value>>);
#[derive(Default)]
struct Expected {
	facts: BTreeMap<SystemKey, DirectoryFacts>,
	inputs: BTreeMap<SystemKey, BTreeSet<String>>,
	repeated: usize,
	replays: usize,
	differing: usize,
	name_conflicts: usize,
	coordinate_conflicts: usize,
}
impl Expected {
	fn add(&mut self, entry: &DirectoryEntry, ev: &DirectoryEvidence) -> Result<()> {
		let signature = semantic_hash(&(entry, ev))?;
		let inputs = self.inputs.entry(entry.key).or_default();
		if !inputs.is_empty() {
			self.repeated += 1;
			if inputs.contains(&signature) {
				self.replays += 1;
			} else {
				self.differing += 1;
			}
		}
		inputs.insert(signature);
		let name = Fact {
			value: entry.name.clone(),
			observed_at: ev.name.observed_at.clone(),
			support: ev.name.support.clone(),
		};
		let position = Fact {
			value: entry.position_ly,
			observed_at: ev.position.observed_at.clone(),
			support: ev.position.support.clone(),
		};
		if let Some((n, p, c)) = self.facts.get_mut(&entry.key) {
			self.name_conflicts += usize::from(n.value != name.value);
			self.coordinate_conflicts += usize::from(p.value != position.value);
			n.reconcile(&name)?;
			p.reconcile(&position)?;
			if let Some(incoming) = &ev.source_coordinates {
				if let Some(current) = c {
					current.reconcile(incoming)?;
				} else {
					*c = Some(incoming.clone());
				}
			}
		} else {
			self.facts
				.insert(entry.key, (name, position, ev.source_coordinates.clone()));
		}
		Ok(())
	}
	async fn verify(&self, db: &mut sqlx::PgConnection) -> Result<()> {
		for (key, (name, position, coords)) in &self.facts {
			let read = tiered::read(db, *key)
				.await
				.map_err(|_| anyhow::anyhow!("facade read failed"))?
				.context("missing first read")?;
			ensure!(
				read.key == *key && read.details.is_none(),
				"first-read identity/detail mismatch"
			);
			ensure!(
				serde_json::to_value(&read.name)? == serde_json::to_value(Some(name))?
					&& serde_json::to_value(&read.position_ly)?
						== serde_json::to_value(Some(position))?,
				"first-read fact mismatch"
			);
			let stored: Option<Value> = sqlx::query_scalar("SELECT source_coordinates FROM edda_galaxy_v1.directory_evidence WHERE world='live' AND address=$1").bind(key.address.to_string()).fetch_one(&mut *db).await?;
			let decoded: Option<Fact<Value>> = stored
				.map(|v| -> Result<Fact<Value>> {
					Ok(serde_json::from_str(
						v.as_str().context("coordinate encoding")?,
					)?)
				})
				.transpose()?;
			ensure!(
				serde_json::to_value(decoded)? == serde_json::to_value(coords)?,
				"source coordinate evidence mismatch"
			);
		}
		Ok(())
	}
	fn summary(&self) -> Value {
		json!({"unique_identities":self.facts.len(),"repeated_occurrences":self.repeated,"exact_input_replays":self.replays,"differing_repeated_inputs":self.differing,"name_conflicts_with_prior_winner":self.name_conflicts,"coordinate_conflicts_with_prior_winner":self.coordinate_conflicts})
	}
}
fn ms(start: Instant) -> f64 {
	start.elapsed().as_secs_f64() * 1000.
}
fn quantiles(mut v: Vec<f64>) -> Vec<f64> {
	v.sort_by(f64::total_cmp);
	[0, 25, 50, 75, 100]
		.into_iter()
		.map(|p| v[(v.len() - 1) * p / 100])
		.collect()
}
async fn diagnostics(db: &mut sqlx::PgConnection, expected: &Expected) -> Result<Value> {
	let mut xyz = [Vec::new(), Vec::new(), Vec::new()];
	let mut names = Vec::new();
	let mut chars = Vec::new();
	let mut normalized_names = BTreeMap::new();
	let mut roots = BTreeMap::new();
	for (name, p, _) in expected.facts.values() {
		for (axis, v) in xyz.iter_mut().zip([p.value.x, p.value.y, p.value.z]) {
			axis.push(v);
		}
		names.push(name.value.len() as f64);
		chars.push(name.value.chars().count() as f64);
		*normalized_names
			.entry(name.value.to_lowercase())
			.or_insert(0usize) += 1;
		*roots
			.entry(Cell::root_for(p.value)?.compact())
			.or_insert(0usize) += 1;
	}
	let indexes: Vec<(String,String,bool,bool,String,i64)> = sqlx::query_as("SELECT c.relname,a.amname,i.indisvalid,i.indisready,pg_get_indexdef(c.oid),pg_relation_size(c.oid)::bigint FROM pg_index i JOIN pg_class c ON c.oid=i.indexrelid JOIN pg_am a ON a.oid=c.relam WHERE i.indrelid IN ('edda_galaxy_v1.system_index'::regclass,'edda_galaxy_v1.directory_evidence'::regclass,'edda_galaxy_v1.source_descriptor'::regclass) ORDER BY c.relname").fetch_all(&mut *db).await?;
	let costs: Value = sqlx::query_scalar("SELECT jsonb_build_object('directory_rows',(SELECT count(*) FROM edda_galaxy_v1.system_index),'evidence_rows',count(*),'descriptor_rows',(SELECT count(*) FROM edda_galaxy_v1.source_descriptor),'clock_null_rows',count(*) FILTER(WHERE base_observed_seconds IS NULL),'exception_rows',count(*) FILTER(WHERE exceptions<>'{}'),'exceptions_json_text_bytes',coalesce(sum(octet_length(exceptions::text)),0),'source_coordinate_rows',count(source_coordinates),'source_coordinate_json_text_bytes',coalesce(sum(octet_length(source_coordinates::text)),0),'base_record_digest_bytes',coalesce(sum(octet_length(base_record_sha256)),0),'descriptor_json_text_bytes',(SELECT coalesce(sum(octet_length(to_jsonb(d)::text)),0) FROM edda_galaxy_v1.source_descriptor d)) FROM edda_galaxy_v1.directory_evidence").fetch_one(&mut *db).await?;
	ensure!(
		costs["directory_rows"].as_u64() == Some(expected.facts.len() as u64)
			&& costs["evidence_rows"] == costs["directory_rows"],
		"row cardinality mismatch"
	);
	let forbidden: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM edda_galaxy_v1.membership)+(SELECT count(*) FROM edda_galaxy_v1.chunk)+(SELECT count(*) FROM edda_market.observation)").fetch_one(&mut *db).await?;
	ensure!(
		forbidden == 0,
		"directory-only fixture wrote detail/market authority"
	);
	Ok(
		json!({"costs":costs,"indexes":indexes,"quantile_percentiles":[0,25,50,75,100],"xyz_quantiles":xyz.map(quantiles),"name_byte_quantiles":quantiles(names),"name_character_quantiles":quantiles(chars),"duplicate_lowercase_name_occurrences":normalized_names.values().map(|n|n-1).sum::<usize>(),"occupied_root_cells":roots.len(),"root_occupancy_quantiles":quantiles(roots.values().map(|n|*n as f64).collect()),"forbidden_rows":forbidden}),
	)
}
fn allocation_delta(now: &Value, before: &Value) -> Value {
	let mut result = serde_json::Map::new();
	for name in FOCUS {
		let mut components = serde_json::Map::new();
		for c in [
			"heap_and_forks",
			"indexes",
			"toast_heap_and_forks",
			"toast_indexes",
		] {
			let n = now["relation_allocated_blocks_bytes"][name][c]
				.as_u64()
				.unwrap_or(0);
			let b = before["relation_allocated_blocks_bytes"][name][c]
				.as_u64()
				.unwrap_or(0);
			components.insert(c.into(), json!({"current":n,"delta":n as i128-b as i128}));
		}
		result.insert(name.into(), components.into());
	}
	result.into()
}
async fn measure(
	pg: &IsolatedPostgres,
	monitor: &footprint::Monitor,
	samples: report::Samples,
	authentication_ms: f64,
	actual: bool,
) -> Result<Value> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'").execute(&mut db).await?;
	let migration = Instant::now();
	tiered::migrate_tiered(&mut db).await?;
	let migration_ms = ms(migration);
	let baseline = footprint::snapshot(&mut db, pg).await?;
	let mut previous = baseline.clone();
	let mut expected = Expected::default();
	let mut phases = Vec::new();
	let mut written = 0;
	let mut cumulative_transaction_ms = 0.;
	for target in if actual {
		vec![100, 1000, 10000]
	} else {
		vec![100, 1000]
	} {
		monitor.reset_phase();
		let phase_monitor =
			footprint::Monitor::start(pg.root().to_path_buf(), pg.data_dir().join("pg_wal"));
		let phase_started = Instant::now();
		let wal_before: String = sqlx::query_scalar("SELECT pg_current_wal_insert_lsn()::text")
			.fetch_one(&mut db)
			.await?;
		let adaptation = Instant::now();
		let entries: Vec<_> = samples.headers[written..target]
			.iter()
			.map(|h| {
				spansh_directory_with_raw_digest(
					&h.raw,
					World::Live,
					Some(&samples.artifact_sha256),
					&h.digest,
				)
			})
			.collect::<Result<_>>()?;
		let adaptation_ms = ms(adaptation);
		let preparation = Instant::now();
		let mut ranges = Vec::new();
		let mut start = 0;
		let mut size = 2;
		for (i, entry) in entries.iter().enumerate() {
			let n = serde_json::to_vec(entry)?.len();
			ensure!(n + 2 <= BATCH_BYTES, "single typed entry exceeds bound");
			if i - start == 1024 || size + n + usize::from(i > start) > BATCH_BYTES {
				ranges.push(start..i);
				start = i;
				size = 2;
			}
			size += n + usize::from(i > start);
		}
		ranges.push(start..entries.len());
		let preparation_ms = ms(preparation);
		let mut begin_ms = 0.;
		let mut bulk_ms = 0.;
		let mut commit_ms = 0.;
		let mut transaction_ms = 0.;
		let mut eligible = 0;
		let mut typed_bytes = 0;
		for range in &ranges {
			monitor.check()?;
			let batch = &entries[range.clone()];
			typed_bytes += serde_json::to_vec(batch)?.len();
			let unique: BTreeSet<_> = batch.iter().map(|(e, _)| e.key).collect();
			eligible += usize::from(
				unique.len() == batch.len()
					&& unique.iter().all(|k| !expected.facts.contains_key(k)),
			);
			let transaction = Instant::now();
			let step = Instant::now();
			let mut tx = db.begin().await?;
			begin_ms += ms(step);
			let step = Instant::now();
			tiered::ingest_index_batch_tx(&mut tx, batch)
				.await
				.map_err(|_| anyhow::anyhow!("bulk storage refused"))?;
			bulk_ms += ms(step);
			let step = Instant::now();
			tx.commit()
				.await
				.map_err(|_| anyhow::anyhow!("outer commit refused"))?;
			commit_ms += ms(step);
			transaction_ms += ms(transaction);
			for (entry, evidence) in batch {
				expected.add(entry, evidence)?;
			}
		}
		cumulative_transaction_ms += transaction_ms;
		let wal_generated: String = sqlx::query_scalar(
			"SELECT pg_wal_lsn_diff(pg_current_wal_insert_lsn(),$1::pg_lsn)::text",
		)
		.bind(wal_before)
		.fetch_one(&mut db)
		.await?;
		let readback = Instant::now();
		expected.verify(&mut db).await?;
		let readback_ms = ms(readback);
		let measurement = Instant::now();
		let allocation = footprint::snapshot(&mut db, pg).await?;
		let diagnostics = diagnostics(&mut db, &expected).await?;
		let measurement_ms = ms(measurement);
		let mut other = allocation["relation_allocated_blocks_bytes"]
			.as_object()
			.context("allocation object")?
			.clone();
		for name in FOCUS {
			other.remove(name);
		}
		let other_count = other.len();
		other.retain(|name, value| baseline["relation_allocated_blocks_bytes"][name] != *value);
		let mut length_changes = allocation["pg_total_relation_fork_lengths"]
			.as_object()
			.context("length crosschecks object")?
			.clone();
		length_changes
			.retain(|name, value| baseline["pg_total_relation_fork_lengths"][name] != *value);
		phases.push(json!({"cumulative_sample_records":target,"incremental_sample_records":target-written,"identities":expected.summary(),"batch_count":ranges.len(),"all_new_distinct_eligible_batches":eligible,"typed_serialized_batch_bytes":typed_bytes,"incremental_encoded_narrow_header_bytes":samples.headers[written..target].iter().map(|h|serde_json::to_vec(&h.raw).map(|b|b.len())).collect::<std::result::Result<Vec<_>,_>>()?.iter().sum::<usize>(),"timings_ms":{"adaptation":adaptation_ms,"batch_preparation":preparation_ms,"outer_begin":begin_ms,"bulk_api":bulk_ms,"outer_commit":commit_ms,"transaction_wall":transaction_ms,"cumulative_transaction_wall":cumulative_transaction_ms,"readback":readback_ms,"allocation_diagnostics":measurement_ms,"whole_phase":ms(phase_started)},"allocation":allocation_delta(&allocation,&baseline),"allocation_incremental":allocation_delta(&allocation,&previous),"other_relation_changes_from_baseline":other,"other_relation_count":other_count,"relation_length_changes_from_baseline":length_changes,"cluster_allocated":allocation["cluster_allocated_bytes"],"cluster_logical":allocation["cluster_logical_bytes"],"wal_allocated_files":allocation["wal_allocated_files_bytes"],"generated_wal_lsn_bytes_including_possible_background":wal_generated,"sampled_phase_cluster_peak":monitor.phase_peak(),"phase_monitor":phase_monitor.summary(),"sampled_monitor_so_far":monitor.summary(),"free_bytes":fs2::available_space(pg.root())?,"diagnostics":diagnostics}));
		phase_monitor.check()?;
		drop(phase_monitor);
		previous = allocation;
		written = target;
	}
	Ok(
		json!({"measurement":"S9-current-directory-only-v1","mode":if actual {"authenticated-retained-report"} else {"synthetic"},"selection":samples.summary,"report_sha256":if actual {Some(REPORT_SHA)} else {None},"authentication_and_parsing_ms":authentication_ms,"migration_ms":migration_ms,"baseline":baseline,"phases":phases,"limits":{"cluster_bytes":268435456,"monitor_ms":20,"proof_seconds":240},"semantics":["transaction timings include real outer durability; exclude adaptation, setup, readback and diagnostics","monitor runs during writes and adds observer overhead; sampled peaks are not absolute quotas","all distinct identities read through actual facade after each cumulative commit","all-new eligibility is not instrumented branch execution","logical costs and relation lengths are not physical inode allocation","all baseline relations are listed; per-phase other relations and length crosschecks encode only changes from that baseline, with unchanged values inherited","report authenticates retained measurement only; complete-record header hashes cannot be recomputed; no fresh source authority","header-only validation does not re-establish whole-record semantic/header correspondence","ranked sample records do not establish population uniqueness or representativeness; no extrapolation or fit forecast"]}),
	)
}
async fn proof(actual: bool) -> Result<()> {
	let authentication = Instant::now();
	let samples = if actual {
		authenticated_headers()?
	} else {
		synthetic()?
	};
	let authentication_ms = ms(authentication);
	let mut pg = IsolatedPostgres::start().await?;
	let owned_root = pg.root().to_path_buf();
	let monitor = footprint::Monitor::start(owned_root.clone(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {
		r = measure(&pg, &monitor, samples, authentication_ms, actual) => r,
		_ = monitor.violation() => Err(anyhow::anyhow!("periodic fixture bound refused")),
	};
	let bound = monitor.check();
	drop(monitor);
	let stopped = pg.stop().await;
	drop(pg);
	ensure!(
		!owned_root.try_exists()?,
		"owned fixture cleanup incomplete"
	);
	stopped?;
	bound?;
	let mut value = result?;
	value["owned_fixture_cleanup_confirmed"] = json!(true);
	let output = serde_json::to_vec(&value)?;
	ensure!(
		output.len() <= 26 * 1024,
		"aggregate evidence allocation exceeded; refuse output"
	);
	println!("{}", std::str::from_utf8(&output)?);
	Ok(())
}
async fn run(actual: bool) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), proof(actual))
		.await
		.context("S9 240s proof timeout")??;
	Ok(())
}
#[tokio::test]
#[ignore = "explicit owned 256MiB/240s directory-only synthetic measurement"]
async fn directory_measurement_synthetic_1000() -> Result<()> {
	run(false).await
}
#[tokio::test]
#[ignore = "explicit authenticated report, owned 256MiB/240s directory-only measurement"]
async fn directory_measurement_report_10000() -> Result<()> {
	run(true).await
}
