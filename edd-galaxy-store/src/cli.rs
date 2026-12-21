//! Sets up and fills the `galaxy` schema. docs/design/GALAXY-STORAGE.md explains
//! it, and `DATABASE_URL` says which database it is in.
use crate::{
	DAYS_KEPT, Disk, Writer, Written, after_load, create_indexes, create_tables, dump_lines,
	fill_values, install, load, tables, thin_history,
};
use anyhow::{Context, Result, bail};
use edd_galaxy_model::{
	eddn::{self, Message},
	spansh,
};
use edd_pg_session::{connect_options, set_default_application_name};
use sqlx::{Connection, PgConnection};
use std::{io::BufReader, time::Instant};

const USAGE: &str = "\
usage: eddington galaxy-store <command>

  install                   create the schema with its indexes, ready to merge into
  load [workers] [every]    create the tables and fill them from a Spansh dump on
                            standard input; `every` 100 takes a hundredth of it
  finish                    build the indexes after a load, and value the bodies
  merge spansh|eddn         merge records or messages from standard input
  thin [days]               of days that are over for so long, 30 if left out, keep
                            one price and influence each
  values                    store the values of the bodies that were merged before
                            values were stored; goes on where it stopped
  size                      show the rows and bytes of each table

To undo everything: DROP SCHEMA galaxy CASCADE";

/// Records or messages that one merge takes.
const MERGE: usize = 1_000;
/// Bytes of the server's disk that a load leaves free.
const RESERVE: u64 = 50 << 30;

/// Runs the galaxy store command line.
/// `input` is the whole command line, including the program name.
///
/// # Errors
/// Returns an error if the selected command fails.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let arguments = input
		.into_iter()
		.skip(1)
		.map(|argument| {
			argument
				.into_string()
				.ok()
				.context("arguments must be UTF-8")
		})
		.collect::<Result<Vec<_>>>()?;
	let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
	if matches!(arguments[..], ["--help" | "-h" | "help", ..]) {
		println!("{USAGE}");
		return Ok(());
	}
	set_default_application_name("edd-galaxy-store");
	let url = std::env::var("DATABASE_URL").ok();
	if arguments.is_empty() {
		bail!("{USAGE}");
	}
	let options = connect_options(Some(url.as_deref().context("DATABASE_URL is not set")?))?;
	let mut db = PgConnection::connect_with(&options).await?;
	let start = Instant::now();
	match arguments[..] {
		["install"] => install(&mut db).await?,
		["load", ref rest @ ..] if rest.len() <= 2 => {
			let number = |at: usize, default| rest.get(at).map_or(Ok(default), |text| text.parse());
			let (workers, every) = (number(0, 4)?, number(1, 1)?);
			create_tables(&mut db).await?;
			let input = BufReader::with_capacity(1 << 20, std::io::stdin());
			let disk = Disk::find(&mut db, RESERVE).await?;
			let loaded = load(&options, input, workers, every, disk.as_ref()).await?;
			println!("{loaded:?}");
		}
		["finish"] => {
			if let Some(disk) = Disk::find(&mut db, RESERVE).await? {
				disk.check()?;
			}
			for setting in [
				"SET maintenance_work_mem = '1GB'",
				"SET max_parallel_maintenance_workers = 4",
			] {
				sqlx::raw_sql(setting).execute(&mut db).await?;
			}
			create_indexes(&mut db).await?;
			after_load(&mut db).await?;
			fill_values(&mut db).await?;
			for table in tables() {
				sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
					"VACUUM (FREEZE, ANALYZE) galaxy.{table}"
				)))
				.execute(&mut db)
				.await?;
			}
		}
		["merge", "spansh"] => {
			merge(Writer::new(db).await?, |line| {
				Ok(Message::Systems(vec![spansh::read(line)?]))
			})
			.await?;
		}
		["merge", "eddn"] => merge(Writer::new(db).await?, eddn::read).await?,
		["thin", ref rest @ ..] if rest.len() <= 1 => {
			let days = rest.first().map_or(Ok(DAYS_KEPT), |text| text.parse())?;
			println!("{} rows deleted", thin_history(&mut db, days).await?);
		}
		["values"] => fill_values(&mut db).await?,
		["size"] => size(&mut db).await?,
		_ => bail!("{USAGE}"),
	}
	eprintln!("{:.1} s", start.elapsed().as_secs_f64());
	Ok(())
}

async fn merge(mut writer: Writer, read: impl Fn(&[u8]) -> Result<Message>) -> Result<()> {
	let mut input = BufReader::with_capacity(1 << 20, std::io::stdin());
	let mut written = Written::default();
	loop {
		let lines = dump_lines(&mut input, MERGE)?;
		if lines.is_empty() {
			println!("{written:?}");
			return Ok(());
		}
		written += writer.lines(&lines, &read).await?;
	}
}

async fn size(db: &mut PgConnection) -> Result<()> {
	let tables: Vec<(String, i64, i64, i64)> = sqlx::query_as(
		"SELECT relname::text, greatest(reltuples, 0)::bigint, pg_table_size(oid), pg_indexes_size(oid)
		FROM pg_class WHERE relnamespace = 'galaxy'::regnamespace AND relkind = 'r'
		ORDER BY pg_total_relation_size(oid) DESC",
	)
	.fetch_all(db)
	.await?;
	println!(
		"{:<22}{:>14}{:>18}{:>18}",
		"table", "rows", "data bytes", "index bytes"
	);
	for (table, rows, data, indexes) in tables {
		println!("{table:<22}{rows:>14}{data:>18}{indexes:>18}");
	}
	Ok(())
}
