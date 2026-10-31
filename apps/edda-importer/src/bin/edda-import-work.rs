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
    resources: edda_importer::acquisition::ResourceOptions,
    #[command(subcommand)]
    command: edda_ingestion::operator::Command,
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        !["postgres", "template0", "template1"].contains(&args.database.as_str()),
        "use a dedicated Edda database"
    );
    let measured_registration = matches!(
        &args.command,
        edda_ingestion::operator::Command::Register { .. }
    ) && !args.resources.allow_unmeasured_resources_for_development;
    let mut db = if measured_registration {
        edda_importer::acquisition::connect(&args.database).await?
    } else {
        PgConnection::connect_with(
            &PgConnectOptions::new()
                .database(&args.database)
                .application_name("edda-import-work")
                .options([("search_path", "pg_catalog,public")]),
        )
        .await?
    };
    if matches!(
        &args.command,
        edda_ingestion::operator::Command::Work { .. }
    ) {
        if !args.allow_operator_credentials_for_development {
            edda_runtime::verify_importer_service(&mut db).await?;
        }
        eprintln!(
            "import_worker development={}",
            args.allow_operator_credentials_for_development
        );
    }
    let result = match args.command {
        edda_ingestion::operator::Command::Register { extract_dir }
            if !args.resources.allow_unmeasured_resources_for_development =>
        {
            edda_ingestion::require_measured_source(&mut db, &extract_dir).await?;
            let guard =
                edda_importer::acquisition::begin(&mut db, &args.resources, &extract_dir).await?;
            edda_ingestion::validate_acquisition(&mut db, &guard).await?;
            let source =
                edda_ingestion::PreparedSource::inspect_with_check(guard.source_target(), || {
                    guard.check_live()
                })?;
            edda_ingestion::validate_acquisition(&mut db, &guard).await?;
            let result =
                edda_ingestion::register_prepared_source_guarded(&mut db, &source, &guard).await?;
            edda_ingestion::finish_acquisition(&mut db, guard).await?;
            result
        }
        command => edda_ingestion::operator::execute(&mut db, command).await?,
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
