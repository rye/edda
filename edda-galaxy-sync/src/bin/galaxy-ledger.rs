#[path = "../ledger.rs"]
mod ledger;
use clap::Parser;
use edda_galaxy::storage_limit;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
	edda_pg_session::set_default_application_name("edda-galaxy-ledger");
	let cancel = ledger::Cancel::default();
	let signal = cancel.clone();
	let handler = tokio::spawn(async move {
		#[cfg(unix)]
		{
			let mut terminate =
				tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
			tokio::select! {r=tokio::signal::ctrl_c()=>r?,_=terminate.recv()=>{}}
		}
		#[cfg(not(unix))]
		tokio::signal::ctrl_c().await?;
		signal.cancel();
		Ok::<_, std::io::Error>(())
	});
	let result = ledger::run(ledger::Args::parse(), cancel).await;
	handler.abort();
	result
}
