//! cargo run -p edda-galaxy --example measure-sample -- SAMPLE.jsonl 500
//! Creates only a disposable edda-test-support PostgreSQL cluster. No DB URL.
use anyhow::{Context, Result, ensure};
use edda_galaxy::{ingest_spansh_chunk, migrate, status};
use edda_test_support::IsolatedPostgres;
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sqlx::Row;
use std::io::Write;
#[derive(Default)]
struct ByteCount(usize);
impl Write for ByteCount {
	fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
		self.0 += bytes.len();
		Ok(bytes.len())
	}
	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}
use std::{
	fs::File,
	io::{BufRead, BufReader, Read},
	time::Instant,
};
#[tokio::main]
async fn main() -> Result<()> {
	let args: Vec<String> = std::env::args().collect();
	let path = args
		.get(1)
		.context("usage: measure-sample SAMPLE.jsonl [limit=100]")?;
	let limit: usize = args.get(2).map(|n| n.parse()).transpose()?.unwrap_or(100);
	ensure!(
		(1..=2000).contains(&limit),
		"limit must be 1..2000 (fixture storage bound)"
	);
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;
	let started = Instant::now();
	let mut systems = 0;
	let mut applied_fields = 0;
	let mut skipped_future_patches = 0;
	let mut bytes = 0;
	let mut batch = Vec::new();
	let mut batch_bytes = 2;
	let mut input_gzip = GzEncoder::new(ByteCount::default(), Compression::best());
	// Hard line bound keeps this proof bounded even on a malformed input file.
	let mut reader = BufReader::new(File::open(path)?);
	while systems < limit {
		let mut line = String::new();
		let n = Read::by_ref(&mut reader)
			.take(32 * 1024 * 1024 + 1)
			.read_line(&mut line)?;
		ensure!(n <= 16 * 1024 * 1024, "sample record exceeds 16 MiB");
		if n == 0 {
			break;
		}
		let value: Value = serde_json::from_str(&line)?;
		let encoded = serde_json::to_vec(&value)?;
		if !batch.is_empty() && (batch.len() == 64 || batch_bytes + encoded.len() + 1 > 1024 * 1024)
		{
			let report = ingest_spansh_chunk(&mut db, &batch, "bounded-sample").await?;
			applied_fields += report.applied;
			skipped_future_patches += report.skipped_future_patches;
			batch.clear();
			batch_bytes = 2;
		}
		batch_bytes += encoded.len() + usize::from(!batch.is_empty());
		batch.push(value);
		input_gzip.write_all(line.as_bytes())?;
		bytes += n;
		systems += 1;
		if systems % 100 == 0 {
			eprintln!(
				"measured {systems}/{limit} systems; {bytes} input bytes; {applied_fields} applied fields"
			);
		}
	}
	if !batch.is_empty() {
		let report = ingest_spansh_chunk(&mut db, &batch, "bounded-sample").await?;
		applied_fields += report.applied;
		skipped_future_patches += report.skipped_future_patches;
	}
	let input_gzip_bytes = input_gzip.finish()?.0;
	let relations:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('table',c.relname,'heap_bytes',pg_relation_size(c.oid),'toast_including_its_index_bytes',CASE WHEN c.reltoastrelid=0 THEN 0 ELSE pg_total_relation_size(c.reltoastrelid) END,'table_index_bytes',pg_indexes_size(c.oid),'total_bytes',pg_total_relation_size(c.oid)) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_galaxy' AND c.relkind='r' ORDER BY c.relname").fetch_all(&mut db).await?;
	let rows=sqlx::query("SELECT kind,count(*),sum(pg_column_size(data))::bigint,sum(pg_column_size(provenance))::bigint FROM edda_galaxy.entity GROUP BY kind ORDER BY kind").fetch_all(&mut db).await?;
	let entities:Vec<Value>=rows.iter().map(|r| json!({"kind":r.get::<String,_>(0),"rows":r.get::<i64,_>(1),"stored_data_bytes":r.get::<i64,_>(2),"stored_provenance_bytes":r.get::<i64,_>(3)})).collect();
	println!(
		"{}",
		serde_json::to_string_pretty(
			&json!({"sample_only":true,"complete_baseline":false,"input_bytes":bytes,"input_gzip_bytes":input_gzip_bytes,"relations":relations,"systems":systems,"limit":limit,"limit_reached":systems==limit,"applied_fields":applied_fields,"skipped_future_patches":skipped_future_patches,"seconds":started.elapsed().as_secs_f64(),"entities":entities,"storage":status(&mut db).await?,"cluster_bytes":pg.footprint_bytes()?})
		)?
	);
	pg.stop().await?;
	Ok(())
}
