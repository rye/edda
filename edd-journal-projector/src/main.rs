#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_journal_projector::run_cli(std::env::args_os().collect()).await
}
