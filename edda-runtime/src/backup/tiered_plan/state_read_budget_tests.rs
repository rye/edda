use super::super::state_ordered_rows::{Framer, sample};
use super::*;

fn limits() -> ReadLimits {
	ReadLimits {
		bounds: Bounds {
			rows: 64,
			row_bytes: 4096,
			total_bytes: 4096,
			key_bytes: 256,
		},
		projection: ProjectionLimits {
			field_bytes: 64,
			framed_bytes: 4096,
			key_bytes: 256,
			data_row_bytes: 2048,
		},
		total_rows: 64,
		total_framed_bytes: 2_097_152,
		total_data_row_bytes: 16384,
		projection_queries: 128,
		deadline_ms: 30000,
		expected_pg_major: 18,
	}
}
fn table(i: usize) -> &'static Table {
	TABLES
		.iter()
		.filter(|t| t.persistence == Persistence::Durable)
		.nth(i)
		.unwrap()
}
fn report(t: &'static Table, row: bool, l: ReadLimits) -> RowReport {
	let mut f = Framer::new(t, l.bounds).unwrap();
	if row {
		f.push(&sample(t)).unwrap();
	}
	f.finish().unwrap()
}
type State = (
	usize,
	bool,
	bool,
	bool,
	Option<u64>,
	u32,
	u64,
	u64,
	u64,
	u64,
	u64,
);
fn state(b: &Budget) -> State {
	(
		b.completed,
		b.active,
		b.eof,
		b.pending_row,
		b.inflight,
		b.queries,
		b.rows,
		b.framed,
		b.data,
		b.table_rows,
		b.table_framed,
	)
}
#[test]
fn read_limits_couple_framer_projection_and_finite_work_without_reservation() {
	assert!(limits().valid());
	for i in 0..16 {
		let mut l = limits();
		match i {
			0 => l.total_rows = 0,
			1 => l.total_rows = 65,
			2 => l.bounds.rows = 65,
			3 => l.bounds.row_bytes = 4095,
			4 => l.bounds.key_bytes = 255,
			5 => l.total_framed_bytes = 2_097_153,
			6 => l.total_data_row_bytes = 4_194_305,
			7 => l.projection_queries = 25,
			8 => l.projection_queries = 129,
			9 => l.deadline_ms = 0,
			10 => l.deadline_ms = 30001,
			11 => l.expected_pg_major = 14,
			12 => l.expected_pg_major = 19,
			13 => l.total_framed_bytes = 4095,
			14 => l.total_data_row_bytes = 2047,
			_ => l.projection.field_bytes = 65537,
		}
		assert!(!l.valid(), "case{i}");
		assert!(matches!(Budget::new(l), Err(Failure::Input)));
	}
}
#[test]
fn work_accounting_requires_all_ordered_tables_and_real_eof_assertions() {
	let l = limits();
	let mut b = Budget::new(l).unwrap();
	assert!(b.deadline() > Instant::now());
	let (mut rows, mut frames, mut data) = (0, 0, 0);
	for i in 0..26 {
		let t = table(i);
		b.open_table(t.name).unwrap();
		let has_row = i % 3 == 0;
		let r = report(t, has_row, l);
		if has_row {
			b.begin_query().unwrap();
			b.finish_query(Some(128)).unwrap();
			b.accept_row(r.framed_bytes).unwrap();
			rows += 1;
			frames += r.framed_bytes;
			data += 128;
		}
		b.begin_query().unwrap();
		b.finish_query(None).unwrap();
		b.close_table(&r).unwrap();
	}
	assert_eq!(
		(b.completed, b.queries, b.rows, b.framed, b.data),
		(26, 35, rows, frames, data)
	);
	b.finish().unwrap();
	assert!(matches!(
		Budget::new(l).unwrap().finish(),
		Err(Failure::Protocol)
	));
}
#[test]
fn inflight_and_failed_admission_poison_without_counter_publication() {
	let mut b = Budget::new(limits()).unwrap();
	b.open_table(table(0).name).unwrap();
	let cap = b.begin_query().unwrap().data_row_bytes;
	let before = state(&b);
	assert_eq!(b.finish_query(Some(cap + 1)), Err(Failure::Protocol));
	assert_eq!(state(&b), before);
	assert_eq!(b.begin_query().err(), Some(Failure::Poisoned));
	assert_eq!(b.finish(), Err(Failure::Poisoned));
	let mut b = Budget::new(limits()).unwrap();
	b.open_table(table(0).name).unwrap();
	b.begin_query().unwrap();
	let before = state(&b);
	assert_eq!(b.begin_query().err(), Some(Failure::InFlight));
	assert_eq!(state(&b), before);
	let mut b = Budget::new(limits()).unwrap();
	b.open_table(table(0).name).unwrap();
	b.begin_query().unwrap();
	assert_eq!(b.finish_query(Some(0)), Err(Failure::Protocol));
}
#[test]
fn cumulative_data_row_allowance_shrinks_and_cannot_assume_final_eof() {
	let mut l = limits();
	l.total_data_row_bytes = 3072;
	let mut b = Budget::new(l).unwrap();
	let t = table(0);
	let r = report(t, true, l);
	b.open_table(t.name).unwrap();
	assert_eq!(b.begin_query().unwrap().data_row_bytes, 2048);
	b.finish_query(Some(1500)).unwrap();
	b.accept_row(r.framed_bytes).unwrap();
	assert_eq!(b.begin_query().unwrap().data_row_bytes, 1572);
	b.finish_query(None).unwrap();
	b.close_table(&r).unwrap();
	assert_eq!(b.data, 1500);
	b.open_table(table(1).name).unwrap();
	assert_eq!(b.begin_query().unwrap().data_row_bytes, 1572);
	let mut l = limits();
	l.total_data_row_bytes = 2048;
	let mut b = Budget::new(l).unwrap();
	b.open_table(t.name).unwrap();
	b.begin_query().unwrap();
	b.finish_query(Some(1025)).unwrap();
	b.accept_row(report(t, true, l).framed_bytes).unwrap();
	let before = state(&b);
	assert_eq!(b.begin_query().err(), Some(Failure::Limit));
	assert_eq!(state(&b), before);
	assert_eq!(b.finish(), Err(Failure::Poisoned));
}
#[test]
fn row_frame_and_query_limits_refuse_whole_operation_not_a_prefix() {
	let mut l = limits();
	l.total_rows = 1;
	l.bounds.rows = 1;
	let mut b = Budget::new(l).unwrap();
	let t = table(0);
	let r = report(t, true, l);
	b.open_table(t.name).unwrap();
	b.begin_query().unwrap();
	b.finish_query(Some(128)).unwrap();
	b.accept_row(r.framed_bytes).unwrap();
	b.begin_query().unwrap();
	b.finish_query(Some(128)).unwrap();
	let before = state(&b);
	assert_eq!(b.accept_row(r.framed_bytes), Err(Failure::Limit));
	assert_eq!(state(&b), before);
	let mut l = limits();
	l.projection_queries = 26;
	let mut b = Budget::new(l).unwrap();
	for i in 0..25 {
		let t = table(i);
		let r = report(t, i == 0, l);
		b.open_table(t.name).unwrap();
		if i == 0 {
			b.begin_query().unwrap();
			b.finish_query(Some(128)).unwrap();
			b.accept_row(r.framed_bytes).unwrap();
		}
		b.begin_query().unwrap();
		b.finish_query(None).unwrap();
		b.close_table(&r).unwrap();
	}
	assert_eq!(b.queries, 26);
	b.open_table(table(25).name).unwrap();
	let before = state(&b);
	assert_eq!(b.begin_query().err(), Some(Failure::Limit));
	assert_eq!(state(&b), before);
	let mut l = limits();
	l.bounds.row_bytes = 256;
	l.bounds.total_bytes = 256;
	l.bounds.key_bytes = 64;
	l.projection.framed_bytes = 256;
	l.projection.key_bytes = 64;
	l.total_framed_bytes = 256;
	let mut b = Budget::new(l).unwrap();
	let mut refused = false;
	for i in 0..26 {
		let t = table(i);
		let r = report(t, true, l);
		b.open_table(t.name).unwrap();
		b.begin_query().unwrap();
		b.finish_query(Some(128)).unwrap();
		let before = state(&b);
		if b.accept_row(r.framed_bytes).is_err() {
			assert_eq!(state(&b), before);
			refused = true;
			break;
		}
		b.begin_query().unwrap();
		b.finish_query(None).unwrap();
		b.close_table(&r).unwrap();
	}
	assert!(refused);
	assert_eq!(b.finish(), Err(Failure::Poisoned));
}
#[test]
fn deadline_order_and_checked_overflow_cannot_publish_completion() {
	let mut b = Budget::new(limits()).unwrap();
	assert_eq!(b.open_table(table(1).name), Err(Failure::Order));
	assert_eq!(b.finish(), Err(Failure::Poisoned));
	let l = limits();
	let mut b = Budget::new(l).unwrap();
	let t = table(0);
	b.open_table(t.name).unwrap();
	let before = state(&b);
	assert_eq!(b.close_table(&report(t, false, l)), Err(Failure::Protocol));
	assert_eq!(state(&b), before);
	let mut b = Budget::new(l).unwrap();
	b.deadline = Instant::now();
	assert_eq!(b.open_table(t.name), Err(Failure::Deadline));
	assert_eq!(b.finish(), Err(Failure::Poisoned));
	let mut b = Budget::new(l).unwrap();
	b.open_table(t.name).unwrap();
	b.begin_query().unwrap();
	b.finish_query(Some(128)).unwrap();
	b.rows = u64::MAX;
	let before = state(&b);
	assert_eq!(
		b.accept_row(report(t, true, l).framed_bytes),
		Err(Failure::Limit)
	);
	assert_eq!(state(&b), before);
	let mut b = Budget::new(l).unwrap();
	b.open_table(t.name).unwrap();
	b.data = u64::MAX;
	let before = state(&b);
	assert_eq!(b.begin_query().err(), Some(Failure::Limit));
	assert_eq!(state(&b), before);
}

#[tokio::test]
#[ignore = "owned metadata/settings gate only; <=64 metadata rows/2MiB,256MiB/120s"]
async fn fresh_metadata_fits_frozen_read_limits_and_settings() -> anyhow::Result<()> {
	use edda_test_support::IsolatedPostgres;
	use sqlx::Connection;
	tokio::time::timeout(Duration::from_secs(120), async {
		let mut pg = IsolatedPostgres::start().await?;
		let root = pg.root().to_path_buf();
		let (mut allocated, mut logical, mut samples) = (0u64, 0u64, 0u64);
		let proof = async {
			let database = pg.create_database().await?;
			let mut db = database.connect().await?;
			sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse';SET work_mem='1MB';SET temp_file_limit='8MB';SET hash_mem_multiplier=1;SET max_parallel_workers_per_gather=0;SET jit=off").execute(&mut db).await?;
			edda_galaxy::tiered::migrate_tiered_through(&mut db,edda_galaxy::tiered::SNAPSHOT_TIERED_SCHEMA_VERSION).await?;
			let mut tx = db.begin().await?;
			sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY;SET LOCAL search_path=pg_catalog,public;SET LOCAL row_security=off;SET LOCAL statement_timeout='5s';SET LOCAL lock_timeout='500ms'").execute(&mut *tx).await?;
			super::super::state_catalog::inspect_catalog_and_privileges(&mut tx).await.map_err(anyhow::Error::msg)?;
			let settings: (i32, i64, i64, String, String, String, String, String) = sqlx::query_as("SELECT current_setting('server_version_num')::int4/10000,(SELECT setting::int8 FROM pg_catalog.pg_settings WHERE name='work_mem'),(SELECT setting::int8 FROM pg_catalog.pg_settings WHERE name='temp_file_limit'),current_setting('hash_mem_multiplier'),current_setting('max_parallel_workers_per_gather'),current_setting('jit'),current_setting('client_encoding'),current_setting('server_encoding')").fetch_one(&mut *tx).await?;
			anyhow::ensure!((15..=18).contains(&settings.0) && settings.1 == 1024 && settings.2 == 8192 && settings.3 == "1" && settings.4 == "0" && settings.5 == "off" && settings.6 == "UTF8" && settings.7 == "UTF8", "owned reader settings gate");
			let (rows, largest, total): (i64, i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy.migration)+(SELECT count(*) FROM edda_galaxy_v1.migration)+(SELECT count(*) FROM edda_market.control),max(n),sum(n)::int8 FROM (SELECT octet_length(shape::text)::int8 n FROM edda_galaxy.migration UNION ALL SELECT octet_length(shape::text)::int8 FROM edda_galaxy_v1.migration) s").fetch_one(&mut *tx).await?;
			anyhow::ensure!(rows<=64 && largest<=65536 && total<=2_097_152,"generated metadata projection bound");
			println!("{}",serde_json::json!({"metadata_gate":{"pg_major":settings.0,"rows":rows,"largest_shape_text_bytes":largest,"total_shape_text_bytes":total}}));
			tx.rollback().await?;db.close().await?;Ok::<(),anyhow::Error>(())
		};
		let result = {let watch = async {loop {let a=pg.allocated_footprint_bytes()?;let l=pg.footprint_bytes()?;allocated=allocated.max(a);logical=logical.max(l);samples+=1;anyhow::ensure!(a<=268_435_456 && l<=268_435_456,"owned read gate allocation bound");tokio::time::sleep(Duration::from_millis(20)).await;}};tokio::select!{r=proof=>r,r=watch=>r}};
		let stopped = pg.stop().await;drop(pg);let cleanup=!root.exists();println!("{}",serde_json::json!({"proof":"reader_metadata_gate","allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"cap_bytes":268_435_456,"cleanup_confirmed":cleanup,"limits":"generated metadata/settings only; startup/synchronous pauses unsampled; no physical quota/capture"}));stopped?;anyhow::ensure!(cleanup && samples>0,"owned gate cleanup/sampling");result
	}).await??;
	Ok(())
}
