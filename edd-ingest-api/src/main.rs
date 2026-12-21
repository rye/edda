#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_ingest_api::run().await
}
