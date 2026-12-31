use crate::{
	artifact_kind::ArtifactKind,
	download::{self, Artifact},
	encoding::Encoding,
};
use anyhow::{Result, ensure};
use edd_eddn::storage::atomic;
use std::path::PathBuf;

#[derive(clap::Args)]
pub(crate) struct Args {
	/// Address of the file. It has to begin with https.
	#[arg(long)]
	url: String,
	/// What the file holds.
	#[arg(long)]
	kind: ArtifactKind,
	/// How the file is compressed.
	#[arg(long, default_value = "gzip")]
	encoding: Encoding,
	/// Start of the time that the file covers, such as 2026-01-02T00:00:00Z. For a day,
	/// week or month dump, it is computed from the end instead.
	#[arg(long)]
	coverage_start: chrono::DateTime<chrono::Utc>,
	/// End of the time that the file covers, such as 2026-01-03T00:00:00Z. For a dump, the
	/// server's time of the last change is used instead.
	#[arg(long)]
	coverage_end: chrono::DateTime<chrono::Utc>,
	/// Where to write the manifest. The file must not exist yet.
	#[arg(long)]
	output: PathBuf,
}

/// Asks the server, then writes the manifest and prints it.
pub(super) async fn run(args: Args) -> Result<()> {
	ensure!(
		!args.output.exists(),
		"{} already exists; choose another --output",
		args.output.display()
	);
	// The server's answer replaces the size and the version.
	let manifest = download::discover(Artifact {
		url: args.url,
		kind: args.kind,
		encoding: args.encoding,
		coverage_start: args.coverage_start,
		coverage_end: args.coverage_end,
		bytes: 1,
		etag: "\"probe\"".into(),
		sha256: None,
	})
	.await?;
	atomic(&args.output, &manifest)?;
	println!("{}", serde_json::to_string_pretty(&manifest)?);
	Ok(())
}
