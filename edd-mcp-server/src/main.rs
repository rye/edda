#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_mcp_server::run().await
}
