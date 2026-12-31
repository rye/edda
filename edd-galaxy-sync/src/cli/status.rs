use crate::{
	database::{self, schema},
	gaps,
	month_pin::{BOOTSTRAP_PIN, REBOOTSTRAP_PIN, maintenance_coverage_status},
	scope, spansh_chain, status,
};
use anyhow::Result;
use serde_json::json;
use std::path::Path;

#[derive(clap::Args)]
pub(crate) struct Args {
	/// Print only which times the imported Spansh dumps cover.
	#[arg(long)]
	spansh_coverage: bool,
}

pub(super) async fn run(args: &Args, root: &Path, database_url: Option<&str>) -> Result<()> {
	if args.spansh_coverage {
		let scope = scope::Scope::load(root)?;
		println!("{}", maintenance_coverage_status(root, &scope.intake())?);
		return Ok(());
	}
	status::print_local(root)?;
	if (spansh_chain::State::exists(root)?
		|| root.join(BOOTSTRAP_PIN).try_exists()?
		|| root.join(REBOOTSTRAP_PIN).try_exists()?)
		&& let Some(scope) = scope::Scope::load_optional(root)?
	{
		let coverage = maintenance_coverage_status(root, &scope.intake())?;
		println!("{}", json!({"spansh_coverage":coverage}));
	}
	let mut connection = if database_url.is_some() {
		Some(database::connect(database_url).await?)
	} else {
		None
	};
	if let Some(report) = gaps::status(root, connection.as_mut()).await? {
		println!("{report}");
	}
	if let Some(connection) = connection.as_mut() {
		println!("{}", schema::status(connection).await?);
	}
	Ok(())
}
