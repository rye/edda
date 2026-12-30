//! Estimates the systems missing in the records of some boxels:
//! `boxel_estimates d 0 -40 0 160 40 160` for class d between two corners. It reads
//! the database at `DATABASE_URL` and writes nothing.
use anyhow::{Result, bail};
use edd_galaxy_search::{
	Bounds, DEFAULT_TIME,
	boxel_estimate::{EstimateSearch, estimate_missing},
};
use sqlx::{Connection, PgConnection};

#[tokio::main]
async fn main() -> Result<()> {
	let arguments: Vec<_> = std::env::args().skip(1).collect();
	let [class, corners @ ..] = &arguments[..] else {
		bail!("usage: boxel_estimates CLASS X Y Z X Y Z");
	};
	let corners: Vec<f64> = corners
		.iter()
		.map(|at| at.parse())
		.collect::<Result<_, _>>()?;
	let &[x0, y0, z0, x1, y1, z1] = &corners[..] else {
		bail!("give the low and the high corner as X Y Z X Y Z");
	};
	let request = EstimateSearch {
		bounds: Bounds {
			low_ly: [x0, y0, z0],
			high_ly: [x1, y1, z1],
		},
		size_class: class.parse()?,
	};
	let mut db = PgConnection::connect(&std::env::var("DATABASE_URL")?).await?;
	let answer = estimate_missing(&mut db, &request, DEFAULT_TIME).await?;
	println!("{}", serde_json::to_string_pretty(&answer)?);
	Ok(())
}
