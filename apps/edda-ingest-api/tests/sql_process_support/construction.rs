use super::*;

fn report(time: &str, provided: u64) -> Value {
    json!({"event":"ColonisationConstructionDepot","timestamp":time,"MarketID":4397861635_u64,"ConstructionProgress":0.048875,"ConstructionComplete":false,"ConstructionFailed":false,"ResourcesRequired":[{"Name":"$structuralregulators_name;","Name_Localised":"Structural Regulators","RequiredAmount":678,"ProvidedAmount":provided,"Payment":2503}]})
}
async fn read(f: &Fixture, extra: &str) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(8),async {
        loop {
            let response=f.client.get(format!("{}/v1/commander/construction?market_id=4397861635&commodity=structuralregulators{extra}",f.base)).bearer_auth(READER).send().await?;
            if response.status() == StatusCode::SERVICE_UNAVAILABLE {tokio::time::sleep(Duration::from_millis(20)).await; continue;}
            return Ok::<_,anyhow::Error>(response.error_for_status()?.json().await?);
        }
    }).await?
}

#[tokio::test]
#[ignore = "owned SQL/HTTP construction index proof: gaps, committed-prefix startup replay, delivery, duplicates and restart"]
async fn construction_cache_uses_only_the_verified_processed_prefix_and_rebuilds_after_crash()
-> Result<()> {
    let mut f = Fixture::new().await?;
    f.start().await?;
    let docked = record(
        1,
        json!({"event":"Docked","MarketID":4397861635_u64,"StationName":"Planetary Construction Site: Crumbling Castle","StarSystem":"HIP 76875"}),
    );
    let before = record(2, report("2026-10-31T22:46:30Z", 143));
    let after = record(4, report("2026-10-31T23:01:15Z", 678));
    f.post(&batch(vec![docked, before, after.clone()])).await?;
    f.wait_through(2).await?;
    let old = read(&f, "").await?;
    ensure!(
        old["snapshot"]["resources"][0]["remaining"] == 535
            && old["processed_through"] == "2"
            && old["transport_gap"] == true
    );
    ensure!(
        f.client
            .get(format!(
                "{}/v1/commander/construction?market_id=4397861635",
                f.base
            ))
            .bearer_auth(TRANSPORT)
            .send()
            .await?
            .status()
            == StatusCode::UNAUTHORIZED
    );
    f.stop(false).await?;
    f.start().await?;
    ensure!(read(&f, "").await?["snapshot"]["resources"][0]["remaining"] == 535);
    f.post(&batch(vec![record(3,json!({"event":"ColonisationContribution","MarketID":4397861635_u64,"Contributions":[{"Name":"$StructuralRegulators_name;","Amount":535}]}))])).await?;
    f.wait_through(4).await?;
    let latest = read(&f, "").await?;
    let cli = Command::new(env!("CARGO_BIN_EXE_edda-admin"))
        .args(["read-construction", "--server", &f.base, "--token-file"])
        .arg(f.root.join("reader.token"))
        .args([
            "--market-id",
            "4397861635",
            "--commodity",
            "structuralregulators",
            "--allow-insecure-http",
        ])
        .output()?;
    ensure!(cli.status.success(), "construction CLI failed");
    let cli_view: Value = serde_json::from_slice(&cli.stdout)?;
    ensure!(cli_view["snapshot"]["resources"][0]["remaining"] == 0);
    ensure!(
        latest["snapshot"]["resources"][0]["remaining"] == 0
            && latest["site"]["observations_indexed"] == 2
    );
    ensure!(
        read(&f, "&at_time=2026-10-31T22%3A46%3A30Z").await?["snapshot"]["resources"][0]["remaining"]
            == 535
    );
    f.post(&batch(vec![after])).await?;
    f.post(&batch(vec![record(5, report("2026-10-31T23:01:30Z", 678))]))
        .await?;
    f.wait_through(5).await?;
    let history = read(&f, "&view=history&changes_only=true").await?;
    ensure!(
        history["observations"]
            .as_array()
            .is_some_and(|v| v.len() == 2)
    );
    ensure!(history["observations"][0]["evidence"]["sequence"] == "4");
    let expected = read(&f, "").await?;
    f.stop(true).await?;
    f.start().await?;
    ensure!(
        read(&f, "").await? == expected,
        "secondary cache restart changed source evidence or applied counts"
    );
    f.stop(true).await?;
    Ok(())
}
