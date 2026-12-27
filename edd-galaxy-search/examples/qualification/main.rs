//! Measures which searches near a point are quick, for `qualify`. See
//! `docs/SEARCH-QUALIFICATION.md`.
//!
//! - `qualification fixture [BOOK]` measures a made-up galaxy in a PostgreSQL server of
//!   its own and prints the report.
//! - `qualification measure PLAN CRITERIA BOOK` measures the isolated copy at
//!   `EDD_QUALIFICATION_COPY_URL`, adds the run to the book, and prints the report.
//! - `qualification decide BOOK CRITERIA DEPLOYMENT KIND REQUEST` decides about one
//!   request for the database at `DATABASE_URL`, without running it.
use anyhow::{Context, Result, bail};
use chrono::Utc;
use edd_galaxy_search::{
	DEFAULT_TIME,
	qualify::{Book, Criteria, Data, Environment, Present, classify},
};
use serde::de::DeserializeOwned;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::{fs, path::Path};

#[cfg(unix)]
mod fixture;
mod report;
mod run;

/// Samples of each phase with the made-up galaxy. 95 % sure of 95 % needs 59 without a
/// miss, or 93 with one.
#[cfg(unix)]
const SAMPLES: usize = 100;

#[tokio::main]
async fn main() -> Result<()> {
	let arguments: Vec<_> = std::env::args().skip(1).collect();
	let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
	match arguments[..] {
		#[cfg(unix)]
		["fixture", ref book @ ..] if book.len() < 2 => {
			let criteria: Criteria = serde_json::from_str(include_str!("criteria.json"))?;
			let fixture = fixture::Fixture::new().await?;
			let plan = fixture::plan(SAMPLES)?;
			let options = fixture.database.options();
			let data = Data::Synthetic;
			let run = run::measure(&plan, &criteria, options, data, DEFAULT_TIME).await?;
			let environment = run.environment.clone();
			let known = Book {
				runs: vec![run],
				..Book::default()
			};
			print(&known, &criteria, &environment)?;
			if let [path] = book {
				fs::write(path, serde_json::to_vec(&known)?)?;
			}
		}
		["measure", plan, criteria, path] => {
			let (plan, criteria): (run::Plan, Criteria) = (read(plan)?, read(criteria)?);
			let mut book = if Path::new(path).exists() {
				read(path)?
			} else {
				Book::default()
			};
			let data = Data::GalaxyCopy;
			// Never inherit a live application's DATABASE_URL for a buffer-evicting benchmark.
			let copy = options("EDD_QUALIFICATION_COPY_URL")?;
			let run = run::measure(&plan, &criteria, copy, data, DEFAULT_TIME).await?;
			let environment = run.environment.clone();
			book.runs.push(run);
			// A run can take hours, so nothing may lose the older ones.
			let new = format!("{path}.new");
			fs::write(&new, serde_json::to_vec(&book)?)?;
			fs::rename(new, path)?;
			print(&book, &criteria, &environment)?;
		}
		["decide", book, criteria, deployment, kind, request] => {
			let (book, criteria): (Book, Criteria) = (read(book)?, read(criteria)?);
			let mut db =
				PgConnection::connect_with(&run::as_reader(options("DATABASE_URL")?)).await?;
			let environment = Environment::read(&mut db, deployment).await?;
			let present = Present {
				at: Utc::now(),
				environment: Some(&environment),
			};
			let decision = classify(kind, request.as_bytes(), &book, &criteria, present);
			println!("{}", serde_json::to_string_pretty(&decision)?);
		}
		_ => bail!(
			"usage: qualification fixture [BOOK] | measure PLAN CRITERIA BOOK | \
			decide BOOK CRITERIA DEPLOYMENT KIND REQUEST"
		),
	}
	Ok(())
}

fn print(book: &Book, criteria: &Criteria, environment: &Environment) -> Result<()> {
	let present = Present {
		at: environment.read_at,
		environment: Some(environment),
	};
	print!("{}", report::write(book, criteria, present)?);
	Ok(())
}

fn options(name: &str) -> Result<PgConnectOptions> {
	Ok(std::env::var(name)
		.with_context(|| format!("{name} is not set"))?
		.parse()?)
}

fn read<T: DeserializeOwned>(path: &str) -> Result<T> {
	let text = fs::read(path).with_context(|| format!("cannot read {path}"))?;
	serde_json::from_slice(&text).with_context(|| format!("{path} is not valid"))
}
