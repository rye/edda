#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_ingest_api::run_admin(std::env::args_os().collect()).await
}
