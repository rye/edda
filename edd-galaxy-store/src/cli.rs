//! Sets up and fills the `galaxy` schema. docs/design/GALAXY-STORAGE.md explains
//! it, and `DATABASE_URL` says which database it is in.
use crate::{
	DAYS_KEPT, Disk, LoadOptions, Writer, Written, create_tables, dump_lines, fill_values,
	finish::{APPLICATION, finish},
	install, load, thin_history,
};
use anyhow::{Context, Result, bail, ensure};
use edd_galaxy_model::{
	eddn::{self, Message},
	spansh,
};
use edd_pg_session::{connect_options, set_default_application_name};
use sqlx::{Connection, PgConnection};
use std::{io::BufReader, path::PathBuf, time::Instant};

const USAGE: &str = "\
usage: eddington galaxy-store <command>

Single steps on the tables of the galaxy. The environment variable DATABASE_URL says
which database they are in, and its login has to own them.

  install                   create the schema with its indexes, ready to merge into
  load [workers] [every]    create the tables and fill them from a Spansh dump on
                            standard input. `workers` is how many connections write
                            at the same time, 4 if left out. `every` 100 takes only a
                            hundredth of the dump, as a sample
  finish [--expect-batches N] [--database-volume PATH]
                            build the indexes after a load, and value the bodies.
                            With N, the sum of `skipped` and `batches` that the load
                            printed, it first checks that the load is complete, uses
                            little memory, and checks the result. PATH is on the disk
                            of the server; without it the login must be allowed to
                            read data_directory. Run it again if it is interrupted
  merge spansh|eddn         merge records of a Spansh dump or EDDN messages from
                            standard input, one on each line
  thin [days]               delete old history: of each day that ended more than so
                            many days ago, 30 if left out, only the last change of
                            each price and influence stays
  values                    store the values of the bodies that were merged before
                            values were stored; goes on where it stopped
  size                      show the rows and bytes of each table

To undo everything: DROP SCHEMA galaxy CASCADE";

/// Records or messages that one merge takes.
const MERGE: usize = 1_000;
/// Bytes of the server's disk that a load leaves free.
const RESERVE: u64 = 50 << 30;

/// Runs one command of the galaxy store: `install`, `load`, `finish`, `merge`, `thin`,
/// `values` or `size`.
///
/// `--help` prints what each does. `input` is the whole command line, including the program
/// name. The environment variable `DATABASE_URL` says which database to use.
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
	set_default_application_name(APPLICATION);
	let url = std::env::var("DATABASE_URL").ok();
	if arguments.is_empty() {
		bail!("{USAGE}");
	}
	let finishing = match arguments[..] {
		["finish", ref rest @ ..] => Finish::read(rest)?,
		_ => Finish::default(),
	};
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
			let how = LoadOptions {
				workers,
				every,
				disk: disk.as_ref(),
			};
			let loaded = load(&options, input, how).await?;
			println!("{loaded:?}");
			if every <= 1 && loaded.rejected == 0 {
				eprintln!(
					"Go on with this, if no run of this load rejected a record or had an input that \
					failed, such as a gzip that did not exit with 0:\n  \
					eddington galaxy-store finish --expect-batches {}\n\
					If one did, records can be missing that another run does not add. Drop the \
					schema and load the dump again; ops/galaxy-import/README.md explains it.",
					loaded.skipped + loaded.batches
				);
			}
		}
		["finish", ..] => {
			let disk = finishing.disk(&mut db).await?;
			finish(&mut db, finishing.batches, disk.as_ref()).await?;
			println!("The galaxy store is ready.");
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
	eprintln!("Done after {:.1} seconds", start.elapsed().as_secs_f64());
	Ok(())
}

/// What follows `finish` on the command line.
#[derive(Debug, Default, PartialEq, Eq)]
struct Finish {
	batches: Option<i64>,
	volume: Option<PathBuf>,
}

impl Finish {
	fn read(arguments: &[&str]) -> Result<Self> {
		let mut read = Self::default();
		for option in arguments.chunks(2) {
			match *option {
				["--expect-batches", number] if read.batches.is_none() => {
					let number = number.parse().ok().filter(|&number| number > 0);
					read.batches = Some(number.context("--expect-batches takes a number above 0")?);
				}
				["--database-volume", path] if read.volume.is_none() => {
					let path = PathBuf::from(path);
					ensure!(
						path.exists(),
						"--database-volume: {} does not exist on this machine",
						path.display()
					);
					read.volume = Some(path);
				}
				_ => bail!("cannot read `finish {}`\n\n{USAGE}", arguments.join(" ")),
			}
		}
		Ok(read)
	}

	async fn disk(&self, db: &mut PgConnection) -> Result<Option<Disk>> {
		if let Some(path) = &self.volume {
			return Ok(Some(Disk::new(path.clone(), RESERVE)));
		}
		let disk = Disk::find(db, RESERVE).await.context(
			"cannot find the disk of the server; give a path on it with --database-volume",
		)?;
		if disk.is_none() {
			ensure!(
				self.batches.is_none(),
				"this machine does not have the data_directory of the server, so its free space \
				cannot be checked; give a path on its disk with --database-volume"
			);
			eprintln!("The server is on another machine, so its free space is not checked.");
		}
		Ok(disk)
	}
}

async fn merge(mut writer: Writer, read: impl Fn(&[u8]) -> Result<Message>) -> Result<()> {
	let mut input = BufReader::with_capacity(1 << 20, std::io::stdin());
	let mut written = Written::default();
	loop {
		let lines = dump_lines(&mut input, MERGE)?;
		if lines.is_empty() {
			print_merged(&written);
			return Ok(());
		}
		written += writer.lines(&lines, &read).await?;
	}
}

fn print_merged(written: &Written) {
	for (what, number) in [
		("reports merged", written.reports),
		(
			"messages held until their system or station is stored",
			written.held,
		),
		(
			"messages held before, whose system or station is stored now",
			written.released,
		),
		(
			"held messages deleted, because they were too old or too many",
			written.expired,
		),
		(
			"messages lost, because their system or station is not stored",
			written.unplaced,
		),
		(
			"messages left out, because they name the wrong system",
			written.misplaced,
		),
		(
			"records or messages that could not be read or stored",
			written.rejected,
		),
		("messages of a kind that is not known", written.unknown),
	] {
		println!("{number:>12}  {what}");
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

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn finish_takes_its_options_in_any_order() {
		let here = std::env::temp_dir();
		let path = here.to_str().unwrap();
		let both = Finish {
			batches: Some(37_000),
			volume: Some(here.clone()),
		};
		let read = |arguments: &[&str]| Finish::read(arguments);
		assert_eq!(read(&[]).unwrap(), Finish::default());
		let options = ["--expect-batches", "37000", "--database-volume", path];
		assert_eq!(read(&options).unwrap(), both);
		let options = ["--database-volume", path, "--expect-batches", "37000"];
		assert_eq!(read(&options).unwrap(), both);
	}

	#[test]
	fn finish_refuses_what_it_cannot_read() {
		for arguments in [
			&["--expect-batches"][..],
			&["--expect-batches", "0"],
			&["--expect-batches", "-3"],
			&["--expect-batches", "many"],
			&["--expect-batches", "3", "--expect-batches", "4"],
			&["--database-volume"],
			&["--database-volume", "/no/such/eddington/volume"],
			&["3"],
			&["--batches", "3"],
		] {
			assert!(Finish::read(arguments).is_err(), "{arguments:?}");
		}
	}
}
