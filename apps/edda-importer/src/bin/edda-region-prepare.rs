#[tokio::main]
async fn main() -> anyhow::Result<()> {
    edda_importer::prepare_region_cli().await
}
