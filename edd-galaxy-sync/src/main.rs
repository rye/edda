#[tokio::main]
async fn main() -> anyhow::Result<std::process::ExitCode> {
	edd_galaxy_sync::run_cli(std::env::args_os().collect()).await
}
