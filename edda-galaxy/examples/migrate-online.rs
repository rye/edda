//! Explicit online schema upgrade using `DATABASE_URL` or libpq PG* variables.
use anyhow::Result;
use sqlx::{Connection, PgConnection};
#[tokio::main]
async fn main() -> Result<()> {
	let options = match std::env::var("DATABASE_URL") {
		Ok(url) => edda_pg_session::connect_options(Some(&url))?,
		Err(std::env::VarError::NotPresent) => edda_pg_session::connect_options(None)?,
		Err(error) => return Err(error.into()),
	};
	let mut db = PgConnection::connect_with(&options).await?;
	edda_galaxy::migrate_online(&mut db).await?;
	println!("Online galaxy migrations verified");
	Ok(())
}
