fn main() -> anyhow::Result<()> {
	edd_galaxy_model::survey::run_cli(std::env::args_os().collect())
}
