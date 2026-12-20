#[tokio::main]
async fn main() -> anyhow::Result<std::process::ExitCode> {
	edd_galaxy_sync::run_cli().await
}
