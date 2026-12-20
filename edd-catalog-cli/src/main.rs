fn main() -> anyhow::Result<()> {
	edd_catalog_cli::run_cli(std::env::args_os().collect())
}
