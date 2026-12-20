#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_cache_controller::run_cli(std::env::args_os().collect()).await
}
