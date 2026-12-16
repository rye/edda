//! S11 retained-report comparison. No production layout or capacity claim.
use super::physical_header_support::{report, report_auth};
use super::*;
use std::io::Write;
const MAX_TYPED: usize = 16 * 1024 * 1024;
const PROBES: [usize; 4] = [0, 99, 999, 9999];
const RADII: [f64; 3] = [0., 1., 1024.];
struct Prepared {
	pairs: Vec<Pair>,
	selection: Value,
	admission_ms: f64,
	authentication_ms: Option<f64>,
	validation_ms: Option<f64>,
	adaptation_ms: f64,
	typed_bytes: usize,
}
fn prepare(actual: bool) -> Result<Prepared> {
	let admission = Instant::now();
	let (samples, authentication_ms, validation_ms) = if actual {
		let path = std::env::var_os("EDDA_S11_PREFLIGHT_REPORT")
			.context("explicit S11 report mode required")?;
		{
			let (samples, authentication, validation) =
				report_auth::authenticated_headers_timed(std::path::Path::new(&path))?;
			(
				samples,
				Some(authentication.as_secs_f64() * 1000.),
				Some(validation.as_secs_f64() * 1000.),
			)
		}
	} else {
		let mut headers = Vec::new();
		let mut bytes = 0;
		for id in 0..100u64 {
			let raw = json!({"id64":1000+id,"name":format!("Generated S11 {} {}",id%11,"q".repeat((id%37) as usize)),"coords":{"x":f64::from(u32::try_from(id).expect("bounded fixture value"))-50.,"y":f64::from(u32::try_from(id).expect("bounded fixture value"))*-0.125,"z":f64::from(u32::try_from(id%17).expect("bounded fixture value"))*1024.},"date":"2026-10-18T00:00:00Z"});
			let encoded = serde_json::to_vec(&raw)?;
			bytes += encoded.len();
			headers.push(report::Witnessed {
				raw,
				digest: format!("{:x}", Sha256::digest(encoded)),
			});
		}
		ensure!(bytes <= 2 * 1024 * 1024, "generated source bound");
		(
			report::Samples {
				artifact_sha256: String::new(),
				headers,
				whole: Vec::new(),
				summary: json!({"mode":"generated development, 100 complete header-only objects","source_bytes":bytes,"no_upstream_artifact":true}),
			},
			None,
			None,
		)
	};
	ensure!(
		samples.whole.is_empty() && samples.headers.len() == if actual { 10000 } else { 100 },
		"complete input required"
	);
	let admission_ms = millis(admission);
	let adaptation = Instant::now();
	let pairs = samples
		.headers
		.iter()
		.map(|h| {
			spansh_directory_with_raw_digest(
				&h.raw,
				World::Live,
				actual.then_some(samples.artifact_sha256.as_str()),
				&h.digest,
			)
		})
		.collect::<Result<Vec<_>>>()?;
	let adaptation_ms = millis(adaptation);
	let typed_bytes = encoded_bytes(&pairs, if actual { MAX_TYPED } else { 2 * 1024 * 1024 })?;
	Ok(Prepared {
		pairs,
		selection: samples.summary,
		admission_ms,
		authentication_ms,
		validation_ms,
		adaptation_ms,
		typed_bytes,
	})
}
#[derive(Default)]
struct Counts {
	seen: BTreeMap<SystemKey, BTreeSet<String>>,
	repeated: usize,
	replay: usize,
	differing: usize,
	names: usize,
	positions: usize,
}
impl Counts {
	fn apply(&mut self, expected: &mut BTreeMap<SystemKey, Pair>, pairs: &[Pair]) -> Result<()> {
		for p in pairs {
			let digest = semantic_hash(p)?;
			let seen = self.seen.entry(p.0.key).or_default();
			if !seen.is_empty() {
				self.repeated += 1;
				if seen.contains(&digest) {
					self.replay += 1;
				} else {
					self.differing += 1;
				}
			}
			seen.insert(digest);
			if let Some(prior) = expected.get(&p.0.key) {
				self.names += usize::from(prior.0.name != p.0.name);
				self.positions += usize::from(prior.0.position_ly != p.0.position_ly);
			}
			fold(expected, std::slice::from_ref(p))?;
		}
		Ok(())
	}
	fn value(&self) -> Value {
		json!([
			self.seen.len(),
			self.repeated,
			self.replay,
			self.differing,
			self.names,
			self.positions
		])
	}
}
fn batches(pairs: &[Pair]) -> Result<Vec<std::ops::Range<usize>>> {
	ensure!(!pairs.is_empty(), "empty phase");
	let mut result = Vec::new();
	let mut start = 0;
	let mut size = 2;
	for (i, p) in pairs.iter().enumerate() {
		let n = encoded_bytes(p, 8 * 1024 * 1024)?;
		ensure!(n + 2 <= 8 * 1024 * 1024, "singleton batch overflow");
		if i - start == 1024 || size + n + usize::from(i > start) > 8 * 1024 * 1024 {
			result.push(start..i);
			start = i;
			size = 2;
		}
		size += n + usize::from(i > start);
	}
	result.push(start..pairs.len());
	for r in &result {
		encoded_bytes(&&pairs[r.clone()], 8 * 1024 * 1024)?;
	}
	Ok(result)
}
async fn probes(db: &mut PgConnection, pairs: &[Pair]) -> Result<Vec<BTreeSet<SystemKey>>> {
	let mut sets = Vec::new();
	for ordinal in PROBES.into_iter().filter(|i| *i < pairs.len()) {
		let e = &pairs[ordinal].0;
		let names:Vec<(String,String)>=sqlx::query_as("SELECT world::text,address::text FROM edda_galaxy_v1.system_index WHERE world=$1::edda_galaxy_v1.world AND lower(name)=lower($2)").bind(world(e.key.world)).bind(&e.name).fetch_all(&mut *db).await?;
		sets.push(
			names
				.into_iter()
				.map(|(w, a)| key(&w, &a))
				.collect::<Result<_>>()?,
		);
		for radius in RADII {
			for exact in [false, true] {
				let sql = format!(
					"SELECT world::text,address::text FROM edda_galaxy_v1.system_index WHERE world=$1::edda_galaxy_v1.world AND public.cube_enlarge(public.cube(ARRAY[x,y,z]),0.0009765625,3) && public.cube(ARRAY[$2::float8-$5::float8,$3::float8-$5::float8,$4::float8-$5::float8],ARRAY[$2::float8+$5::float8,$3::float8+$5::float8,$4::float8+$5::float8]) {}",
					if exact {
						"AND (x-$2)*(x-$2)+(y-$3)*(y-$3)+(z-$4)*(z-$4)<=$5*$5"
					} else {
						""
					}
				);
				let rows: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
					.bind(world(e.key.world))
					.bind(e.position_ly.x)
					.bind(e.position_ly.y)
					.bind(e.position_ly.z)
					.bind(radius)
					.fetch_all(&mut *db)
					.await?;
				sets.push(
					rows.into_iter()
						.map(|(w, a)| key(&w, &a))
						.collect::<Result<_>>()?,
				);
			}
		}
	}
	Ok(sets)
}
async fn no_details(db: &mut PgConnection) -> Result<()> {
	let n:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM edda_galaxy_v1.membership)+(SELECT count(*) FROM edda_galaxy_v1.chunk)+(SELECT count(*) FROM edda_galaxy_v1.system_metadata)+(SELECT count(*) FROM edda_galaxy_v1.system_detail)+(SELECT count(*) FROM edda_galaxy_v1.body_detail)+(SELECT count(*) FROM edda_galaxy_v1.station_detail)+(SELECT count(*) FROM edda_market.observation)").fetch_one(db).await?;
	ensure!(n == 0, "directory-only boundary failed");
	Ok(())
}
fn active(recorder: &Recorder, model: Model) -> Result<u64> {
	let parents = [
		model.table(),
		model.evidence(),
		"edda_galaxy_v1.source_descriptor",
		"edda_galaxy_v1.source_descriptor_id_seq",
	];
	let mut bytes = 0;
	for v in recorder.last.values() {
		if parents.contains(&v[0].as_str().context("allocation parent")?) {
			bytes += v[2].as_u64().context("allocation bytes")?;
		}
	}
	Ok(bytes)
}
async fn compare(
	pg: &IsolatedPostgres,
	monitor: &footprint::Monitor,
	input: Prepared,
	actual: bool,
) -> Result<Value> {
	let mut recorder = Recorder::default();
	let mut results = Vec::new();
	let mut reference = Vec::new();
	let mut columns = Vec::new();
	for model in [Model::Reference, Model::Compact, Model::Fused] {
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse'").execute(&mut db).await?;
		let setup = Instant::now();
		migrate_tiered(&mut db).await?;
		audit_tiered(&mut db).await?;
		let migration_ms = millis(setup);
		recorder
			.record(&mut db, pg, model.name(), "migrated_empty")
			.await?;
		let migrated_active = active(&recorder, model)?;
		let setup = Instant::now();
		install(&mut db, model).await?;
		let ddl_ms = millis(setup);
		recorder
			.record(&mut db, pg, model.name(), "model_empty")
			.await?;
		let empty_active = active(&recorder, model)?;
		let shape = index_shapes(&mut db, model).await?;
		let mut expected = BTreeMap::new();
		let mut counts = Counts::default();
		let mut stages = Vec::new();
		let mut previous = 0;
		let mut cumulative = [0.; 4];
		for target in if actual {
			vec![100, 1000, 10000]
		} else {
			vec![100]
		} {
			monitor.check()?;
			monitor.reset_phase();
			let preparation = Instant::now();
			let ranges = batches(&input.pairs[previous..target])?;
			let preparation_ms = millis(preparation);
			let lsn = wal(&mut db).await?;
			let mut times = [0.; 4];
			for range in &ranges {
				monitor.check()?;
				let slice = &input.pairs[previous + range.start..previous + range.end];
				let t = Instant::now();
				let step = Instant::now();
				let mut tx = db.begin().await?;
				times[0] += millis(step);
				let step = Instant::now();
				write(&mut tx, model, slice).await?;
				times[1] += millis(step);
				let step = Instant::now();
				tx.commit().await?;
				times[2] += millis(step);
				times[3] += millis(t);
				counts.apply(&mut expected, slice)?;
			}
			for (total, time) in cumulative.iter_mut().zip(times) {
				*total += time;
			}
			let generated_wal = wal_delta(&mut db, &lsn).await?;
			let t = Instant::now();
			check(&mut db, &expected).await?;
			no_details(&mut db).await?;
			let readback_ms = millis(t);
			let t = Instant::now();
			let sets = probes(&mut db, &input.pairs[..target]).await?;
			if model == Model::Reference {
				reference.push(sets.clone());
			} else {
				ensure!(
					reference[stages.len()] == sets,
					"native query equality failed"
				);
			}
			let query_ms = millis(t);
			let t = Instant::now();
			recorder
				.record(&mut db, pg, model.name(), &format!("committed_{target}"))
				.await?;
			let active_bytes = active(&recorder, model)?;
			let mut fields = BTreeMap::new();
			logical_columns(&logical(&mut db, model).await?, "", &mut fields);
			let labels: Vec<_> = fields.keys().cloned().collect();
			if columns.is_empty() {
				columns = labels;
			} else {
				ensure!(columns == labels, "logical column schema");
			}
			let allocation_ms = millis(t);
			stages.push(json!({"records":target,"counts":counts.value(),"batches":ranges.len(),"active_allocated":active_bytes,"canonical_sha256":semantic_hash(&expected.values().collect::<Vec<_>>())?,"probe_counts":sets.iter().map(BTreeSet::len).collect::<Vec<_>>(),"probe_sets_sha256":semantic_hash(&sets)?,"logical_values":fields.values().collect::<Vec<_>>(),"batch_preparation_ms":preparation_ms,"write_ms":times,"cumulative_write_ms":cumulative,"readback_ms":readback_ms,"query_ms":query_ms,"allocation_ms":allocation_ms,"generated_wal_bytes":generated_wal,"sampled_phase_cluster_peak":monitor.phase_peak()}));
			previous = target;
		}
		results.push(json!({"model":model.name(),"migration_ms":migration_ms,"ddl_ms":ddl_ms,"migrated_active_bytes":migrated_active,"model_empty_active_bytes":empty_active,"active_parents":[model.table(),model.evidence(),"edda_galaxy_v1.source_descriptor","edda_galaxy_v1.source_descriptor_id_seq"],"indexes":shape,"stages":stages}));
	}
	Ok(
		json!({"proof":"S11 retained-header comparison","actual":actual,"selection":input.selection,"typed_input_bytes":input.typed_bytes,"typed_stream_sha256":semantic_hash(&input.pairs)?,"admission_wall_ms":input.admission_ms,"authentication_ms":input.authentication_ms,"validation_ms":input.validation_ms,"adaptation_ms":input.adaptation_ms,"models":results,"logical_columns":columns,"count_columns":["distinct","repeated","exact_replay","differing_input","name_conflict_with_prior_winner","coordinate_conflict_with_prior_winner"],"write_timing_columns":["BEGIN","write_API_or_row_SQL","COMMIT","transaction_wall"],"probe_ordinals":PROBES,"probe_radii":RADII,"probe_order":"each available ordinal: native name, then radius order candidate/exact sets","file_name_prefixes":["edda_galaxy_v1.","edda_market.","edda_cost.","pg_toast.pg_toast_"],"file_names":recorder.encoded_names(),"frame_columns":["model","phase","file_changes","grouped_total","sql_length_changes","temp_counter_files_bytes","cluster_allocated","cluster_logical","wal_files","free_bytes"],"allocation_frames":recorder.frames,"encoding":"S10 lossless dictionaries: prefix names (-1 literal); [object,parent,component,total,main,fsm,vm,init,other], omitted numeric tails zero; [id,null] deletes; components heap/index/TOAST heap/TOAST index=0/1/2/3; SQL length changes [name_id,value]; state crosses DBs as encoding, not reclaim. All frames scoped to v1/market/edda_cost; active is subset, not additive.","limits":["retained report authentication, not fresh source authority; header witnesses are not rehashed","no whole Values/source paths/details/commerce/churn/Seen","base timestamp statistics omit embedded exception clocks; logical sizes are not physical field attribution","reference bulk vs experimental row SQL timings are not throughput comparisons","monitor starts after startup/report work; blocking filesystem work cannot be preempted by async timeout; samples not absolute peaks or quota","no forecast, representativeness, population uniqueness, fit, summed savings or adoption"]}),
	)
}
async fn proof(actual: bool) -> Result<()> {
	let input = prepare(actual)?;
	let mut pg = IsolatedPostgres::start().await?;
	let root = pg.root().to_path_buf();
	let monitor = footprint::Monitor::start(root.clone(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=compare(&pg,&monitor,input,actual)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("S11 periodic bound refused"))};
	let bounded = monitor.check();
	let sampled = monitor.summary();
	drop(monitor);
	let stopped = pg.stop().await;
	drop(pg);
	ensure!(!root.exists(), "S11 owned cleanup incomplete");
	stopped?;
	bounded?;
	let output = json!({"result":result?,"sampled":sampled,"owned_cleanup_confirmed":true});
	let bytes = serde_json::to_vec(&output)?;
	ensure!(
		bytes.len() <= 30 * 1024,
		"S11 output allocation refused: {} bytes",
		bytes.len()
	);
	// Lossless aggregate-only DEFLATE dictionary compression keeps both raw logs
	// plus provenance inside the frozen worker evidence allowance. No source or
	// canonical payload is copied or re-encoded by this diagnostic wrapper.
	let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
	gzip.write_all(&bytes)?;
	let compressed = gzip.finish()?;
	let mut hex = String::with_capacity(compressed.len() * 2);
	for byte in compressed {
		std::fmt::Write::write_fmt(&mut hex, format_args!("{byte:02x}"))?;
	}
	let wire = json!({"encoding":"gzip-hex aggregate JSON; all original bytes preserved","decoded_json_bytes":bytes.len(),"decoded_json_sha256":format!("{:x}",Sha256::digest(&bytes)),"aggregate_gzip_hex":hex});
	let wire = serde_json::to_vec(&wire)?;
	ensure!(wire.len() <= 15 * 1024, "S11 lossless log budget refused");
	println!("{}", std::str::from_utf8(&wire)?);
	Ok(())
}
async fn run(actual: bool) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), proof(actual))
		.await
		.context("S11 entire proof 240s deadline")??;
	Ok(())
}
#[tokio::test]
#[ignore = "S11 generated development only; one owned 256MiB/240s cluster"]
async fn generated_headers_compare_directory_layouts() -> Result<()> {
	run(false).await
}
#[tokio::test]
#[ignore = "S11 explicit pinned retained report only; one owned 256MiB/240s cluster"]
async fn authenticated_headers_compare_directory_layouts() -> Result<()> {
	run(true).await
}

#[path = "physical_header_bridge_tests.rs"]
mod indexed_bridge;
