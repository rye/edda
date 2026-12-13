//! Explicit synthetic/verified-report diagnostic, never an importer or capacity forecast.
use anyhow::{Context, Result, ensure};
use chrono::{SecondsFormat, TimeDelta, Utc};
use edda_galaxy::tiered::{
	self, SPANSH_TRANSFORMATION, markets, spansh_directory_with_raw_digest, spansh_record,
};
use edda_galaxy_contract::*;
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
	collections::{BTreeMap, BTreeSet},
	time::{Duration, Instant},
};

#[path = "tiered_measurement/footprint.rs"]
mod footprint;
#[allow(dead_code)]
#[path = "../src/parser.rs"]
mod parser;
#[allow(dead_code)]
#[path = "../src/preflight.rs"]
mod preflight;
#[path = "tiered_measurement/report.rs"]
mod report;

fn synthetic_header(id: u64) -> Value {
	json!({"id64":id,"name":format!("Synthetic-{id}"),"coords":{"x":0,"y":0,"z":0}})
}
fn synthetic_whole(now: &str) -> Vec<Value> {
	(0..8).map(|i| {
		let time=match i {
			4=>Some((chrono::DateTime::parse_from_rfc3339(now).unwrap()-TimeDelta::days(31)).to_rfc3339()),
			5=>None,
			6=>Some((chrono::DateTime::parse_from_rfc3339(now).unwrap()+TimeDelta::days(1)).to_rfc3339()),
			_=>Some(now.into()),
		};
		let mut raw=synthetic_header(1_000_001+i);
		raw["date"]=json!(now);
		raw["bodies"]=json!([{"bodyId":if i==7 {json!("invalid")}else{json!(1)},"name":"Synthetic body","type":"Star","mainStar":true,"spectralClass":"G","updateTime":now,
			"futureValue":serde_json::from_str::<Value>("0.123456789012345678901").unwrap(),"futureArray":vec!["synthetic padding";128]}]);
		raw["stations"]=json!([{"id":9_000_001+i,"name":"Synthetic station","type":"Coriolis Starport","updateTime":now,
			"market":{"updateTime":time,"commodities":[{"name":"gold","supply":5,"buyPrice":1,"sellPrice":2}]},
			"shipyard":{"updateTime":time,"ships":["synthetic"]},"outfitting":{"updateTime":time,"modules":["synthetic"]}}]);
		raw
	}).collect()
}
#[derive(Default)]
struct Deferrals(BTreeMap<&'static str, u64>);
impl Deferrals {
	fn add(&mut self, reason: &'static str) {
		*self.0.entry(reason).or_default() += 1;
	}
}
async fn verify_reads(
	db: &mut sqlx::PgConnection,
	expected: &BTreeMap<SystemKey, SystemDetails>,
) -> Result<()> {
	for (key, details) in expected {
		let actual = tiered::read(db, *key)
			.await
			.map_err(|_| anyhow::anyhow!("first-read query failed"))?
			.context("successful detail disappeared")?;
		let actual_details = actual
			.details
			.context("successful detail is indexed only")?;
		ensure!(
			actual.key == *key && semantic_hash(&actual_details)? == semantic_hash(details)?,
			"first-read semantic mismatch: key={} path={}",
			key.address,
			first_difference(
				&serde_json::to_value(&actual_details)?,
				&serde_json::to_value(details)?,
				String::new()
			)
			.unwrap_or_else(|| "/key".into())
		);
	}
	Ok(())
}

// Bounded diagnostic paths only; never emit original source values or payloads.
fn first_difference(actual: &Value, expected: &Value, path: String) -> Option<String> {
	if semantic_hash(actual).ok() == semantic_hash(expected).ok() {
		return None;
	}
	match (actual, expected) {
		(Value::Object(a), Value::Object(b)) => {
			for key in a.keys().chain(b.keys()) {
				let next = format!("{path}/{}", key.chars().take(100).collect::<String>());
				match (a.get(key), b.get(key)) {
					(Some(a), Some(b)) => {
						if let Some(p) = first_difference(a, b, next) {
							return Some(p);
						}
					}
					_ => return Some(next),
				}
			}
		}
		(Value::Array(a), Value::Array(b)) => {
			if a.len() != b.len() {
				return Some(format!("{path}/length"));
			}
			for (i, (a, b)) in a.iter().zip(b).enumerate() {
				if let Some(p) = first_difference(a, b, format!("{path}/{i}")) {
					return Some(p);
				}
			}
		}
		_ => return Some(path),
	}
	Some(path)
}
async fn phase_snapshot(
	db: &mut sqlx::PgConnection,
	pg: &IsolatedPostgres,
	monitor: &footprint::Monitor,
	name: &str,
	start: Instant,
	rows: usize,
	deferrals: &Deferrals,
) -> Result<Value> {
	monitor.check()?;
	pg.assert_storage_bound()?;
	let elapsed = start.elapsed().as_secs_f64();
	let allocation = footprint::snapshot(db, pg).await?;
	let states: Vec<(String, i64)> = sqlx::query_as(
		"SELECT state,count(*) FROM edda_galaxy_v1.chunk GROUP BY state ORDER BY state",
	)
	.fetch_all(&mut *db)
	.await?;
	Ok(
		json!({"phase":name,"attempted_rows":rows,"elapsed_seconds":elapsed,"attempted_rows_per_second":if elapsed>0.0 {f64::from(u32::try_from(rows).expect("bounded fixture value"))/elapsed}else{0.0},"allocation":allocation,"chunk_states":states.into_iter().collect::<BTreeMap<_,_>>(),"sampled_cluster_phase_peak_bytes":monitor.phase_peak().max(allocation["cluster_allocated_bytes"].as_u64().unwrap()),"deferrals_so_far":deferrals.0}),
	)
}
async fn fixture_charges(
	pg: &IsolatedPostgres,
	db: &mut sqlx::PgConnection,
	now: &str,
) -> Result<markets::VerifiedCharges> {
	let cluster = pg.allocated_footprint_bytes()?;
	let market = markets::allocated_bytes(db).await?;
	// Only this isolated fixture has no external market latest/history/staging/backup files.
	// Reserve any uncertain relation-vs-block difference conservatively in other bytes.
	Ok(markets::VerifiedCharges {
		measured_at: now.into(),
		valid_until: (chrono::DateTime::parse_from_rfc3339(now)? + TimeDelta::seconds(60))
			.to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some((20 * 1024 * 1024 * 1024) + cluster.saturating_sub(market)),
		free_bytes: Some(fs2::available_space(pg.root())?),
	})
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn measure(
	pg: &IsolatedPostgres,
	monitor: &footprint::Monitor,
	samples: Option<report::Samples>,
) -> Result<Value> {
	let synthetic = samples.is_none();
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	// Test-owner session only: source-derived SQL failures must never write raw
	// payload/statement details to the fixture's PostgreSQL log.
	sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'").execute(&mut db).await?;
	let migration = Instant::now();
	tiered::migrate_tiered(&mut db).await?;
	let now = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
	let mut phases = Vec::new();
	let mut deferred = Deferrals::default();
	phases.push(
		phase_snapshot(
			&mut db,
			pg,
			monitor,
			"migrated_empty",
			migration,
			0,
			&deferred,
		)
		.await?,
	);
	let (headers, whole, selection, artifact) = if let Some(s) = samples {
		(s.headers, s.whole, s.summary, Some(s.artifact_sha256))
	} else {
		let headers = (1..=1000)
			.map(|id| {
				let raw = synthetic_header(id);
				let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&raw).unwrap()));
				report::Witnessed { raw, digest }
			})
			.collect();
		(
			headers,
			synthetic_whole(&now),
			json!({"origin":"synthetic only","directory_targets":[100,1000],"whole_records":8,"limited_index_rows_used":1000,"limited_whole_records_used":8,"selection_policy":"synthetic controlled shape; no representativeness or capacity forecast"}),
			None,
		)
	};
	let mut written_headers = 0;
	for target in [100usize, 1000] {
		let target = target.min(headers.len());
		if target == written_headers {
			continue;
		}
		monitor.reset_phase();
		let started = Instant::now();
		let rows = target - written_headers;
		for header in &headers[written_headers..target] {
			monitor.check()?;
			let (entry, evidence) = spansh_directory_with_raw_digest(
				&header.raw,
				World::Live,
				artifact.as_deref(),
				&header.digest,
			)?;
			if tiered::ingest_index(&mut db, &entry, &evidence)
				.await
				.is_err()
			{
				deferred.add("index_storage_refused");
			}
		}
		written_headers = target;
		let mut phase = phase_snapshot(
			&mut db,
			pg,
			monitor,
			&format!("narrow_headers_target_{target}"),
			started,
			rows,
			&deferred,
		)
		.await?;
		phase["directory_rows_now"] = json!(
			sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_galaxy_v1.system_index")
				.fetch_one(&mut db)
				.await?
		);
		phases.push(phase);
	}
	let mut expected = BTreeMap::<SystemKey, SystemDetails>::new();
	monitor.reset_phase();
	let started = Instant::now();
	let mut observations = 0;
	let mut age_deferred = 0;
	for raw in &whole {
		monitor.check()?;
		let Ok(input) = spansh_record(raw, World::Live, artifact.as_deref()) else {
			deferred.add("whole_record_adapter_refused_no_truncation");
			continue;
		};
		let candidate = if let Some(retained) = expected.get(&input.directory.key) {
			reconcile(&input, retained)?
		} else {
			input.details.clone()
		};
		let Ok(result) = tiered::ingest_details(&mut db, &input).await else {
			deferred.add("whole_record_storage_refused_no_truncation");
			continue;
		};
		if !result.details_retained {
			deferred.add("detail_selection_not_retained");
			continue;
		}
		expected.insert(input.directory.key, candidate);
		// The first read occurs before any representation transition.
		verify_reads(&mut db, &expected).await?;
		for observation in &result.pending_commerce {
			monitor.check()?;
			observations += 1;
			let now = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
			let charges = fixture_charges(pg, &mut db, &now).await?;
			// One complete observation per batch: backend enforces 2 MiB logical/encoded
			// snapshot and 8 MiB batch caps. Never slice/truncate a payload to fit.
			match markets::ingest(&mut db, std::slice::from_ref(observation), &now, &charges).await
			{
				Err(_) => deferred.add("market_backend_refused_whole_observation"),
				Ok(report) => {
					for disposition in report.dispositions {
						match disposition {
							MarketDisposition::Expired => {
								deferred.add("market_expired");
								age_deferred += 1;
							}
							MarketDisposition::Future => {
								deferred.add("market_future");
								age_deferred += 1;
							}
							MarketDisposition::UnknownTime => {
								deferred.add("market_unknown_time");
								age_deferred += 1;
							}
							MarketDisposition::EvictedReplay => {
								deferred.add("market_evicted_replay");
							}
							_ => {}
						}
					}
				}
			}
		}
	}
	phases.push(
		phase_snapshot(
			&mut db,
			pg,
			monitor,
			"details_and_commerce",
			started,
			whole.len(),
			&deferred,
		)
		.await?,
	);
	for (name, packed) in [("unpack_initial", false), ("pack", true), ("unpack", false)] {
		monitor.reset_phase();
		let started = Instant::now();
		let cells:Vec<(String,Vec<u8>)>=sqlx::query_as("SELECT world::text,cell FROM edda_galaxy_v1.chunk WHERE state IN ('packed','unpacked') ORDER BY world,cell").fetch_all(&mut db).await?;
		for (world, cell) in &cells {
			monitor.check()?;
			let world = match world.as_str() {
				"live" => World::Live,
				"legacy" => World::Legacy,
				_ => World::Unknown,
			};
			if tiered::set_packed(&mut db, world, cell_from_bytes(cell)?, packed)
				.await
				.is_err()
			{
				deferred.add(if packed {
					"pack_refused"
				} else {
					"unpack_refused"
				});
			}
		}
		verify_reads(&mut db, &expected).await?;
		phases.push(
			phase_snapshot(&mut db, pg, monitor, name, started, cells.len(), &deferred).await?,
		);
	}
	monitor.check()?;
	if synthetic {
		ensure!(
			written_headers == 1000
				&& expected.len() == 7
				&& observations == 28
				&& age_deferred == 9,
			"synthetic ingestion/retention expectations failed"
		);
		ensure!(
			deferred.0.get("whole_record_adapter_refused_no_truncation") == Some(&1)
				&& deferred.0.len() == 4,
			"unexpected synthetic deferral reason"
		);
		let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_market.observation")
			.fetch_one(&mut db)
			.await?;
		ensure!(rows == 12, "synthetic snapshot kinds not all ingested");
	}
	let dispositions = deferred.0;
	Ok(
		json!({"measurement_version":"tiered-measurement-v1","contract":VERSION,"contract_fingerprint":contract_fingerprint()?,"selection":selection,"phases":phases,
		"successful_detail_keys":expected.len(),"whole_records_attempted":whole.len(),"commerce_observations_attempted":observations,"commerce_age_deferred":age_deferred,"deferrals":dispositions,
		"fixture_charges":"no external fixture market files; actual cluster allocation minus market relation lengths plus 20 GiB reserved margin; free space measured on fixture filesystem; never a live ledger",
		"scope_limits":["one isolated cluster; 256 MiB periodic bound; 240 second test timeout","up to 1000 header rows and 128 whole regional records","first-read semantic equality checked before and after pack/unpack","sampled replacement peaks may miss transient maxima","deletion/unpacking never implies physical shrink","no import coverage, representativeness, or capacity forecast","no source artifact, companion payload, or live connection opened"],"cluster_samples":monitor.summary()}),
	)
}
fn cell_from_bytes(bytes: &[u8]) -> Result<Cell> {
	ensure!(bytes.len() == 20, "invalid stored compact cell length");
	let root: Vec<i32> = bytes[..12]
		.as_chunks::<4>()
		.0
		.iter()
		.map(|b| i32::from_be_bytes(*b))
		.collect();
	let path = u64::from_be_bytes(bytes[12..].try_into().unwrap());
	let cell: Cell = serde_json::from_value(json!({"root":root,"path":path}))?;
	ensure!(
		cell.compact().as_slice() == bytes,
		"compact cell roundtrip mismatch"
	);
	Ok(cell)
}

fn reconcile(input: &CanonicalInput, retained: &SystemDetails) -> Result<SystemDetails> {
	tiered::reconcile_details(retained, &input.details)
}

#[tokio::test]
#[ignore = "explicit owned disposable PostgreSQL measurement; synthetic default; 256 MiB/240 seconds"]
async fn tiered_synthetic_measurement() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), async {
		// Validate before starting a cluster. The explicit report input never supplies
		// a DB URL, source path to follow, or output destination.
		let samples = std::env::var_os("EDDA_PREFLIGHT_REPORT")
			.map(|p| report::load(std::path::Path::new(&p)))
			.transpose()?;
		let mut pg = IsolatedPostgres::start().await?;
		let monitor =
			footprint::Monitor::start(pg.root().to_path_buf(), pg.data_dir().join("pg_wal"));
		let result = tokio::select! {
			r=measure(&pg,&monitor,samples)=>r,
			()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation monitor stopped measurement")),
		};
		drop(monitor);
		pg.stop().await?;
		let value = result?;
		let bytes = serde_json::to_vec(&value)?;
		ensure!(bytes.len() < 1024 * 1024, "aggregate stdout ceiling");
		println!("{}", std::str::from_utf8(&bytes)?);
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	Ok(())
}

#[path = "tiered_measurement/report_tests.rs"]
mod report_tests;
