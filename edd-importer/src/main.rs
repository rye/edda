#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_importer::run_cli().await
}
