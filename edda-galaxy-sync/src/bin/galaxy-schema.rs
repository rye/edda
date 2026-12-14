//! Explicit operator-only registration/audit. Connecting never activates V1.
use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use sqlx::{Connection, PgConnection};

#[derive(Parser)]
#[command(
	about = "Register or audit additive tiered galaxy schemas; no data conversion or activation"
)]
struct Cli {
	#[arg(long, env = "DATABASE_URL", hide_env_values = true)]
	database_url: String,
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
	/// Add dedicated source-writer grants to an existing isolated role (PG15+).
	GrantImportWriter {
		#[arg(long)]
		role: String,
	},
	/// Audit a dedicated source-writer role without changing privileges.
	AuditImportWriter {
		#[arg(long)]
		role: String,
	},
	/// Transactional schema registration only. Requires the database owner.
	Install,
	/// Read-only checksum/shape/support audit. Does not repair drift.
	Audit,
	/// Add narrow grants to an existing restricted role; startup audits remain required.
	GrantQueryReader {
		#[arg(long)]
		role: String,
	},
}
#[tokio::main]
async fn main() -> Result<()> {
	let cli = Cli::parse();
	edda_pg_session::set_default_application_name("edda-galaxy-schema");
	let mut db =
		PgConnection::connect_with(&edda_pg_session::connect_options(Some(&cli.database_url))?)
			.await?;
	let database: String = sqlx::query_scalar("SELECT current_database()")
		.fetch_one(&mut db)
		.await?;
	ensure!(
		!matches!(database.as_str(), "postgres" | "template0" | "template1"),
		"refusing a PostgreSQL maintenance/template database"
	);
	let mut granted = false;
	let operation = match cli.command {
		Command::GrantImportWriter { role } => {
			edda_galaxy::tiered::grant_import_writer(&mut db, &role).await?;
			granted = true;
			"grant-import-writer"
		}
		Command::AuditImportWriter { role } => {
			edda_galaxy::tiered::audit_tiered(&mut db).await?;
			edda_galaxy::tiered::audit_import_writer(&mut db, &role).await?;
			"audit-import-writer"
		}
		Command::Install => {
			edda_galaxy::tiered::migrate_tiered(&mut db).await?;
			"install"
		}
		Command::Audit => {
			edda_galaxy::tiered::audit_tiered(&mut db).await?;
			"audit"
		}
		Command::GrantQueryReader { role } => {
			edda_galaxy::tiered::audit_tiered(&mut db).await?;
			edda_galaxy::tiered::grant_query_reader(&mut db, &role).await?;
			granted = true;
			"grant-query-reader"
		}
	};
	db.close().await?;
	println!(
		"{}",
		serde_json::json!({"operation":operation,"database":database,"success":true,"data_conversion":false,"application_activation":false,"grants_provisioned":granted})
	);
	Ok(())
}
