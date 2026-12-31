use super::*;
use edd_commander_state::MaterialCategory::Raw;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, os::unix::fs::symlink};

fn directory(path: &Path) -> Result<()> {
	fs::create_dir(path)?;
	fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
	Ok(())
}
fn envelope(f: &Fixture, name: &str, content: &str, history: bool) -> Value {
	serde_json::json!({"snapshot":{"schema_version":1,"collector_id":f.profile.collector_id.as_str(),"name":name,
        "captured_at_unix":u64::MAX,"content":content,"sha256":format!("{:x}",Sha256::digest(content.as_bytes()))},
        "received_at_unix":1_234_567,"retention":if history {"immutable_market_snapshot"} else {"latest_observed_version"}})
}
fn put(f: &Fixture, relative: &str, value: &Value) -> Result<Vec<u8>> {
	let bytes = serde_json::to_vec_pretty(value)?;
	private::private_write(&f.archive.path.join(relative), &bytes)?;
	Ok(bytes)
}
fn populated(f: &Fixture) -> Result<BTreeMap<String, Vec<u8>>> {
	directory(&f.archive.path.join("companion"))?;
	directory(&f.archive.path.join("companion/market-history"))?;
	let mut expected = BTreeMap::new();
	let status = envelope(
		f,
		"Status.json",
		" {\"event\":\"MaterialCollected\",\"Count\":999,\"Flags\":18446744073709551615,\"Label\":\"é\"}\r\n",
		false,
	);
	expected.insert(
		"companion/Status.json".into(),
		put(f, "companion/Status.json", &status)?,
	);
	for (index, content) in [
		"{\"MarketID\":\"18446744073709551615\",\"Items\":[{\"Stock\":0}]}\r\n",
		"{\"MarketID\":7,\"Items\":[]}\n",
	]
	.into_iter()
	.enumerate()
	{
		let history = envelope(f, "Market.json", content, true);
		let path = format!(
			"companion/market-history/{}.json",
			history["snapshot"]["sha256"].as_str().unwrap()
		);
		expected.insert(path.clone(), put(f, &path, &history)?);
		if index == 0 {
			let latest = envelope(f, "Market.json", content, false);
			expected.insert(
				"companion/Market.json".into(),
				put(f, "companion/Market.json", &latest)?,
			);
		}
	}
	Ok(expected)
}
async fn restore_into(
	f: &Fixture,
	bundle: &Path,
	target: &IsolatedPostgres,
) -> Result<(IsolatedDatabase, PgConnection, std::path::PathBuf, Value)> {
	let database = target.create_database().await?;
	let mut db = database.connect().await?;
	let path = target
		.root()
		.join(format!("restored-{}", uuid::Uuid::new_v4()));
	let report = restore(
		&mut db,
		&RestoreOptions {
			further: Vec::new(),
			local: local(target),
			bundle_dir: bundle.into(),
			archive_dir: path.clone(),
			limits: BackupLimits::default(),
		},
	)
	.await?;
	ensure!(
		report["activated"] == false
			&& report["service_connect_open"] == false
			&& report["source_service_connect_restored"] == false
	);
	for role in f
		.public
		.names()
		.into_iter()
		.chain(f.roles.names().map(str::to_owned))
	{
		let closed: bool = sqlx::query_scalar(
			"SELECT NOT rolcanlogin \
			AND NOT pg_catalog.has_database_privilege(rolname,pg_catalog.current_database(),\
			'CONNECT') FROM pg_catalog.pg_roles WHERE rolname=$1",
		)
		.bind(role)
		.fetch_one(&mut db)
		.await?;
		ensure!(closed, "companion restore opened a bound role");
	}
	for login in &f.authorization.logins {
		let copied: bool =
			sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=$1)")
				.bind(&login.login)
				.fetch_one(&mut db)
				.await?;
		ensure!(!copied, "companion restore copied a service login");
	}
	Ok((database, db, path, report))
}

#[tokio::test]
#[ignore = "owned format5 latest/immutable companion byte/clock preservation and closed commander restore"]
async fn latest_and_immutable_companions_roundtrip_exactly_without_becoming_journal_facts()
-> Result<()> {
	let mut f = Fixture::new().await?;
	let mut expected = populated(&f)?;
	let route = envelope(
		&f,
		"NavRoute.json",
		r#"{"timestamp":"2026-01-01T00:00:00Z","Route":[]}"#,
		false,
	);
	let path = "companion/.route-history";
	let history = serde_json::json!({"truncated":false,"observations":[{
		"snapshot":route["snapshot"],"received_at_unix":route["received_at_unix"]
	}]});
	let bytes = put(&f, path, &history)?;
	let route_history_bytes = bytes.len();
	expected.insert(path.into(), bytes);
	let path = "companion/.route-baselines";
	let baselines = serde_json::json!({"evicted_through":7,"routes":[{
		"route_id":"synthetic","plotted_at":100,
		"checks":[{"at":101,"dump_loaded_at":90,"merged_at":null}],
		"systems":{"18446744073709551615":{"check":0}}
	}]});
	let bytes = put(&f, path, &baselines)?;
	let route_baselines_bytes = bytes.len();
	expected.insert(path.into(), bytes);
	let path = "companion/.expeditions";
	let expeditions = serde_json::json!({"expeditions":[{
		"id":"synthetic","parts":[{"started_at":100,"after_sequence":2}],
		"stops":[{"kind":"lead","address":u64::MAX,"name":"Synthetic Reach","position_ly":[0.0,0.0,0.0]}],
		"systems":{"18446744073709551615":{"baseline":{"at":101,"dump_loaded_at":90,"known":null},"absent_at":101}}
	}]});
	let bytes = put(&f, path, &expeditions)?;
	let expeditions_bytes = bytes.len();
	expected.insert(path.into(), bytes);
	let raw = f.archive.hashes()?;
	let before = f.metadata().await?;
	let context = edd_commander::read_runtime_context(&mut f.db, &f.profile.checkpoint)
		.await?
		.context("source checkpoint absent")?;
	let checkpoint = context.checkpoint.encode(&f.profile.checkpoint)?;
	let options = f.options("companion-bundle");
	let report = backup(&mut f.db, &options).await?;
	ensure!(
		report["companion_files"] == 2
			&& report["market_history_files"] == 2
			&& report["raw_records"] == 2
	);
	let manifest: Value =
		serde_json::from_slice(&fs::read(options.output_dir.join("manifest.json"))?)?;
	ensure!(
		manifest["format_version"] == 5
			&& manifest["companion"]["version"] == 1
			&& manifest["companion"]["collector_id"] == f.profile.collector_id.as_str()
			&& manifest["companion"]["route_history_bytes"] == route_history_bytes
			&& manifest["companion"]["route_baselines_bytes"] == route_baselines_bytes
			&& manifest["companion"]["expeditions_bytes"] == expeditions_bytes
			&& manifest["companion"]["files"] == 2
			&& manifest["companion"]["market_history"]["files"] == 2
	);
	ensure!(f.metadata().await? == before && f.archive.hashes()? == raw);
	let target = IsolatedPostgres::start().await?;
	let (_database, mut db, restored, result) =
		restore_into(&f, &options.output_dir, &target).await?;
	ensure!(
		result["companion_files"] == 2
			&& result["market_history_files"] == 2
			&& result["companion_receipts_preserved"] == true
			&& restored.join(".restore-incomplete").is_file()
	);
	for (path, bytes) in expected {
		ensure!(
			fs::read(restored.join(&path))? == bytes
				&& fs::read(f.archive.path.join(&path))? == bytes,
			"companion envelope or clock bytes changed"
		);
		ensure!(fs::metadata(restored.join(path))?.permissions().mode() & 0o077 == 0);
	}
	let actual = edd_commander::read_runtime_context(&mut db, &f.profile.checkpoint)
		.await?
		.context("target checkpoint absent")?;
	ensure!(
		actual.checkpoint.encode(&f.profile.checkpoint)? == checkpoint
			&& actual.checkpoint.materials().count(Raw, "polonium") == Some(13),
		"companion content changed journal projection"
	);
	let archive = private::Archive {
		path: restored,
		collector: f.profile.collector_id.as_str().into(),
		stream: f.profile.stream_id.clone(),
	};
	ensure!(archive.hashes()? == raw);
	target.assert_storage_bound()?;
	f.cluster.assert_storage_bound()?;
	Ok(())
}

#[tokio::test]
#[ignore = "owned empty companion namespace presence is explicit and restored; absent namespace retains format4"]
async fn empty_companion_directories_are_preserved_and_absent_layout_keeps_legacy_encoding()
-> Result<()> {
	let mut f = Fixture::new().await?;
	let old = f.options("old-layout");
	backup(&mut f.db, &old).await?;
	let old: Value = serde_json::from_slice(&fs::read(old.output_dir.join("manifest.json"))?)?;
	ensure!(old["format_version"] == 4 && old.get("companion").is_none());
	directory(&f.archive.path.join("companion"))?;
	directory(&f.archive.path.join("companion/market-history"))?;
	let options = f.options("empty-companion");
	backup(&mut f.db, &options).await?;
	let target = IsolatedPostgres::start().await?;
	let (_database, _db, path, report) = restore_into(&f, &options.output_dir, &target).await?;
	ensure!(
		path.join("companion").is_dir()
			&& path.join("companion/market-history").is_dir()
			&& report["companion_files"] == 0
			&& report["market_history_files"] == 0
			&& report["companion_directory_included"] == true
	);
	target.assert_storage_bound()?;
	f.cluster.assert_storage_bound()?;
	Ok(())
}

#[tokio::test]
#[ignore = "owned companion scope/hash/envelope/path/publication and composite budget refusal without source mutation"]
async fn invalid_companions_are_refused_without_discarding_source_data() -> Result<()> {
	let mut f = Fixture::new().await?;
	let authorization = f.authorization.clone();
	directory(&f.archive.path.join("companion"))?;
	let valid = envelope(&f, "Status.json", "{\"Flags\":0}\n", false);
	for case in 0..5 {
		let mut changed = valid.clone();
		match case {
			0 => changed["snapshot"]["collector_id"] = serde_json::json!("wrong-collector"),
			1 => changed["snapshot"]["name"] = serde_json::json!("Cargo.json"),
			2 => changed["snapshot"]["sha256"] = serde_json::json!("0".repeat(64)),
			3 => changed["received_at_unix"] = serde_json::json!(-1),
			4 => {
				changed["unexpected_private_field"] =
					serde_json::json!("MUST_NOT_APPEAR_IN_ERRORS");
			}
			_ => unreachable!(),
		}
		let original = put(&f, "companion/Status.json", &changed)?;
		f.refused(&format!("invalid-companion-{case}"), &authorization)
			.await?;
		ensure!(fs::read(f.archive.path.join("companion/Status.json"))? == original);
	}
	put(&f, "companion/Status.json", &valid)?;
	let baselines = serde_json::json!({"routes":[{"route_id":"synthetic","plotted_at":100,
		"checks":[],"systems":{"42":{"check":0}}}]});
	put(&f, "companion/.route-baselines", &baselines)?;
	f.refused("companion-baseline-without-its-check", &authorization)
		.await?;
	fs::remove_file(f.archive.path.join("companion/.route-baselines"))?;
	let expeditions = serde_json::json!({"expeditions":[{"id":"synthetic","parts":[],"stops":[]}]});
	put(&f, "companion/.expeditions", &expeditions)?;
	f.refused("companion-expedition-without-a-start", &authorization)
		.await?;
	fs::remove_file(f.archive.path.join("companion/.expeditions"))?;
	private::private_write(&f.archive.path.join("companion/.incoming"), b"unfinished")?;
	f.refused("companion-publication-pending", &authorization)
		.await?;
	fs::remove_file(f.archive.path.join("companion/.incoming"))?;
	let linked = f.archive.path.join("companion/Cargo.json");
	symlink(f.archive.path.join("companion/Status.json"), &linked)?;
	f.refused("companion-link", &authorization).await?;
	fs::remove_file(&linked)?;
	fs::hard_link(f.archive.path.join("companion/Status.json"), &linked)?;
	f.refused("companion-hardlink", &authorization).await?;
	fs::remove_file(&linked)?;
	let oversized = f.archive.path.join("companion/Status.json");
	fs::OpenOptions::new()
		.write(true)
		.open(&oversized)?
		.set_len(edd_journal_protocol::MAX_BATCH_BYTES as u64 + 1)?;
	f.refused("companion-envelope-byte-cap", &authorization)
		.await?;
	put(&f, "companion/Status.json", &valid)?;
	for index in 0..64 {
		let name = format!("Extra_{index}.json");
		put(
			&f,
			&format!("companion/{name}"),
			&envelope(&f, &name, "{}", false),
		)?;
	}
	f.refused("companion-latest-count-cap", &authorization)
		.await?;
	for index in 0..64 {
		fs::remove_file(f.archive.path.join(format!("companion/Extra_{index}.json")))?;
	}
	let mut options = f.options("companion-composite-byte-cap");
	let mut raw_bytes = f
		.archive
		.hashes()?
		.keys()
		.filter(|path| path.contains('/'))
		.map(|path| fs::metadata(f.archive.path.join(path)).map(|meta| meta.len()))
		.collect::<std::io::Result<Vec<_>>>()?
		.into_iter()
		.sum::<u64>();
	for entry in fs::read_dir(&f.archive.path)? {
		let entry = entry?;
		if entry.file_type()?.is_file() {
			raw_bytes += entry.metadata()?.len();
		}
	}
	options.limits.max_archive_bytes =
		raw_bytes + fs::metadata(f.archive.path.join("companion/Status.json"))?.len() - 1;
	ensure!(backup(&mut f.db, &options).await.is_err() && !options.output_dir.exists());
	f.cluster.assert_storage_bound()?;
	Ok(())
}

#[tokio::test]
#[ignore = "owned format5 summary/downgrade and malformed market history refusal before restore publication"]
async fn companion_manifest_and_market_identity_are_verified_before_restore_publication()
-> Result<()> {
	let mut f = Fixture::new().await?;
	let expected = populated(&f)?;
	let options = f.options("verified-companion");
	backup(&mut f.db, &options).await?;
	let path = options.output_dir.join("manifest.json");
	let original = fs::read(&path)?;
	let manifest: Value = serde_json::from_slice(&original)?;
	let target = IsolatedPostgres::start().await?;
	for case in 0..4 {
		let mut changed = manifest.clone();
		match case {
			0 => changed["format_version"] = serde_json::json!(4),
			1 => {
				changed.as_object_mut().unwrap().remove("companion");
			}
			2 => changed["companion"]["files"] = serde_json::json!(0),
			3 => {
				changed["companion"]["market_history"]["sha256"] =
					serde_json::json!("0".repeat(64));
			}
			_ => unreachable!(),
		}
		private::private_write(&path, &serde_json::to_vec(&changed)?)?;
		let database = target.create_database().await?;
		let mut db = database.connect().await?;
		let raw = target.root().join(format!("refused-companion-{case}"));
		ensure!(
			restore(
				&mut db,
				&RestoreOptions {
					further: Vec::new(),
					local: local(&target),
					bundle_dir: options.output_dir.clone(),
					archive_dir: raw.clone(),
					limits: BackupLimits::default()
				}
			)
			.await
			.is_err()
				&& !raw.exists()
		);
		let imported: bool =
			sqlx::query_scalar("SELECT pg_catalog.to_regnamespace('edda_commander') IS NOT NULL")
				.fetch_one(&mut db)
				.await?;
		ensure!(!imported, "invalid companion manifest imported SQL state");
	}
	private::private_write(&path, &original)?;
	let history = expected
		.keys()
		.find(|path| path.starts_with("companion/market-history/"))
		.unwrap();
	let mut wrong: Value = serde_json::from_slice(&expected[history])?;
	wrong["retention"] = serde_json::json!("latest_observed_version");
	put(&f, history, &wrong)?;
	let authorization = f.authorization.clone();
	f.refused("invalid-retained-market", &authorization).await?;
	target.assert_storage_bound()?;
	f.cluster.assert_storage_bound()?;
	Ok(())
}
