#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edd_importer::import_work::run_cli(std::env::args_os().collect()).await
}
