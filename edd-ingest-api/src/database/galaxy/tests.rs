use super::*;

#[tokio::test]
async fn galaxy_pool_connection_options_preserve_defaults_and_accept_remote_endpoint()
-> anyhow::Result<()> {
	let config = |host, port| GalaxyConfig {
		database: Some("galaxy warehouse"),
		user: Some("reader@fixture"),
		host,
		port,
		..Default::default()
	};
	assert!(GalaxyReader::new(GalaxyConfig::default())?.is_none());
	let baseline = sqlx::postgres::PgConnectOptions::new();
	let local = GalaxyReader::new(config(None, None))?.unwrap();
	let local = local.0.connect_options();
	assert_eq!(local.get_host(), baseline.get_host());
	assert_eq!(local.get_port(), baseline.get_port());
	assert_eq!(local.get_socket(), baseline.get_socket());

	let host_only = GalaxyReader::new(config(Some("db.example.invalid"), None))?.unwrap();
	assert_eq!(
		host_only.0.connect_options().get_host(),
		"db.example.invalid"
	);
	assert_eq!(
		host_only.0.connect_options().get_port(),
		baseline.get_port()
	);

	let port_only = GalaxyReader::new(config(None, Some(6543)))?.unwrap();
	assert_eq!(
		port_only.0.connect_options().get_host(),
		baseline.get_host()
	);
	assert_eq!(port_only.0.connect_options().get_port(), 6543);

	for allow_privileged_login in [false, true] {
		let remote = GalaxyReader::new(GalaxyConfig {
			allow_privileged_login,
			..config(Some("2001:db8::1"), Some(6543))
		})?
		.unwrap();
		let remote = remote.0.connect_options();
		assert_eq!(remote.get_host(), "2001:db8::1");
		assert_eq!(remote.get_port(), 6543);
		assert_eq!(remote.get_database(), Some("galaxy warehouse"));
		assert_eq!(remote.get_username(), "reader@fixture");
	}
	for host in ["", "/tmp", "db.example.invalid?password=fixture"] {
		assert!(GalaxyReader::new(config(Some(host), None)).is_err());
	}
	assert!(GalaxyReader::new(config(None, Some(0))).is_err());
	Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL owner-login fixture"]
async fn galaxy_pool_owner_login_requires_opt_in_and_rejects_writes() -> anyhow::Result<()> {
	let database = edd_test_support::TestDatabase::create().await?;
	let mut owner = database.connect().await?;
	let login: String = sqlx::query_scalar(
		"SELECT current_user::text FROM pg_database WHERE datname = current_database()
		AND datdba = (SELECT oid FROM pg_roles WHERE rolname = current_user)",
	)
	.fetch_one(&mut owner)
	.await?;
	sqlx::query("CREATE TABLE public.owner_fixture (id integer)")
		.execute(&mut owner)
		.await?;
	let insert = "INSERT INTO public.owner_fixture VALUES (1)";
	sqlx::query(insert).execute(&mut owner).await?;

	let config = |allow_privileged_login| GalaxyConfig {
		database: Some(database.name()),
		user: Some(&login),
		allow_privileged_login,
		..Default::default()
	};
	let strict = GalaxyReader::new(config(false))?.unwrap();
	assert!(matches!(
		strict.0.acquire().await,
		Err(sqlx::Error::PoolTimedOut)
	));
	strict.0.close().await;

	let privileged = GalaxyReader::new(config(true))?.unwrap();
	let mut reader = privileged.0.acquire().await?;
	let settings: (String, String, String, String, String, String) = sqlx::query_as(
		"SELECT current_user::text, current_setting('default_transaction_read_only'),
		current_setting('statement_timeout'), current_setting('edda.galaxy_layout'),
		current_setting('work_mem'), current_setting('search_path')",
	)
	.fetch_one(&mut *reader)
	.await?;
	assert_eq!(
		settings,
		(
			login,
			"on".into(),
			"5s".into(),
			"legacy".into(),
			"4MB".into(),
			"pg_catalog,public".into(),
		)
	);
	let id: i32 = sqlx::query_scalar("SELECT id FROM public.owner_fixture")
		.fetch_one(&mut *reader)
		.await?;
	assert_eq!(id, 1);
	let write_error = sqlx::query(insert).execute(&mut *reader).await.unwrap_err();
	assert_eq!(
		write_error
			.as_database_error()
			.and_then(sqlx::error::DatabaseError::code)
			.as_deref(),
		Some("25006")
	);
	drop(reader);
	privileged.0.close().await;
	Ok(())
}

fn assert_lazy_pool(pool: &PgPool, gucs: &str) {
	let options = pool.connect_options();
	assert_eq!(options.get_database(), Some("fixture_galaxy"));
	assert_eq!(options.get_username(), "fixture_reader");
	assert_eq!(
		options.get_application_name(),
		Some("edd-api-galaxy-reader")
	);
	assert_eq!(options.get_options(), Some(gucs));
	assert_eq!(pool.options().get_max_connections(), 2);
	assert_eq!(pool.options().get_acquire_timeout(), Duration::from_secs(3));
	assert_eq!(pool.size(), 0);
}

#[tokio::test]
async fn legacy_galaxy_uses_the_lazy_public_reader_baseline() {
	let pool = GalaxyReader::new(GalaxyConfig {
		database: Some("fixture_galaxy"),
		user: Some("fixture_reader"),
		..GalaxyConfig::default()
	})
	.unwrap()
	.unwrap();
	assert_lazy_pool(
		&pool.0,
		"-c edda.galaxy_layout=legacy -c work_mem=4MB -c default_transaction_read_only=on -c statement_timeout=5000 -c idle_in_transaction_session_timeout=10000 -c search_path=pg_catalog,public",
	);
}
