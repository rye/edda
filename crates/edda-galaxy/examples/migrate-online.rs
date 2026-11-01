//! Explicit online schema upgrade. Connection defaults use libpq PG* variables.
use anyhow::Result;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
#[tokio::main]
async fn main() -> Result<()> {
	let mut db = PgConnection::connect_with(&PgConnectOptions::new()).await?;
	edda_galaxy::migrate_online(&mut db).await?;
	println!("Galaxy migration 0038 verified");
	Ok(())
}
