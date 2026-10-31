use super::*;
#[tokio::test]
#[ignore = "explicit owned API parser2 rebuild/restart preserves raw and corrects category/source-time evidence"]
async fn corrected_parser_rebuild_is_visible_through_actual_scoped_http_reads() -> Result<()> {
    let mut f = Fixture::new().await?;
    f.start().await?;
    let input = batch(vec![
        record(
            1,
            json!({"event":"Location","SystemAddress":u64::MAX,"StarPos":[-1,2,3]}),
        ),
        record(
            2,
            json!({"event":"Materials","Raw":[{"Name":"polonium","Count":13}],"Manufactured":[],"Encoded":[]}),
        ),
        record(3, json!({"event":"Materials","Raw":false})),
        record(
            4,
            json!({"event":"Scan","timestamp":"2000-01-01T00:00:00Z\u{0}","SystemAddress":u64::MAX,"BodyID":9007199254740993u64,"Landable":false}),
        ),
        record(
            5,
            json!({"event":"ApproachBody","timestamp":"x".repeat(129),"SystemAddress":u64::MAX,"BodyID":9007199254740993u64}),
        ),
    ]);
    f.post(&input).await?;
    f.wait_through(5).await?;
    let old = f.get("/v1/commander/body-context", READER).await?;
    ensure!(
        old["last_scanned_body"]["dossier"]["scan"]["evidence"]["observation"]["source_time_status"]
            == "reported"
            && old["last_scanned_body"]["dossier"]["scan"]["evidence"]["observed_at"]
                == "2000-01-01T00:00:00Z",
        "legacy NUL sanitization fixture no longer reproduces"
    );
    f.stop(true).await?;
    let before = fs::read_dir(f.raw.join("batches"))?
        .map(|entry| {
            let entry = entry?;
            Ok::<_, anyhow::Error>((entry.file_name(), fs::read(entry.path())?))
        })
        .collect::<Result<Vec<_>>>()?;
    let limits = RebindLimits {
        max_files: 100,
        max_records: 100,
        max_archive_bytes: 2097152,
        max_seconds: 60,
    };
    edda_runtime::commander_setup_generation_lifecycle(&mut f.admin, &f.raw, &limits).await?;
    edda_runtime::commander_setup_generation_abort(&mut f.admin, &f.raw, &limits).await?;
    edda_runtime::commander_setup_parser_upgrade(&mut f.admin, &f.raw, &limits).await?;
    let target = new_generation(&mut f.admin, 2, 1).await?;
    replay_generation(&mut f.admin, &f.raw, target, 60).await?;
    let plan =
        edda_runtime::commander_plan_parser_upgrade(&mut f.admin, &f.raw, &limits, target).await?;
    let outcome =
        edda_runtime::commander_upgrade_parser(&mut f.admin, &f.raw, &limits, &plan).await?;
    ensure!(!outcome.services_activated && outcome.authority != f.authority);
    for (name, bytes) in &before {
        ensure!(
            fs::read(f.raw.join("batches").join(name))? == *bytes,
            "parser upgrade rewrote retained raw bytes"
        );
    }
    let mut config: Value = serde_json::from_slice(&fs::read(&f.config)?)?;
    config["authority"] = serde_json::to_value(&outcome.authority)?;
    fs::write(&f.config, serde_json::to_vec(&config)?)?;
    f.authority = outcome.authority;
    f.start().await?;
    let inventory = f.get("/v1/commander/inventory", READER).await?;
    ensure!(
        inventory["category_status"]["Raw"]["complete"] == false
            && inventory["materials"]["Raw"]["polonium"] == 13
    );
    let body = f.get("/v1/commander/body-context", READER).await?;
    ensure!(
        body["schema_version"] == 2
            && body["current_body"]["identity"]
                == json!({"version":1,"system_address":u64::MAX.to_string(),"body_id":"9007199254740993"})
            && body["current_body"]["dossier"]["scan"]["landable"] == false
    );
    for evidence in [
        &body["current_body"]["evidence"],
        &body["last_scanned_body"]["dossier"]["scan"]["evidence"],
    ] {
        ensure!(
            evidence["observed_at"].is_null()
                && evidence["observation"]["source_time_status"] == "unknown"
                && evidence["observation"]["source_age_seconds"].is_null()
                && evidence["observation"]["receipt_age_status"] == "known"
        );
    }
    let follow = batch(vec![
        record(
            6,
            json!({"event":"Location","timestamp":"2000-01-01T00:00:00Z\u{0}","SystemAddress":u64::MAX,"StarPos":[-1,2,3]}),
        ),
        record(
            7,
            json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}),
        ),
    ]);
    f.post(&follow).await?;
    let context = f.wait_through(7).await?;
    ensure!(
        context["confirmed_location"]["observed_at"].is_null()
            && context["confirmed_location"]["observation"]["source_time_status"] == "unknown"
            && context["confirmed_location"]["observation"]["receipt_age_status"] == "known"
    );
    let duplicate = f.post(&follow).await?;
    ensure!(
        duplicate["duplicates"]
            .as_array()
            .is_some_and(|v| v.len() == 2)
    );
    f.stop(true).await?;
    f.start().await?;
    let profile = read_profile(&mut f.admin).await?;
    let context = read_runtime_context(&mut f.admin, &profile.checkpoint)
        .await?
        .context("corrected checkpoint absent")?;
    ensure!(
        context.projection.parser_version == 2
            && context.projection.material_inventory["Raw"]["polonium"] == 15
            && !context.projection.inventory_complete["Raw"]
    );
    f.stop(true).await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned SQL/API parser3 material costs/rewards, unchanged raw, restart and duplicate delivery"]
async fn expanded_parser_material_counts_survive_http_upgrade_and_restart() -> Result<()> {
    let mut f = Fixture::new().await?;
    f.source_max_age_seconds = Some(60);
    f.start().await?;
    let history = batch(vec![
        record(
            1,
            json!({"event":"Materials","Raw":[{"Name":"polonium","Count":30}],"Manufactured":[],"Encoded":[{"Name":"legacyfirmware","Count":8}]}),
        ),
        record(
            2,
            json!({"event":"Synthesis","Materials":[{"Name":"polonium","Count":4}]}),
        ),
        record(
            3,
            json!({"event":"EngineerCraft","Ingredients":[{"Name":"polonium","Count":3},{"Name":"legacyfirmware","Count":2}]}),
        ),
        record(
            4,
            json!({"event":"MissionCompleted","MaterialsReward":[{"Name":"polonium","Category":"Raw","Count":2}]}),
        ),
        record(5, json!({"event":"Music"})),
    ]);
    f.post(&history).await?;
    let old = f.wait_through(5).await?;
    ensure!(old["parser_version"] == 1 && old["unknown_events"] == 4);
    f.stop(true).await?;
    let before = fs::read_dir(f.raw.join("batches"))?
        .map(|entry| {
            let e = entry?;
            Ok::<_, anyhow::Error>((e.file_name(), fs::read(e.path())?))
        })
        .collect::<Result<Vec<_>>>()?;
    let limits = RebindLimits {
        max_files: 100,
        max_records: 100,
        max_archive_bytes: 2097152,
        max_seconds: 60,
    };
    edda_runtime::commander_setup_generation_lifecycle(&mut f.admin, &f.raw, &limits).await?;
    edda_runtime::commander_setup_generation_abort(&mut f.admin, &f.raw, &limits).await?;
    edda_runtime::commander_setup_parser_upgrade(&mut f.admin, &f.raw, &limits).await?;
    let generation = new_generation(&mut f.admin, 3, 1).await?;
    replay_generation(&mut f.admin, &f.raw, generation, 60).await?;
    let plan =
        edda_runtime::commander_plan_parser_upgrade(&mut f.admin, &f.raw, &limits, generation)
            .await?;
    let result =
        edda_runtime::commander_upgrade_parser(&mut f.admin, &f.raw, &limits, &plan).await?;
    let mut config: Value = serde_json::from_slice(&fs::read(&f.config)?)?;
    config["authority"] = serde_json::to_value(&result.authority)?;
    fs::write(&f.config, serde_json::to_vec(&config)?)?;
    f.authority = result.authority;
    for (name, bytes) in before {
        ensure!(fs::read(f.raw.join("batches").join(name))? == bytes);
    }
    f.start().await?;
    let context = f.wait_through(5).await?;
    ensure!(context["parser_version"] == 3 && context["unknown_events"] == 0);
    let inventory = f.get("/v1/commander/inventory", READER).await?;
    ensure!(
        inventory["materials"]["Raw"]["polonium"] == 25
            && inventory["materials"]["Encoded"]["legacyfirmware"] == 6
            && inventory["category_status"]["Raw"]["stale"] == true
            && inventory["category_status"]["Encoded"]["stale"] == true
            && inventory["freshness_policy"]["max_age_seconds"] == 60
    );
    for category in ["Raw", "Manufactured", "Encoded"] {
        ensure!(inventory["category_status"][category]["complete"] == true);
    }
    let follow = batch(vec![record(
        6,
        json!({"event":"Synthesis","Materials":[{"Name":"polonium","Count":1}]}),
    )]);
    f.post(&follow).await?;
    f.wait_through(6).await?;
    let duplicate = f.post(&follow).await?;
    ensure!(
        duplicate["duplicates"]
            .as_array()
            .is_some_and(|v| v.len() == 1)
    );
    f.stop(true).await?;
    f.start().await?;
    let inventory = f.get("/v1/commander/inventory", READER).await?;
    ensure!(
        inventory["materials"]["Raw"]["polonium"] == 24
            && inventory["category_status"]["Raw"]["complete"] == true
    );
    // A newer snapshot and its deltas are durable before the missing older
    // consumption. Neither receipt nor crash recovery may apply them early.
    // Source clocks deliberately disagree with transport order.
    let later = batch(vec![
        record(
            8,
            json!({"event":"Materials","timestamp":"1999-01-01T00:00:00Z",
            "Raw":[{"Name":"polonium","Count":40}]}),
        ),
        record(
            9,
            json!({"event":"EngineerCraft","Ingredients":[{"Name":"polonium","Count":4}]}),
        ),
        record(
            10,
            json!({"event":"MissionCompleted","MaterialsReward":[{"Name":"polonium","Category":"Raw","Count":2}]}),
        ),
    ]);
    let receipt = f.post(&later).await?;
    ensure!(receipt["received_through"] == 6);
    ensure!(f.wait_through(6).await?["transport_gap"] == true);
    ensure!(f.get("/v1/commander/inventory", READER).await?["materials"]["Raw"]["polonium"] == 24);
    f.stop(false).await?;
    f.start().await?;
    ensure!(f.wait_through(6).await?["transport_gap"] == true);
    ensure!(f.get("/v1/commander/inventory", READER).await?["materials"]["Raw"]["polonium"] == 24);
    let missing = batch(vec![record(
        7,
        json!({"event":"Synthesis","timestamp":"2099-01-01T00:00:00Z",
        "Materials":[{"Name":"polonium","Count":1}]}),
    )]);
    ensure!(f.post(&missing).await?["received_through"] == 10);
    ensure!(f.wait_through(10).await?["transport_gap"] == false);
    let inventory = f.get("/v1/commander/inventory", READER).await?;
    ensure!(
        inventory["materials"]["Raw"]["polonium"] == 38
            && inventory["materials"]["Encoded"]["legacyfirmware"] == 6
            && inventory["category_status"]["Raw"]["complete"] == true
            && inventory["category_status"]["Raw"]["evidence"]["sequence"] == "10",
        "delayed pre-snapshot consumption changed the later snapshot-derived inventory"
    );
    ensure!(
        f.post(&missing).await?["duplicates"]
            .as_array()
            .is_some_and(|v| v.len() == 1)
    );
    ensure!(
        f.post(&later).await?["duplicates"]
            .as_array()
            .is_some_and(|v| v.len() == 3)
    );
    f.stop(true).await?;
    f.start().await?;
    let inventory = f.get("/v1/commander/inventory", READER).await?;
    ensure!(
        inventory["materials"]["Raw"]["polonium"] == 38
            && inventory["category_status"]["Raw"]["complete"] == true
            && inventory["category_status"]["Raw"]["evidence"]["sequence"] == "10"
    );
    f.stop(true).await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}
