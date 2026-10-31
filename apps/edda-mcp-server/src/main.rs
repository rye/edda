#[tokio::main]
async fn main() -> anyhow::Result<()> {
    edda_mcp_server::run().await
}
