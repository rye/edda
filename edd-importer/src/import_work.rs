//! The command `eddington import-work`: the queue of jobs that merge extracts into the
//! material catalog.
//!
//! A person uses it in this order, and `eddington import-work --help` has all commands:
//!
//! 1. `register` makes an extract known. It needs a resource policy and a recent
//!    measurement, and checks that there is room, unless a flag for development turns that
//!    off: see [`acquisition`](crate::acquisition).
//! 2. `enqueue` asks for systems. This can also come before step 1.
//! 3. `work` runs the jobs. It is the worker, and needs a database login with the rights of
//!    an importer and no more, except with a flag for development.
//!
//! [`edd_ingestion`] does the work and explains the terms. Its commands do the same without
//! these checks.
use anyhow::{Result, ensure};
use clap::Parser;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};

#[derive(Parser)]
#[command(about = "Manage the jobs that merge extracts into the material catalog, and run them")]
struct Args {
	/// Database of the catalog and the queue.
	#[arg(long, default_value = "edda-dev")]
	database: String,
	/// Let work run with an operator's login, for development. Otherwise it needs the
	/// restricted importer login.
	#[arg(long)]
	allow_operator_credentials_for_development: bool,
	#[command(flatten)]
	resources: crate::acquisition::ResourceOptions,
	#[command(subcommand)]
	command: edd_ingestion::operator::Command,
}

/// Runs `eddington import-work`, and prints the report of the command.
///
/// The commands are those of [`edd_ingestion::operator`], with two differences. `register`
/// accepts only an extract below the source root of the resource policy, and reserves room
/// while it checks the files. `work` runs only with a restricted login, which `edd-runtime`
/// sets up. Both have a flag that turns this off for development.
///
/// `input` is the whole command line, with the name of the program first.
///
/// # Errors
///
/// Returns an error if the connection, one of these checks or the command fails.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	ensure!(
		!["postgres", "template0", "template1"].contains(&args.database.as_str()),
		"the database must be Eddington's own, not postgres, template0 or template1"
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
		if args.allow_operator_credentials_for_development {
			eprintln!(
				"warning: the import worker starts without a check of its database login, because of --allow-operator-credentials-for-development"
			);
		} else {
			edd_runtime::verify_importer_service(&mut db).await?;
			eprintln!("The import worker starts. Its database login has only the rights it needs.");
		}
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
