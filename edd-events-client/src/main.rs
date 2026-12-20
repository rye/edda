#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_events_client::run_cli(std::env::args_os().collect()).await
}
