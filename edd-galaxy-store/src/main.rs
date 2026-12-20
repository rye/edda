#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_galaxy_store::run_cli(std::env::args_os().collect()).await
}
