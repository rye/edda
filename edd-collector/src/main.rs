#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_collector::run_cli(std::env::args_os().collect()).await
}
