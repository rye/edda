#[tokio::main]
async fn main() -> anyhow::Result<()> {
    edda_ingest_api::run().await
}
