//! Records that can't be used are set apart, and the result says that it is partial.

#![cfg(unix)]
#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
#[path = "../../edd-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edd_domain::{DetailTier, GameBodyId, SystemAddress};
use edd_ingestion::Request;
use edd_prepared_source::PreparedSource;
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::os::unix::fs::PermissionsExt;
use std::{
	fs,
	path::Path,
	process::{Output, Stdio},
	time::Duration,
};

async fn extract(
	cluster: &IsolatedPostgres,
	database: &edd_test_support::IsolatedDatabase,
	input: &Path,
	center: &Path,
	output: &Path,
	stage: &Path,
	quarantine: bool,
) -> Result<Output> {
	let mut command = tokio::process::Command::from(eddington::command("import"));
	command
		.env_clear()
		.env("PGHOST", cluster.socket_dir())
		.env("PGPORT", "55432")
		.env("PGUSER", database.options().get_username())
		.env("PGPASSFILE", "/dev/null")
		.args([
			"--database",
			database.name(),
			"--source",
			"spansh",
			"--input",
		])
		.arg(input)
		.arg("--center-file")
		.arg(center)
		.arg("--output-dir")
		.arg(output)
		.arg("--resource-staging-dir")
		.arg(stage)
		.args([
			"--resource-bytes",
			"1048576",
			"--resource-seconds",
			"30",
			"--max-output-bytes",
			"1048576",
			"--max-systems",
			"8",
		])
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		.kill_on_drop(true);
	if quarantine {
		command.arg("--quarantine-complete-records");
	}
	let result = tokio::time::timeout(Duration::from_secs(15), command.output()).await??;
	ensure!(result.stdout.len() < 65536 && result.stderr.len() < 65536);
	Ok(result)
}
fn request(tier: DetailTier, fresh: bool) -> Request {
	Request {
		systems: [SystemAddress::new(42), SystemAddress::new(44)]
			.into_iter()
			.collect(),
		tier,
		priority: 50,
		reasons: ["quarantine-acceptance".into()].into_iter().collect(),
		policy_version: "quarantine-acceptance-v1".into(),
		required_generation: 0,
		required_revision: 4,
		required_observed_after: fresh.then(|| "2026-10-20T00:00:00Z".into()),
		retry_seconds: 3600,
		max_attempts: 3,
		max_bytes: 1_048_576,
		max_bodies: 100,
	}
}
#[tokio::test]
#[ignore = "owned measured extraction/quarantine integrity, restricted registration/merge, SQL freshness/coverage/privacy and clean-source recovery"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn partial_semantic_quarantine_survives_the_real_pipeline_without_certifying_skipped_input()
-> Result<()> {
	let cluster = IsolatedPostgres::start().await?;
	let database = cluster.create_database().await?;
	let mut admin = database.connect().await?;
	edd_runtime::migrate(&mut admin)
		.await
		.context("public source34 migration")?;
	let roles = edd_runtime::RoleSet::with_prefix(database.name());
	edd_runtime::configure_roles(&mut admin, &roles).await?;
	let resource = resources::ResourceFixture::install(&mut admin).await?;
	let raw = resource.policy.source_root.join("raw");
	fs::create_dir(&raw)?;
	let center = raw.join("center.json");
	fs::write(&center, br#"{"x":0,"y":0,"z":0}"#)?;
	let good = |id: u64, x: f64| {
		json!({
			"id64":id,
			"name":format!("Synthetic {id}"),
			"coords":{"x":x,"y":0,"z":0},
			"date":"2026-10-25T00:00:00Z",
			"bodies":[
				{
					"name":format!("Synthetic {id} 1"),
					"bodyId":1,
					"type":"Planet",
					"subType":"Rocky body",
					"isLandable":true,
					"parents":[],
					"materials":{"Polonium":1.25},
					"updateTime":"2026-10-25T00:00:00Z"
				}
			]
		})
	};
	let valid = [good(42, 0.0), good(44, 10.0)];
	let input = raw.join("mixed.json");
	let bad =
		json!({"name":"PRIVATE-NAME","id64":43,"coords":{"x":"PRIVATE-RAW-PATH","y":0,"z":0}});
	fs::write(
		&input,
		serde_json::to_vec(&json!([valid[0], bad, valid[1]]))?,
	)?;
	let output = resource.policy.source_root.join("mixed-prepared");
	let stage = resource.policy.staging_root.join("mixed-stage");
	let result = extract(&cluster, &database, &input, &center, &output, &stage, true).await?;
	ensure!(
		result.status.success(),
		"measured partial extract failed: {}",
		String::from_utf8_lossy(&result.stderr)
	);
	ensure!(!stage.exists());
	let manifest: Value = serde_json::from_slice(&fs::read(output.join("manifest.json"))?)?;
	ensure!(
		manifest["format_version"] == 3
			&& manifest["normalizer_revision"] == 4
			&& manifest["quarantined_records"] == 1
			&& manifest["systems_scanned"] == 3
			&& manifest["systems_accepted"] == 2
			&& manifest["systems_selected"] == 2
			&& manifest["source_scan_complete"] == false
			&& manifest["source_eof_verified"] == true
			&& manifest["normalization_complete"] == false
	);
	let diagnostics = fs::read(output.join("quarantine.jsonl"))?;
	let diagnostic: Value = serde_json::from_slice(&diagnostics)?;
	ensure!(
		diagnostic["record_ordinal"] == 2
			&& diagnostic["reason"] == "invalid_values"
			&& !String::from_utf8_lossy(&diagnostics).contains("PRIVATE")
	);
	ensure!(
		fs::metadata(output.join("quarantine.jsonl"))?
			.permissions()
			.mode()
			& 0o077
			== 0
	);
	let source = PreparedSource::inspect(&output)?;
	ensure!(source.systems().len() == 2 && source.scopes().iter().all(|scope| scope.unknown >= 1));
	let login = format!("{}_quarantine_import", database.name());
	edd_runtime::authorize_login(&mut admin, &login, edd_runtime::ServiceCapability::Importer)
		.await?;
	let mut importer = PgConnection::connect_with(&database.options().username(&login)).await?;
	edd_runtime::verify_importer_service(&mut importer).await?;
	edd_ingestion::observe_resources(&mut admin).await?;
	let mut tampered = diagnostics.clone();
	tampered.push(b' ');
	fs::write(output.join("quarantine.jsonl"), tampered)?;
	ensure!(
		edd_ingestion::register_prepared_source(&mut importer, &source)
			.await
			.is_err()
	);
	ensure!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_ingestion.source_reference")
			.fetch_one(&mut admin)
			.await?
			== 0
	);
	fs::write(output.join("quarantine.jsonl"), &diagnostics)?;
	edd_ingestion::register_prepared_source(&mut importer, &source).await?;
	let error = sqlx::query(
		"INSERT INTO edda_ingestion.source_scope \
		VALUES($1,42,'body_materials','2026-10-25T00:00:00Z',0)",
	)
	.bind(source.id())
	.execute(&mut importer)
	.await
	.unwrap_err();
	ensure!(
		error.to_string().contains("verified bounded scope"),
		"scope denial was not quarantine enforcement: {error}"
	);
	let fresh =
		edd_ingestion::enqueue(&mut importer, &request(DetailTier::BodyDetails, true)).await?;
	ensure!(
		edd_ingestion::claim(&mut importer, "quarantine-fresh", 30)
			.await?
			.is_none()
	);
	let work_status: String =
		sqlx::query_scalar("SELECT state FROM edda_ingestion.work WHERE id=$1")
			.bind(fresh.job_id())
			.fetch_one(&mut admin)
			.await?;
	ensure!(work_status == "waiting_for_source");
	edd_ingestion::enqueue(&mut importer, &request(DetailTier::BodyMaterials, false)).await?;
	let lease = edd_ingestion::claim(&mut importer, "quarantine-partial", 30)
		.await?
		.context("usable partial source did not lease")?;
	edd_ingestion::finish(&mut importer, &lease).await?;
	let checkpoint: Value =
		sqlx::query_scalar("SELECT receipt FROM edda_ingestion.work WHERE id=$1")
			.bind(&lease.job_id)
			.fetch_one(&mut admin)
			.await?;
	ensure!(
		checkpoint["quarantined_records"] == 1
			&& checkpoint["source_eof_verified"] == true
			&& checkpoint["normalization_complete"] == false
			&& checkpoint["coverage"] == "partial"
	);
	ensure!(
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_catalog.system_catalog")
			.fetch_one(&mut admin)
			.await?
			== 2
	);
	let body = edd_catalog::read::read_body(
		&mut admin,
		&edd_catalog::read::SystemSelector::Address {
			system_address: SystemAddress::new(42),
		},
		GameBodyId(1),
	)
	.await?;
	ensure!(body["body"]["materials"][0]["percent"] == 1.25);
	let coverage =
		edd_catalog::coverage_for_system(&mut admin, SystemAddress::new(42), 100).await?;
	for entry in coverage["source_tiers"]
		.as_array()
		.context("coverage source tiers missing")?
	{
		ensure!(
			entry["status"] != "complete"
				&& entry["unknown_observation_times"].as_u64().unwrap() >= 1
				&& entry["reasons"]
					.as_array()
					.unwrap()
					.contains(&json!("source_records_quarantined"))
		);
	}
	let public: Value =
		sqlx::query_scalar("SELECT manifest FROM edda_catalog.source_artifact LIMIT 1")
			.fetch_one(&mut admin)
			.await?;
	ensure!(
		public["quarantined_records"] == 1
			&& public["source_scan_complete"] == false
			&& public.get("quarantine").is_none()
	);
	let public_text = public.to_string();
	ensure!(
		!public_text.contains("record_ordinal")
			&& !public_text.contains("decoded_byte_offset")
			&& !public_text.contains(diagnostic["record_sha256"].as_str().unwrap())
			&& !public_text.contains("PRIVATE")
	);
	// A separately prepared clean immutable source can satisfy the waiting
	// freshness request; skipped-input evidence is never silently upgraded.
	let clean_input = raw.join("clean.json");
	fs::write(&clean_input, serde_json::to_vec(&valid)?)?;
	let clean = resource.policy.source_root.join("clean-prepared");
	let clean_stage = resource.policy.staging_root.join("clean-stage");
	let clean_result = extract(
		&cluster,
		&database,
		&clean_input,
		&center,
		&clean,
		&clean_stage,
		false,
	)
	.await?;
	ensure!(clean_result.status.success());
	let clean_source = PreparedSource::inspect(&clean)?;
	ensure!(
		clean_source.id() != source.id()
			&& clean_source.manifest()["format_version"] == 2
			&& clean_source.scopes().iter().all(|scope| scope.unknown == 0)
	);
	edd_ingestion::observe_resources(&mut admin).await?;
	edd_ingestion::register_prepared_source(&mut importer, &clean_source).await?;
	let clean_lease = edd_ingestion::claim(&mut importer, "quarantine-clean-recovery", 30)
		.await?
		.context("clean source did not wake freshness wait")?;
	ensure!(clean_lease.source_id == clean_source.id());
	edd_ingestion::finish(&mut importer, &clean_lease).await?;
	let still_partial: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_catalog.source_system_coverage c \
		JOIN edda_catalog.source_artifact a USING(artifact_key) \
		WHERE a.manifest->>'format_version'='3' \
		AND (c.status='complete' OR c.unknown_observation_times=0 OR NOT(c.reasons ? \
		'source_records_quarantined'))",
	)
	.fetch_one(&mut admin)
	.await?;
	ensure!(still_partial == 0);
	importer.close().await?;
	cluster.assert_storage_bound()?;
	Ok(())
}
