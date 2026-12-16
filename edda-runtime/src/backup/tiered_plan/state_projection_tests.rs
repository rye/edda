use super::super::state_ordered_rows::{Framer, sample};
use super::*;
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use sqlx::{Connection, PgConnection};
use std::time::Duration;

fn limits() -> Limits {
	Limits {
		field_bytes: 65536,
		framed_bytes: 1_048_576,
		key_bytes: 65536,
		data_row_bytes: 2_097_152,
	}
}
fn bounds() -> Bounds {
	Bounds {
		rows: 64,
		row_bytes: 1_048_576,
		total_bytes: 2_097_152,
		key_bytes: 65536,
	}
}
#[test]
fn projection_plans_are_closed_typed_and_one_row_without_offsets() {
	for table in TABLES {
		let plan = Projection::new(table.name);
		if table.persistence == Persistence::Rebuildable {
			assert!(plan.is_err());
			continue;
		}
		let plan = plan.unwrap();
		assert_eq!(plan.table().name, table.name);
		assert!(plan.sql.len() <= 65536 && table.columns.len() <= MAX_COLUMNS);
		assert!(plan.sql.contains("LIMIT 1") && !plan.sql.contains("OFFSET"));
		assert!(plan.sql.contains("CASE WHEN admitted THEN v0 END AS v0"));
		assert_eq!(
			plan.types.len(),
			4 + table
				.columns
				.iter()
				.map(|c| if c.kind == Kind::Cube3Bounds { 7 } else { 1 })
				.sum::<usize>()
		);
	}
	assert!(Projection::new("public.untrusted").is_err());
	assert!(limits().valid());
	assert!(
		!Limits {
			field_bytes: 65537,
			..limits()
		}
		.valid()
	);
	assert!(
		!Limits {
			data_row_bytes: 1023,
			..limits()
		}
		.valid()
	);
	assert!(
		!Limits {
			key_bytes: 65537,
			..limits()
		}
		.valid()
	);
}

async fn begin(db: &mut PgConnection) -> anyhow::Result<Transaction<'_, Postgres>> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY;SET LOCAL search_path=pg_catalog,public;SET LOCAL row_security=off;SET LOCAL statement_timeout='5s';SET LOCAL lock_timeout='500ms'").execute(&mut *tx).await?;
	Ok(tx)
}
// Deliberately SQL-TYPE-ONLY: these are not business-valid/migrated databases.
// No audit or backup/capture acceptance may be inferred from these mirror rows.
async fn fixture(pg: &IsolatedPostgres) -> anyhow::Result<IsolatedDatabase> {
	let db = pg.create_database().await?;
	let mut conn = db.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse';CREATE EXTENSION cube WITH SCHEMA public;CREATE SCHEMA edda_galaxy;CREATE SCHEMA edda_galaxy_v1;CREATE SCHEMA edda_market;CREATE DOMAIN edda_galaxy_v1.world AS text;CREATE DOMAIN edda_galaxy_v1.game_id AS text;CREATE DOMAIN edda_market.instant AS text").execute(&mut conn).await?;
	let mut bytes = 0usize;
	for table in TABLES
		.iter()
		.filter(|t| t.persistence == Persistence::Durable)
	{
		let cols = table
			.columns
			.iter()
			.map(|c| {
				format!(
					"{} {}{}",
					c.name,
					c.kind.sql_type(),
					if c.nullable { "" } else { " NOT NULL" }
				)
			})
			.collect::<Vec<_>>()
			.join(",");
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"CREATE TABLE {}({cols},PRIMARY KEY({}))",
			table.relation(),
			table.key.join(",")
		)))
		.execute(&mut conn)
		.await?;
		let mut args = PgArguments::default();
		let mut n = 0;
		let mut expressions = Vec::new();
		let values = sample(table);
		for (c, v) in table.columns.iter().zip(values) {
			macro_rules! bind {
				($v:expr) => {{
					args.add($v)
						.map_err(|_| anyhow::anyhow!("owned fixture argument"))?;
					n += 1;
					format!("${n}::{}", c.kind.sql_type())
				}};
			}
			let e = match v {
				Cell::Null => "NULL".into(),
				Cell::Bool(v) => bind!(v),
				Cell::I16(v) => bind!(v),
				Cell::I32(v) => bind!(v),
				Cell::I64(v) => bind!(v),
				Cell::F64(v) => bind!(v),
				Cell::Text(v) => {
					bytes += v.len();
					bind!(v)
				}
				Cell::Bytes(v) => {
					bytes += v.len();
					bind!(v)
				}
				Cell::JsonbText(v) => {
					bytes += v.len();
					bind!(v)
				}
				Cell::TimestampMicros(-1) => {
					"'1999-12-31 23:59:59.999999+00'::pg_catalog.timestamptz".into()
				}
				Cell::TimestampMicros(_) => anyhow::bail!("unexpected owned timestamp"),
				Cell::Cube3Bounds { lower, upper } => {
					let v = lower.into_iter().chain(upper).collect::<Vec<_>>();
					args.add(v)
						.map_err(|_| anyhow::anyhow!("owned cube argument"))?;
					n += 1;
					format!(
						"public.cube((${n}::pg_catalog.float8[])[1:3],(${n}::pg_catalog.float8[])[4:6])"
					)
				}
			};
			expressions.push(e);
		}
		sqlx::query_with(
			sqlx::AssertSqlSafe(format!(
				"INSERT INTO {} VALUES({})",
				table.relation(),
				expressions.join(",")
			)),
			args,
		)
		.execute(&mut conn)
		.await?;
	}
	anyhow::ensure!(
		bytes + 70000 <= 2_097_152
			&& TABLES
				.iter()
				.filter(|t| t.persistence == Persistence::Durable)
				.count()
				<= 64,
		"owned fixture bound"
	);
	conn.close().await?;
	Ok(db)
}
#[tokio::test]
#[ignore = "owned SQL-type-only projection proof; <=64 rows/2MiB,256MiB/120s"]
async fn guarded_binary_rows_preserve_types_values_and_refuse_transfer() -> anyhow::Result<()> {
	tokio::time::timeout(Duration::from_secs(120),async {
		let mut pg=IsolatedPostgres::start().await?;let root=pg.root().to_path_buf();let(mut allocated,mut logical,mut samples)=(0u64,0u64,0u64);
		let result={let watch=async {loop {let a=pg.allocated_footprint_bytes()?;let l=pg.footprint_bytes()?;allocated=allocated.max(a);logical=logical.max(l);samples+=1;anyhow::ensure!(a<=268_435_456&&l<=268_435_456,"owned projection allocation bound");tokio::time::sleep(Duration::from_millis(20)).await;}};tokio::select!{r=proof(&pg)=>r,r=watch=>r}};
		let stopped=pg.stop().await;drop(pg);let cleanup=!root.exists();println!("{}",serde_json::json!({"proof":"guarded_typed_projection","allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"cap_bytes":268_435_456,"cleanup_confirmed":cleanup,"limits":"SQL-type-only; cooperative samples not quota/absolute peak; startup/synchronous pauses unsampled; no capture or physical authority"}));stopped?;anyhow::ensure!(cleanup&&samples>0,"owned projection cleanup/sampling");result
	}).await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn proof(pg: &IsolatedPostgres) -> anyhow::Result<()> {
	let database = fixture(pg).await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse'").execute(&mut db).await?;
	let mut tx = begin(&mut db).await?;
	// R52: all six cells have a nine-byte envelope, including three NULLs.
	// The transfer limit is deliberately roomy, so only frame admission decides.
	let deferred = Projection::new("edda_galaxy_v1.import_deferred").unwrap();
	let mut frozen = Framer::new(deferred.table(), bounds()).unwrap();
	frozen.push(&sample(deferred.table())).unwrap();
	let frozen_bytes = frozen.finish().unwrap().framed_bytes;
	anyhow::ensure!(frozen_bytes == 71, "R52 frozen sample changed");
	for cap in [48, 70, 71, 72] {
		let l = Limits {
			field_bytes: 16,
			framed_bytes: cap,
			key_bytes: 16,
			data_row_bytes: 1024,
		};
		let row = deferred
			.next(&mut tx, None, l)
			.await
			.map_err(anyhow::Error::msg)?
			.ok_or_else(|| anyhow::anyhow!("R52 sample missing"))?;
		let mut exact = Framer::new(
			deferred.table(),
			Bounds {
				rows: 1,
				row_bytes: cap,
				total_bytes: cap,
				key_bytes: 16,
			},
		)
		.unwrap();
		let should_fit = exact.push(&sample(deferred.table())).is_ok();
		anyhow::ensure!(
			row.try_get::<bool, _>(0)? == should_fit,
			"R52 projection and frozen Framer disagree on NULL admission"
		);
		anyhow::ensure!(row.try_get::<i64, _>(1)? == 71, "R52 NULL frame metadata");
		anyhow::ensure!(
			row.try_get::<i64, _>(3)? == 84,
			"R52 DataRow control changed"
		);
		if should_fit {
			let cells = deferred.decode(&row, l).map_err(anyhow::Error::msg)?;
			let mut decoded = Framer::new(deferred.table(), bounds()).unwrap();
			decoded
				.push(&cells[..deferred.table().columns.len()])
				.unwrap();
			anyhow::ensure!(
				decoded.finish().unwrap().framed_bytes == 71,
				"R52 decoded frame"
			);
		} else {
			anyhow::ensure!(
				deferred.decode(&row, l).is_err(),
				"R52 decoder admitted refusal"
			);
			for i in 4..row.len() {
				anyhow::ensure!(
					row.try_get_raw(i)?.is_null(),
					"R52 refused row exposed values"
				);
			}
		}
	}
	for table in TABLES
		.iter()
		.filter(|t| t.persistence == Persistence::Durable)
	{
		let plan = Projection::new(table.name).unwrap();
		let row = plan
			.next(&mut tx, None, limits())
			.await
			.map_err(anyhow::Error::msg)?
			.ok_or_else(|| anyhow::anyhow!("owned projection missing"))?;
		let cells = plan.decode(&row, limits()).map_err(anyhow::Error::msg)?;
		let mut actual = Framer::new(table, bounds()).unwrap();
		actual.push(&cells[..table.columns.len()]).unwrap();
		let mut expected = Framer::new(table, bounds()).unwrap();
		expected.push(&sample(table)).unwrap();
		let actual = actual.finish().unwrap();
		let expected = expected.finish().unwrap();
		assert_eq!(
			u64::try_from(row.try_get::<i64, _>(1)?).unwrap(),
			expected.framed_bytes
		);
		assert_eq!(actual, expected);
		let cursor = table
			.key
			.iter()
			.map(|name| cells[table.columns.iter().position(|c| c.name == *name).unwrap()])
			.collect::<Vec<_>>();
		assert!(
			plan.next(&mut tx, Some(&cursor), limits())
				.await
				.map_err(anyhow::Error::msg)?
				.is_none()
		);
	}
	tx.rollback().await?;
	// More than one row: native signed/bytea/bool and explicit C composite seeks.
	sqlx::raw_sql("INSERT INTO edda_galaxy.evidence SELECT x,observed_at,source,refs,received_at FROM edda_galaxy.evidence CROSS JOIN (VALUES('Z'),('a'),('é')) v(x);INSERT INTO edda_galaxy.migration SELECT x,checksum,shape FROM edda_galaxy.migration CROSS JOIN (VALUES(-2147483648),(-2),(0)) v(x);INSERT INTO edda_galaxy.entity SELECT w,k,i,data,provenance FROM edda_galaxy.entity CROSS JOIN (VALUES('a','a','a'),('a','a','b'),('a','b','a'),('é','a','a')) v(w,k,i);INSERT INTO edda_galaxy_v1.import_run SELECT x,binding,progress,last_ordinal,parser_eof,decompressor_eof,complete FROM edda_galaxy_v1.import_run CROSS JOIN (VALUES('\\x00'::bytea),('\\x0000'::bytea),('\\x01'::bytea),('\\xff'::bytea)) v(x);INSERT INTO edda_market.control SELECT false,budget_bytes,clock_high_water,head_count FROM edda_market.control;INSERT INTO edda_galaxy_v1.import_deferred SELECT binding_hash,x,address,raw_record_sha256,index_reason,detail_reason FROM edda_galaxy_v1.import_deferred CROSS JOIN (VALUES('-9223372036854775808'::int8),(0::int8),('9223372036854775807'::int8)) v(x);INSERT INTO edda_galaxy_v1.system_index SELECT w,address,name,x,y,z FROM edda_galaxy_v1.system_index CROSS JOIN (VALUES('live'),('legacy')) v(w)").execute(&mut db).await?;
	for (name, count) in [
		("edda_galaxy.evidence", 4),
		("edda_galaxy.migration", 4),
		("edda_galaxy.entity", 5),
		("edda_galaxy_v1.import_run", 5),
		("edda_market.control", 2),
		("edda_galaxy_v1.import_deferred", 4),
		("edda_galaxy_v1.system_index", 3),
	] {
		let p = Projection::new(name).unwrap();
		let mut tx = begin(&mut db).await?;
		let mut row = p
			.next(&mut tx, None, limits())
			.await
			.map_err(anyhow::Error::msg)?;
		let mut f = Framer::new(p.table(), bounds()).unwrap();
		let mut seen = 0;
		while let Some(r) = row {
			let cells = p.decode(&r, limits()).map_err(anyhow::Error::msg)?;
			f.push(&cells[..p.table().columns.len()]).unwrap();
			if name == "edda_galaxy.evidence" {
				assert!(matches!(cells[0],Cell::Text(v) if v==["Z","a","é","Δ"][seen]));
			}
			if name == "edda_galaxy.migration" {
				assert!(matches!(cells[0],Cell::I32(v) if v==[i32::MIN,-2,0,1][seen]));
			}
			if name == "edda_galaxy_v1.import_run" {
				assert!(
					matches!(cells[0],Cell::Bytes(v) if v==[&[0][..],&[0,0],&[0,255],&[1],&[255]][seen])
				);
			}
			if name == "edda_galaxy_v1.import_deferred" {
				assert!(matches!(cells[1],Cell::I64(v) if v==[i64::MIN,-1,0,i64::MAX][seen]));
			}
			if name == "edda_market.control" {
				assert!(matches!(cells[0],Cell::Bool(v) if v==(seen==1)));
			}
			if name == "edda_galaxy_v1.system_index" {
				assert!(matches!(cells[0],Cell::Text(v) if v==["legacy","live","unknown"][seen]));
				assert!(matches!(cells[1], Cell::Text("18446744073709551615")));
			}
			let cursor = p
				.table
				.key
				.iter()
				.map(|name| {
					cells[p
						.table
						.columns
						.iter()
						.position(|c| c.name == *name)
						.unwrap()]
				})
				.collect::<Vec<_>>();
			row = p
				.next(&mut tx, Some(&cursor), limits())
				.await
				.map_err(anyhow::Error::msg)?;
			seen += 1;
			anyhow::ensure!(seen <= 64, "owned iteration bound");
		}
		assert_eq!(seen, count);
		assert_eq!(f.finish().unwrap().rows, count as u64);
		tx.rollback().await?;
	}
	// Independent JSONB text spelling, SQL NULL versus JSON null, and float bits.
	sqlx::raw_sql("UPDATE edda_galaxy_v1.system_metadata SET population='null'::jsonb,extensions='{\"n\":1.2300,\"source-json-v1\":\"1.234567890123456789e-20\"}'::jsonb;UPDATE edda_galaxy_v1.system_index SET x='-0'::float8,y='1.0000000000000002'::float8").execute(&mut db).await?;
	{
		let mut tx = begin(&mut db).await?;
		let p = Projection::new("edda_galaxy_v1.system_metadata").unwrap();
		let row = p
			.next(&mut tx, None, limits())
			.await
			.map_err(anyhow::Error::msg)?
			.unwrap();
		let cells = p.decode(&row, limits()).map_err(anyhow::Error::msg)?;
		assert!(matches!(cells[2], Cell::Null));
		assert!(matches!(cells[4], Cell::JsonbText("null")));
		assert!(matches!(
			cells[7],
			Cell::JsonbText("{\"n\": 1.2300, \"source-json-v1\": \"1.234567890123456789e-20\"}")
		));
		let p = Projection::new("edda_galaxy_v1.system_index").unwrap();
		let row = p
			.next(&mut tx, None, limits())
			.await
			.map_err(anyhow::Error::msg)?
			.unwrap();
		let cells = p.decode(&row, limits()).map_err(anyhow::Error::msg)?;
		assert!(matches!(cells[3],Cell::F64(v) if v.to_bits()==(-0f64).to_bits()));
		assert!(
			matches!(cells[4],Cell::F64(v) if v.to_bits()==1.000_000_000_000_000_2_f64.to_bits())
		);
		tx.rollback().await?;
	}
	// Every SQL guard refuses with metadata only; all raw projections are NULL.
	sqlx::query("UPDATE edda_galaxy.system_record_chunk SET payload=$1")
		.bind(vec![0u8; 70000])
		.execute(&mut db)
		.await?;
	for (name, l) in [
		("edda_galaxy.baseline_chunk", limits()),
		(
			"edda_galaxy.evidence",
			Limits {
				field_bytes: 64,
				framed_bytes: 64,
				key_bytes: 64,
				..limits()
			},
		),
		(
			"edda_galaxy.evidence",
			Limits {
				key_bytes: 1,
				..limits()
			},
		),
		(
			"edda_galaxy.baseline_chunk",
			Limits {
				data_row_bytes: 1024,
				field_bytes: 65536,
				..limits()
			},
		),
	] {
		if l.data_row_bytes == 1024 {
			sqlx::query("UPDATE edda_galaxy.system_record_chunk SET payload=$1")
				.bind(vec![0u8; 2048])
				.execute(&mut db)
				.await?;
		}
		let mut tx = begin(&mut db).await?;
		let p = Projection::new(name).unwrap();
		let row = p
			.next(&mut tx, None, l)
			.await
			.map_err(anyhow::Error::msg)?
			.unwrap();
		assert!(!row.try_get::<bool, _>(0)?);
		for i in 4..row.len() {
			assert!(row.try_get_raw(i)?.is_null());
		}
		assert!(p.decode(&row, l).is_err());
		tx.rollback().await?;
	}
	// NULL must not bypass exact RowDescription type checking.
	{
		let mut p = Projection::new("edda_galaxy.entity").unwrap();
		p.sql = p.sql.replace(
			"CASE WHEN admitted THEN v0 END AS v0",
			"NULL::pg_catalog.varchar AS v0",
		);
		let mut tx = begin(&mut db).await?;
		let row = p
			.next(&mut tx, None, limits())
			.await
			.map_err(anyhow::Error::msg)?
			.unwrap();
		assert_eq!(
			p.decode(&row, limits()).err(),
			Some("projection result type refused")
		);
		tx.rollback().await?;
	}
	// A bounded cursor is validated before it is encoded or used by SQL.
	{
		let p = Projection::new("edda_galaxy_v1.import_run").unwrap();
		let mut tx = begin(&mut db).await?;
		assert_eq!(
			p.next(
				&mut tx,
				Some(&[Cell::Bytes(&[0, 255])]),
				Limits {
					key_bytes: 4,
					..limits()
				}
			)
			.await
			.err(),
			Some("projection cursor limit")
		);
		assert_eq!(
			p.next(&mut tx, Some(&[Cell::Text("wrong")]), limits())
				.await
				.err(),
			Some("projection cursor type refused")
		);
		let r = p
			.next(
				&mut tx,
				None,
				Limits {
					key_bytes: 2,
					..limits()
				},
			)
			.await
			.map_err(anyhow::Error::msg)?
			.unwrap();
		assert_eq!(r.try_get::<i64, _>(2)?, 4);
		assert!(!r.try_get::<bool, _>(0)?);
		tx.rollback().await?;
	}
	// PostgreSQL-precision finite ancient instant, without float epoch conversion.
	sqlx::raw_sql("UPDATE edda_galaxy.evidence SET observed_at='0001-01-01 00:00:00+00'")
		.execute(&mut db)
		.await?;
	{
		let mut tx = begin(&mut db).await?;
		let p = Projection::new("edda_galaxy.evidence").unwrap();
		let row = p
			.next(&mut tx, None, limits())
			.await
			.map_err(anyhow::Error::msg)?
			.unwrap();
		let cells = p.decode(&row, limits()).map_err(anyhow::Error::msg)?;
		assert!(matches!(
			cells[1],
			Cell::TimestampMicros(-63_082_281_600_000_000)
		));
		tx.rollback().await?;
	}
	// Infinity has eight wire bytes but is not admitted by the frozen codec.
	sqlx::raw_sql("UPDATE edda_galaxy.evidence SET observed_at='infinity'")
		.execute(&mut db)
		.await?;
	{
		let mut tx = begin(&mut db).await?;
		let p = Projection::new("edda_galaxy.evidence").unwrap();
		let row = p
			.next(&mut tx, None, limits())
			.await
			.map_err(anyhow::Error::msg)?
			.unwrap();
		assert_eq!(
			p.decode(&row, limits()).err(),
			Some("projection representation refused")
		);
		tx.rollback().await?;
	}
	db.close().await?;
	Ok(())
}
