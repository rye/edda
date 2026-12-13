#[tokio::main]
async fn main() -> anyhow::Result<std::process::ExitCode> {
	edda_galaxy_sync::run_cli().await
}
