#[path = "../ledger.rs"]
mod ledger;
#[path = "../storage_limit.rs"]
mod storage_limit;
use clap::Parser;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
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
