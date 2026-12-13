//! Read-only artifact measurement. No importer, database, adoption or checkpoint.
#[allow(dead_code)]
#[path = "../parser.rs"]
mod parser;
#[path = "../preflight.rs"]
mod preflight;
use clap::Parser;
fn main() -> anyhow::Result<()> {
	preflight::run(&preflight::Args::parse())
}
