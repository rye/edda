//! Explicit online schema upgrade using `DATABASE_URL` or libpq PG* variables.
use anyhow::Result;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
#[tokio::main]
async fn main() -> Result<()> {
	let options = match std::env::var("DATABASE_URL") {
		Ok(url) => url.parse()?,
		Err(std::env::VarError::NotPresent) => PgConnectOptions::new(),
		Err(error) => return Err(error.into()),
	};
	let mut db = PgConnection::connect_with(&options).await?;
	edda_galaxy::migrate_online(&mut db).await?;
	println!("Online galaxy migrations verified");
	Ok(())
}
