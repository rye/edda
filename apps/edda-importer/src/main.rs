#[tokio::main]
async fn main() -> anyhow::Result<()> {
    edda_importer::run_cli().await
}
