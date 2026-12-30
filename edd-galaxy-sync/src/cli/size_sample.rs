use crate::parser;
use anyhow::Result;
use serde_json::json;
use std::{fs::File, io::BufReader, path::PathBuf};

#[derive(clap::Args)]
pub(crate) struct Args {
	/// Uncompressed file with one system record of a dump on each line.
	#[arg(long)]
	input: PathBuf,
	/// Longest record to accept, in bytes, up to 256 MiB.
	#[arg(long, default_value_t = 16_777_216)]
	max_record_bytes: usize,
}

pub(super) fn run(args: &Args) -> Result<()> {
	parser::check_record_bound(args.max_record_bytes)?;
	let mut systems = 0u64;
	let mut bodies = 0u64;
	let mut stations = 0u64;
	let mut largest = 0usize;
	let bytes = args.input.metadata()?.len();
	parser::lines(
		&mut BufReader::new(File::open(&args.input)?),
		args.max_record_bytes,
		|_, v| {
			systems += 1;
			bodies += v["bodies"].as_array().map_or(0, |a| a.len() as u64);
			stations += v["stations"].as_array().map_or(0, |a| a.len() as u64);
			largest = largest.max(serde_json::to_vec(&v)?.len());
			Ok(())
		},
	)?;
	println!(
		"{}",
		json!({"systems":systems,"bodies":bodies,"stations":stations,"raw_bytes":bytes,"largest_record_bytes":largest,"database_expansion":"not inferred: measure a representative isolated import including indexes/WAL"})
	);
	Ok(())
}
