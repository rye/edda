fn main() -> anyhow::Result<()> {
	edd_collector::run_admin(std::env::args_os().collect())
}
