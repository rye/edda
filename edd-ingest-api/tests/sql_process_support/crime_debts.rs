use super::*;

const PATH: &str = "/v1/commander/crime-debts";

#[tokio::test]
#[ignore = "owned SQL/HTTP crime debts index proof: gap, authorization and startup replay after a crash"]
async fn crime_debts_follow_the_processed_prefix_and_rebuild_after_a_crash() -> Result<()> {
	let mut f = Fixture::new().await?;
	f.start().await?;
	let crime = |faction: &str, fine: u64| json!({"event":"CommitCrime","CrimeType":"assault","Faction":faction,"Fine":fine});
	let paid = json!({"event":"PayFines","Amount":1250,"AllFines":false,"Faction":"Synthetic Red","ShipID":1,"BrokerPercentage":25.0});
	f.post(&batch(vec![
		record(1, json!({"event":"NewCommander","Name":"Synthetic"})),
		record(2, crime("Synthetic Red", 1000)),
		record(4, paid),
	]))
	.await?;
	f.wait_through(2).await?;
	let gap = f.get(PATH, READER).await?;
	ensure!(
		gap["standing"] == "owes"
			&& gap["fines"]["credits"] == 1000
			&& gap["fines"]["reasons"] == json!(["transport_gap"])
			&& gap["bounties"]["standing"] == "no_known_debt"
			&& gap["bounties"]["credits"].is_null()
	);
	let refused = f.client.get(format!("{}{PATH}", f.base));
	ensure!(refused.bearer_auth(TRANSPORT).send().await?.status() == StatusCode::UNAUTHORIZED);
	f.stop(false).await?;
	f.start().await?;
	f.wait_through(2).await?;
	ensure!(f.get(PATH, READER).await? == gap);

	f.post(&batch(vec![record(3, crime("Synthetic Blue", 30))]))
		.await?;
	f.wait_through(4).await?;
	let owed = f.get(PATH, READER).await?;
	ensure!(
		owed["fines"]["credits"] == 30
			&& owed["fines"]["reasons"] == json!([])
			&& owed["bounties"]["standing"] == "clean"
			&& owed["page"]["rows"][0]["name"] == "Synthetic Blue"
	);
	f.post(&batch(vec![record(5, json!({"event":"Died"}))]))
		.await?;
	f.wait_through(5).await?;
	let crimes_path = format!("{PATH}?view=crimes");
	let crimes = f.get(&crimes_path, READER).await?;
	ensure!(
		crimes["standing"] == "may_owe"
			&& crimes["page"]["total"] == 1
			&& crimes["page"]["rows"][0]["may_be_paid"] == true
	);
	f.stop(false).await?;
	f.start().await?;
	f.wait_through(5).await?;
	ensure!(
		f.get(&crimes_path, READER).await? == crimes,
		"the rebuilt index differs from the one built record by record"
	);
	f.stop(true).await?;
	Ok(())
}
