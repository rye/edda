//! Separately labelled S11b follow-up. Original S11 remains unchanged/failed.
use super::*;
fn label(model: Model) -> &'static str {
	if model == Model::Compact {
		"compact_with_text_address_indexes"
	} else {
		model.name()
	}
}
struct Progress {
	start: Instant,
	count: usize,
	phase: &'static str,
	model: &'static str,
	prefix: usize,
	root: Option<std::path::PathBuf>,
}
impl Progress {
	fn new() -> Self {
		Self {
			start: Instant::now(),
			count: 0,
			phase: "not_started",
			model: "none",
			prefix: 0,
			root: None,
		}
	}
	fn mark(&mut self, phase: &'static str, model: &'static str, prefix: usize) -> Result<()> {
		ensure!(self.count < 64 && prefix <= 10000, "S11b marker bound");
		let value =
			json!({"stage":phase,"model":model,"prefix":prefix,"elapsed_ms":millis(self.start)});
		let bytes = serde_json::to_vec(&value)?;
		ensure!(bytes.len() <= 256, "S11b marker bytes");
		println!("{}", std::str::from_utf8(&bytes)?);
		self.count += 1;
		self.phase = phase;
		self.model = model;
		self.prefix = prefix;
		Ok(())
	}
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn compare_indexed(
	pg: &IsolatedPostgres,
	monitor: &footprint::Monitor,
	input: Prepared,
	actual: bool,
	progress: &mut Progress,
) -> Result<Value> {
	let mut recorder = Recorder::default();
	let mut results = Vec::new();
	let mut reference = Vec::new();
	let mut columns = Vec::new();
	for model in [Model::Reference, Model::Compact, Model::Fused] {
		progress.mark("model_setup", label(model), 0)?;
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse'").execute(&mut db).await?;
		let setup = Instant::now();
		migrate_tiered(&mut db).await?;
		audit_tiered(&mut db).await?;
		let migration_ms = millis(setup);
		recorder
			.record(&mut db, pg, label(model), "migrated_empty")
			.await?;
		let migrated_active = active(&recorder, model)?;
		let setup = Instant::now();
		install(&mut db, model).await?;
		if model == Model::Compact {
			super::super::physical_lookup_plan_tests::add_compact_read_compatibility_indexes(
				&mut db,
			)
			.await?;
			ensure!(
				audit_tiered(&mut db).await.is_err(),
				"indexed diagnostic layout accepted by runtime audit"
			);
		}
		let ddl_ms = millis(setup);
		recorder
			.record(&mut db, pg, label(model), "model_empty")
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
			progress.mark("write", label(model), target)?;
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
			progress.mark("statistics", label(model), target)?;
			let statistics = Instant::now();
			for table in BTreeSet::from([model.table(), model.evidence()]) {
				sqlx::query(sqlx::AssertSqlSafe(format!("ANALYZE {table}")))
					.execute(&mut db)
					.await?;
			}
			let statistics_ms = millis(statistics);
			let generated_wal = wal_delta(&mut db, &lsn).await?;
			progress.mark("readback", label(model), target)?;
			let t = Instant::now();
			check(&mut db, &expected).await?;
			no_details(&mut db).await?;
			let readback_ms = millis(t);
			let t = Instant::now();
			progress.mark("queries", label(model), target)?;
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
			progress.mark("allocation", label(model), target)?;
			let t = Instant::now();
			recorder
				.record(&mut db, pg, label(model), &format!("committed_{target}"))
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
			stages.push(json!({"records":target,"counts":counts.value(),"batches":ranges.len(),"active_allocated":active_bytes,"canonical_sha256":semantic_hash(&expected.values().collect::<Vec<_>>())?,"probe_counts":sets.iter().map(BTreeSet::len).collect::<Vec<_>>(),"probe_sets_sha256":semantic_hash(&sets)?,"logical_values":fields.values().collect::<Vec<_>>(),"batch_preparation_ms":preparation_ms,"write_ms":times,"cumulative_write_ms":cumulative,"statistics_ms":statistics_ms,"readback_ms":readback_ms,"query_ms":query_ms,"allocation_ms":allocation_ms,"generated_wal_bytes":generated_wal,"sampled_phase_cluster_peak":monitor.phase_peak()}));
			previous = target;
		}
		results.push(json!({"model":label(model),"migration_ms":migration_ms,"ddl_ms":ddl_ms,"migrated_active_bytes":migrated_active,"model_empty_active_bytes":empty_active,"active_parents":[model.table(),model.evidence(),"edda_galaxy_v1.source_descriptor","edda_galaxy_v1.source_descriptor_id_seq"],"indexes":shape,"stages":stages}));
	}
	Ok(
		json!({"proof":"S11b separately labelled indexed compact comparison","actual":actual,"selection":input.selection,"typed_input_bytes":input.typed_bytes,"typed_stream_sha256":semantic_hash(&input.pairs)?,"admission_wall_ms":input.admission_ms,"authentication_ms":input.authentication_ms,"validation_ms":input.validation_ms,"adaptation_ms":input.adaptation_ms,"models":results,"logical_columns":columns,"count_columns":["distinct","repeated","exact_replay","differing_input","name_conflict_with_prior_winner","coordinate_conflict_with_prior_winner"],"write_timing_columns":["BEGIN","write_API_or_row_SQL","COMMIT","transaction_wall"],"probe_ordinals":PROBES,"probe_radii":RADII,"probe_order":"each available ordinal: native name, then radius order candidate/exact sets","file_name_prefixes":["edda_galaxy_v1.","edda_market.","edda_cost.","pg_toast.pg_toast_"],"file_names":recorder.encoded_names(),"frame_columns":["model","phase","file_changes","grouped_total","sql_length_changes","temp_counter_files_bytes","cluster_allocated","cluster_logical","wal_files","free_bytes"],"allocation_frames":recorder.frames,"encoding":"S10 lossless dictionaries: prefix names (-1 literal); [object,parent,component,total,main,fsm,vm,init,other], omitted numeric tails zero; [id,null] deletes; components heap/index/TOAST heap/TOAST index=0/1/2/3; SQL length changes [name_id,value]; state crosses DBs as encoding, not reclaim. All frames scoped to v1/market/edda_cost; active is subset, not additive.","limits":["retained report authentication, not fresh source authority; header witnesses are not rehashed","no whole Values/source paths/details/commerce/churn/Seen","base timestamp statistics omit embedded exception clocks; logical sizes are not physical field attribution","reference bulk vs experimental row SQL timings are not throughput comparisons","ANALYZE is equal fixture planner control in all models, not evidence of the old timeout cause","compact_with_text_address_indexes includes and charges both added read indexes; not pure Compact","monitor starts after startup/report work; blocking filesystem work cannot be preempted by async timeout; samples not absolute peaks or quota","no forecast, representativeness, population uniqueness, fit, summed savings or adoption"]}),
	)
}
async fn proof_indexed(actual: bool, progress: &mut Progress) -> Result<()> {
	progress.mark("prepare", "none", 0)?;
	let input = prepare(actual)?;
	progress.mark("startup", "none", 0)?;
	let mut pg = IsolatedPostgres::start().await?;
	let root = pg.root().to_path_buf();
	progress.root = Some(root.clone());
	let monitor = footprint::Monitor::start(root.clone(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=compare_indexed(&pg,&monitor,input,actual,progress)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("S11b periodic bound refused"))};
	let bounded = monitor.check();
	let sampled = monitor.summary();
	drop(monitor);
	progress.mark("cleanup", "none", 0)?;
	let stopped = pg.stop().await;
	drop(pg);
	ensure!(!root.exists(), "S11b owned cleanup incomplete");
	stopped?;
	bounded?;
	let output = json!({"result":result?,"sampled":sampled,"owned_cleanup_confirmed":true});
	let bytes = serde_json::to_vec(&output)?;
	ensure!(
		bytes.len() <= 30 * 1024,
		"S11b aggregate bound refused: {} bytes",
		bytes.len()
	);
	println!("{}", std::str::from_utf8(&bytes)?);
	Ok(())
}
async fn run_indexed(actual: bool) -> Result<()> {
	let mut progress = Progress::new();
	let result = tokio::time::timeout(
		Duration::from_secs(240),
		proof_indexed(actual, &mut progress),
	)
	.await;
	let cleaned = progress.root.as_ref().is_none_or(|p| !p.exists());
	ensure!(cleaned, "S11b owned root cleanup incomplete");
	match result {
		Ok(value) => value,
		Err(_) => anyhow::bail!(
			"S11b 240s deadline; last_stage={} model={} prefix={} owned_root_removed={}",
			progress.phase,
			progress.model,
			progress.prefix,
			cleaned
		),
	}
}
#[tokio::test]
#[ignore = "S11b generated100 only; one owned256MiB/240s cluster"]
async fn generated_headers_compare_indexed_compact_layouts() -> Result<()> {
	run_indexed(false).await
}
#[tokio::test]
#[ignore = "S11b one pinned retained report attempt; one owned256MiB/240s cluster"]
async fn authenticated_headers_compare_indexed_compact_layouts() -> Result<()> {
	run_indexed(true).await
}
