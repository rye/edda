#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_importer::run_cli(std::env::args_os().collect()).await
}
