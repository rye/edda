use crate::{
	download::{self, Artifact},
	guard::ResourceGuard,
	import::{ImportMode, import_with_shutdown},
	interrupt::import_signals,
	scope,
	spansh_chain::{self, MonthMode},
};
use anyhow::Result;
use edd_eddn::storage::{atomic, load};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub(crate) struct Args {
	/// JSON file with a list of manifests. The size and version of each dump are asked for
	/// again.
	#[arg(long)]
	manifests: PathBuf,
	/// Free bytes that a download leaves on the volume of the root.
	#[arg(long, default_value_t = 10_737_418_240)]
	reserve_bytes: u64,
	/// Longest record to accept, in bytes, up to 256 MiB. One record is one system.
	#[arg(long, default_value_t = 16_777_216)]
	max_record_bytes: usize,
}

pub(super) async fn run(
	args: &Args,
	root: &Path,
	database_url: Option<&str>,
	guard: &ResourceGuard,
) -> Result<()> {
	let _guard = crate::work_lock::take(root, "reconcile.lock")?;
	let templates: Vec<Artifact> = load(&args.manifests)?;
	let mut list = Vec::new();
	for a in templates {
		let a = download::discover(a).await?;
		atomic(
			&root
				.join("artifacts")
				.join(format!("{}.discovered.json", a.id())),
			&a,
		)?;
		list.push(a);
	}
	let scope = scope::Scope::load(root)?;
	let state = spansh_chain::State::load(root, &scope.intake())?;
	if let Some(a) = spansh_chain::select(&list, &state.generations, false, MonthMode::Normal)? {
		let shutdown = import_signals()?;
		tokio::pin!(shutdown);
		download::fetch(root, a, args.reserve_bytes, false, &mut shutdown).await?;
		import_with_shutdown(
			root,
			database_url,
			a,
			args.max_record_bytes,
			guard,
			ImportMode::Local {
				month_mode: MonthMode::Normal,
			},
			&mut shutdown,
		)
		.await?;
	} else {
		println!("Nothing to import: no dump in the list is newer than what is already imported");
	}
	Ok(())
}
