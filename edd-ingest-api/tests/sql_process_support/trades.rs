use super::*;

const PATH: &str = "/v1/commander/trades";

#[tokio::test]
#[ignore = "owned SQL/HTTP trades index proof: gap, authorization and startup replay after a crash"]
async fn trades_follow_the_processed_prefix_and_rebuild_after_a_crash() -> Result<()> {
	let mut f = Fixture::new().await?;
	f.start().await?;
	let buy = |units: u64, price: u64| json!({"event":"MarketBuy","MarketID":7,"Type":"gold","Count":units,"BuyPrice":price,"TotalCost":units * price});
	let sold = json!({"event":"MarketSell","MarketID":7,"Type":"gold","Count":5,"SellPrice":300,"TotalSale":1500,"AvgPricePaid":150});
	f.post(&batch(vec![
		record(1, json!({"event":"NewCommander","Name":"Synthetic"})),
		record(2, buy(10, 100)),
		record(4, sold),
	]))
	.await?;
	f.wait_through(2).await?;
	let gap = f.get(PATH, READER).await?;
	ensure!(
		gap["cargo"]["cost"].is_null()
			&& gap["cargo"]["known_cost"] == 1000
			&& gap["cargo"]["reasons"] == json!(["transport_gap"])
			&& gap["trades"]["sales"]["profit"].is_null()
			&& gap["trades"]["purchases"]["credits"] == 1000
	);
	let refused = f.client.get(format!("{}{PATH}", f.base));
	ensure!(refused.bearer_auth(TRANSPORT).send().await?.status() == StatusCode::UNAUTHORIZED);
	f.stop(false).await?;
	f.start().await?;
	f.wait_through(2).await?;
	ensure!(f.get(PATH, READER).await? == gap);

	f.post(&batch(vec![record(3, buy(10, 200))])).await?;
	f.wait_through(4).await?;
	let sale = f.get(PATH, READER).await?;
	ensure!(
		sale["trades"]["sales"]["profit"] == 750
			&& sale["trades"]["reasons"] == json!([])
			&& sale["cargo"]["cost"] == 2250
			&& sale["cargo"]["reasons"] == json!([])
			&& sale["page"]["rows"][0]["type"] == "sale"
	);
	f.post(&batch(vec![
		record(
			5,
			json!({"event":"FSDJump","StarSystem":"Synthetic","SystemAddress":1,"StarPos":[0.0,0.0,0.0]}),
		),
		record(6, json!({"event":"Died"})),
	]))
	.await?;
	f.wait_through(6).await?;
	let cargo_path = format!("{PATH}?view=cargo");
	let lost = f.get(&cargo_path, READER).await?;
	ensure!(
		lost["cargo"]["cost"] == 0
			&& lost["page"]["total"] == 0
			&& lost["last_death"]["rule"] == "cargo_lost"
			&& lost["last_death"]["cost"] == 2250
	);
	f.stop(false).await?;
	f.start().await?;
	f.wait_through(6).await?;
	ensure!(
		f.get(&cargo_path, READER).await? == lost,
		"the rebuilt index differs from the one built record by record"
	);
	f.stop(true).await?;
	Ok(())
}
