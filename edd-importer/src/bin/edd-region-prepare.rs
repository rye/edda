#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_importer::prepare_region_cli(std::env::args_os().collect()).await
}
