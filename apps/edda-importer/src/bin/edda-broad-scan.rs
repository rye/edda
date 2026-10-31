#[tokio::main]
async fn main() -> anyhow::Result<()> {
    edda_importer::broad::run_cli().await
}
