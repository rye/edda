use super::*;
use crate::{init, reporting};
use std::time::Duration;

#[test]
fn a_position_is_read_as_it_is_printed() {
	let key = (u64::MAX.to_string(), "7".to_owned());
	assert_eq!(body_key(&name(Some(&key))), Ok(key));
	assert!(body_key(&name(None)).is_ok());
	for invalid in ["", "7", "7:", ":7", "a:7", "1:-7", "1:2:3"] {
		assert!(body_key(invalid).is_err(), "{invalid}");
	}
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn stored_exobiology_scans_are_marked_in_resumable_steps() -> Result<()> {
	let pg = edda_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
	let database = pg.create_database().await?;
	let mut url = reqwest::Url::parse("postgresql:///postgres")?;
	url.set_path(database.name());
	url.query_pairs_mut()
		.append_pair("host", pg.socket_dir().to_str().context("socket path")?)
		.append_pair("port", &database.options().get_port().to_string())
		.append_pair("user", database.options().get_username());
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;

	let directory = tempfile::tempdir()?;
	let root = directory.path();
	init(root)?;
	let baseline = root.join("baseline.part");
	std::fs::write(&baseline, [])?;
	budget::configure(
		root,
		&budget::tests::anchor(1),
		vec![],
		0,
		Some(baseline),
		StorageLimit::default(),
	)?;
	let guard = ResourceGuard {
		no_skip_replays: false,
		root: root.into(),
		database_volume: None,
		reserve: 0,
		reporting: reporting::Config::default(),
		fence: None,
		hosted: false,
	};
	let run = |after: &str, limit| {
		let after = (!after.is_empty()).then(|| body_key(after).expect("a position"));
		replay_organic_footfall(root, Some(url.as_str()), after, limit, &guard)
	};
	let rows = |observed: &str| {
		format!(
			"INSERT INTO edda_galaxy.body_organic
			 SELECT {observed},{observed},'5',n,'$Species;','$Genus;',NULL FROM generate_series(1,1500) n"
		)
	};
	let marked = "SELECT count(*) FROM edda_galaxy.body_footfall WHERE footfalled";

	sqlx::raw_sql(sqlx::AssertSqlSafe(rows("now()-interval '1 day'")))
		.execute(&mut db)
		.await?;
	// Each run starts where the last one stopped, across a page boundary.
	assert_eq!(
		run("", 1_200).await?,
		json!({"bodies":1200,"marked":1200,"last":"5:1200","complete":false})
	);
	assert_eq!(
		run("5:1200", 1_000_000).await?,
		json!({"bodies":300,"marked":300,"last":"5:1500","complete":true})
	);
	let count: i64 = sqlx::query_scalar(marked).fetch_one(&mut db).await?;
	assert_eq!(count, 1500);
	assert_eq!(
		run("", 1_000_000).await?,
		json!({"bodies":1500,"marked":0,"last":"5:1500","complete":true})
	);
	assert_eq!(
		run("5:1500", 10).await?,
		json!({"bodies":0,"marked":0,"last":"5:1500","complete":true})
	);

	for (table, migration) in [("body_organic", "0067"), ("body_footfall", "0065")] {
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"DROP TABLE edda_galaxy.{table}"
		)))
		.execute(&mut db)
		.await?;
		let error = format!("{:#}", run("", 10).await.expect_err(table));
		assert!(error.contains(migration), "{error}");
	}
	Ok(())
}
