//! Durable import work queue command line.
use anyhow::{Result, ensure};
use clap::Parser;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};

#[derive(Parser)]
#[command(about = "Bounded durable public ingestion with restricted worker credentials")]
struct Args {
	#[arg(long, default_value = "edda-dev")]
	database: String,
	/// Explicit isolated-development bypass; worker defaults to a verified importer login.
	#[arg(long)]
	allow_operator_credentials_for_development: bool,
	#[command(flatten)]
	resources: crate::acquisition::ResourceOptions,
	#[command(subcommand)]
	command: edd_ingestion::operator::Command,
}

/// Runs the durable import work command line.
/// `input` is the whole command line, including the program name.
///
/// # Errors
/// Returns an error if the selected command fails.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	ensure!(
		!["postgres", "template0", "template1"].contains(&args.database.as_str()),
		"use a dedicated Eddington database"
	);
	let measured_registration = matches!(
		&args.command,
		edd_ingestion::operator::Command::Register { .. }
	) && !args.resources.allow_unmeasured_resources_for_development;
	let mut db = if measured_registration {
		crate::acquisition::connect(&args.database).await?
	} else {
		PgConnection::connect_with(
			&PgConnectOptions::new()
				.database(&args.database)
				.application_name("edd-import-work")
				.options([("search_path", "pg_catalog,public")]),
		)
		.await?
	};
	if matches!(&args.command, edd_ingestion::operator::Command::Work { .. }) {
		if !args.allow_operator_credentials_for_development {
			edd_runtime::verify_importer_service(&mut db).await?;
		}
		eprintln!(
			"import_worker development={}",
			args.allow_operator_credentials_for_development
		);
	}
	let result = match args.command {
		edd_ingestion::operator::Command::Register { extract_dir }
			if !args.resources.allow_unmeasured_resources_for_development =>
		{
			edd_ingestion::require_measured_source(&mut db, &extract_dir).await?;
			let guard = crate::acquisition::begin(&mut db, &args.resources, &extract_dir).await?;
			edd_ingestion::validate_acquisition(&mut db, &guard).await?;
			let source = edd_prepared_source::PreparedSource::inspect_with_check(
				guard.source_target(),
				|| guard.check_live(),
			)?;
			edd_ingestion::validate_acquisition(&mut db, &guard).await?;
			let result =
				edd_ingestion::register_prepared_source_guarded(&mut db, &source, &guard).await?;
			edd_ingestion::finish_acquisition(&mut db, guard).await?;
			serde_json::to_value(result)?
		}
		command => edd_ingestion::operator::execute(&mut db, command).await?,
	};
	println!("{}", serde_json::to_string_pretty(&result)?);
	Ok(())
}
