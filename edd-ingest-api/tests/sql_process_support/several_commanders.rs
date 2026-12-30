//! One API process with two commanders in one database.
use super::*;

const SECOND: &str = "second";
const SECOND_TRANSPORT: &str = "synthetic-second-collector-credential";

/// Adds a second commander to the database and the settings that name it.
async fn add_second(f: &mut Fixture) -> Result<()> {
	let limits = RebindLimits {
		max_files: 1000,
		max_records: 5000,
		max_archive_bytes: 100_663_296,
		max_seconds: 60,
	};
	edd_runtime::commander_lifecycle::commander_setup_generation_lifecycle(
		&mut f.admin,
		&f.raw,
		&limits,
	)
	.await?;
	edd_runtime::commander_lifecycle::commander_setup_generation_abort(
		&mut f.admin,
		&f.raw,
		&limits,
	)
	.await?;
	edd_runtime::commander_parser::commander_setup_parser_upgrade(&mut f.admin, &f.raw, &limits)
		.await?;
	setup_several_commanders(&mut f.admin, &f.raw, &limits).await?;
	let first = read_profile(&mut f.admin).await?;
	let profile = CommanderProfile {
		profile_id: uuid::Uuid::new_v4(),
		commander_id: CommanderId::new(SECOND)?,
		collector_id: CollectorId::new("second-pc")?,
		..first
	};
	let roles = edd_runtime::default_commander_roles(&mut f.admin, profile.profile_id).await?;
	edd_runtime::configure_commander_profile(&mut f.admin, &profile, &roles).await?;
	use_commander(&mut f.admin, profile.profile_id).await?;
	let mut logins = vec![];
	for (name, capability) in [
		("writer", edd_runtime::CommanderCapability::Ingest),
		("reader", edd_runtime::CommanderCapability::Reader),
		("interest", edd_runtime::CommanderCapability::Interest),
	] {
		let login = format!("{}_second_{name}", f.database.name());
		edd_runtime::authorize_commander_login(
			&mut f.admin,
			&login,
			capability,
			profile.profile_id,
		)
		.await?;
		logins.push(json!({"username":login,"password_file":null}));
	}
	let raw = f.root.join("second-raw");
	empty_archive(&raw, "second-pc", &profile.stream_id)?;
	bootstrap_archive(&mut f.admin, &raw, 60).await?;
	let generation = new_generation(&mut f.admin, 1, 1).await?;
	replay_generation(&mut f.admin, &raw, generation, 60).await?;
	activate_runtime_generation(&mut f.admin, generation, None).await?;
	let authority = prepare_api(&mut f.admin, &raw, 60).await?;
	let sql = f.root.join("second-sql.json");
	write(
		&sql,
		&serde_json::to_vec(
			&json!({"version":1,"authority":authority,"socket_dir":f.cluster.socket_dir(),"port":55432,"database":f.database.name(),"writer":logins[0],"reader":logins[1],"interest":logins[2]}),
		)?,
	)?;
	let token = f.root.join("second-transport.token");
	write(&token, SECOND_TRANSPORT.as_bytes())?;
	let settings = f.root.join("edda.toml");
	write(
		&settings,
		format!(
			"[edd-ingest-api.commanders.{SECOND}]\ncollector_id = \"second-pc\"\ntoken_file = '{}'\ndata_dir = '{}'\ncommander_sql_config = '{}'\n",
			token.display(),
			raw.display(),
			sql.display()
		)
		.as_bytes(),
	)?;
	f.settings = Some(settings);
	Ok(())
}

async fn collect(f: &Fixture, token: &str, collector: &str, count: u32) -> Result<()> {
	let mut input = batch(vec![record(
		1,
		json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":count}),
	)]);
	input.collector_id = collector.into();
	let response = f
		.client
		.post(format!("{}/v1/collector/events", f.base))
		.bearer_auth(token)
		.json(&input)
		.send()
		.await?;
	ensure!(
		response.status() == StatusCode::OK,
		"{}",
		response.text().await?
	);
	Ok(())
}

#[tokio::test]
#[ignore = "isolated PostgreSQL and an API process with two SQL commanders"]
async fn one_api_serves_two_commanders_from_one_database() -> Result<()> {
	let mut f = Fixture::new().await?;
	add_second(&mut f).await?;
	f.start().await?;
	// The same sequence and the same file, so only the commander tells them apart.
	collect(&f, TRANSPORT, COLLECTOR, 3).await?;
	collect(&f, SECOND_TRANSPORT, "second-pc", 8).await?;
	for (commander, count) in [(COMMANDER, 3), (SECOND, 8)] {
		let path = format!("/v1/commander/inventory?commander={commander}");
		tokio::time::timeout(Duration::from_secs(10), async {
			while f.get(&path, READER).await?["materials"]["Raw"]["polonium"] != count {
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
			Ok::<_, anyhow::Error>(())
		})
		.await
		.with_context(|| format!("inventory of {commander}"))??;
	}
	f.stop(true).await?;
	let records: Vec<i64> =
		sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index_all GROUP BY profile_id")
			.fetch_all(&mut f.admin)
			.await?;
	ensure!(records == [1, 1]);
	Ok(())
}
