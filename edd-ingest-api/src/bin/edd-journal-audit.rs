fn main() -> anyhow::Result<()> {
	edd_ingest_api::run_audit(std::env::args_os().collect())
}
