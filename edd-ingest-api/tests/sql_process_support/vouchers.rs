use super::*;

const PATH: &str = "/v1/commander/vouchers";

#[tokio::test]
#[ignore = "owned SQL/HTTP vouchers index proof: gap, authorization and startup replay after a crash"]
async fn vouchers_follow_the_processed_prefix_and_rebuild_after_a_crash() -> Result<()> {
	let mut f = Fixture::new().await?;
	f.start().await?;
	let bounty = json!({"event":"Bounty","TotalReward":1200,"Rewards":[
		{"Faction":"Synthetic Red","Reward":1000},{"Faction":"Synthetic Blue","Reward":200}]});
	let redeemed = json!({"event":"RedeemVoucher","Type":"bounty","Amount":300,"BrokerPercentage":25.0,
		"Factions":[{"Faction":"Synthetic Red","Amount":300}]});
	f.post(&batch(vec![
		record(1, json!({"event":"NewCommander","Name":"Synthetic"})),
		record(2, bounty),
		record(4, redeemed),
	]))
	.await?;
	f.wait_through(2).await?;
	let gap = f.get(PATH, READER).await?;
	ensure!(
		gap["bounties"]["credits"] == 1200
			&& gap["bounties"]["reasons"] == json!(["transport_gap"])
			&& gap["combat_bonds"]["credits"].is_null()
	);
	let refused = f.client.get(format!("{}{PATH}", f.base));
	ensure!(refused.bearer_auth(TRANSPORT).send().await?.status() == StatusCode::UNAUTHORIZED);
	f.stop(false).await?;
	f.start().await?;
	f.wait_through(2).await?;
	ensure!(f.get(PATH, READER).await? == gap);

	let on_foot = json!({"event":"Disembark","OnStation":true});
	f.post(&batch(vec![record(3, on_foot)])).await?;
	f.wait_through(4).await?;
	let held = f.get(PATH, READER).await?;
	ensure!(held["bounties"]["credits"] == 800 && held["combat_bonds"]["credits"] == 0);
	f.post(&batch(vec![record(5, json!({"event":"Died"}))]))
		.await?;
	f.wait_through(5).await?;
	let lost_path = format!("{PATH}?view=lost");
	let lost = f.get(&lost_path, READER).await?;
	ensure!(
		lost["bounties"]["credits"].is_null()
			&& lost["page"]["total"] == 2
			&& lost["page"]["rows"][1]["credits"] == 600
			&& lost["page"]["rows"][1]["loss_is_certain"] == false
	);
	f.stop(false).await?;
	f.start().await?;
	f.wait_through(5).await?;
	ensure!(
		f.get(&lost_path, READER).await? == lost,
		"the rebuilt index differs from the one built record by record"
	);
	f.stop(true).await?;
	Ok(())
}
