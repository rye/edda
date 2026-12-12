use super::{PoolConfig, reader_pool};

#[tokio::test]
async fn galaxy_pool_connection_options_preserve_defaults_and_accept_remote_endpoint()
-> anyhow::Result<()> {
	let config = |host, port| PoolConfig {
		database: Some("galaxy warehouse"),
		user: Some("reader@fixture"),
		host,
		port,
		..Default::default()
	};
	assert!(reader_pool(PoolConfig::default())?.is_none());
	let baseline = sqlx::postgres::PgConnectOptions::new();
	let local = reader_pool(config(None, None))?.unwrap();
	let local = local.connect_options();
	assert_eq!(local.get_host(), baseline.get_host());
	assert_eq!(local.get_port(), baseline.get_port());
	assert_eq!(local.get_socket(), baseline.get_socket());

	let host_only = reader_pool(config(Some("db.example.invalid"), None))?.unwrap();
	assert_eq!(host_only.connect_options().get_host(), "db.example.invalid");
	assert_eq!(host_only.connect_options().get_port(), baseline.get_port());

	let port_only = reader_pool(config(None, Some(6543)))?.unwrap();
	assert_eq!(port_only.connect_options().get_host(), baseline.get_host());
	assert_eq!(port_only.connect_options().get_port(), 6543);

	for allow_privileged_login in [false, true] {
		let remote = reader_pool(PoolConfig {
			allow_privileged_login,
			..config(Some("2001:db8::1"), Some(6543))
		})?
		.unwrap();
		let remote = remote.connect_options();
		assert_eq!(remote.get_host(), "2001:db8::1");
		assert_eq!(remote.get_port(), 6543);
		assert_eq!(remote.get_database(), Some("galaxy warehouse"));
		assert_eq!(remote.get_username(), "reader@fixture");
	}
	assert!(
		reader_pool(PoolConfig {
			allow_privileged_login: true,
			ledger: Some("fixture-market-ledger.json".into()),
			..config(None, None)
		})
		.is_err()
	);

	for host in ["", "/tmp", "db.example.invalid?password=fixture"] {
		assert!(reader_pool(config(Some(host), None)).is_err());
	}
	assert!(reader_pool(config(None, Some(0))).is_err());
	Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL owner-login fixture; run with verify-postgres"]
async fn galaxy_pool_owner_login_requires_opt_in_and_rejects_writes() -> anyhow::Result<()> {
	let database = edda_test_support::TestDatabase::create().await?;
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

	let config = |allow_privileged_login| PoolConfig {
		database: Some(database.name()),
		user: Some(&login),
		allow_privileged_login,
		..Default::default()
	};
	let strict = reader_pool(config(false))?.unwrap();
	assert!(matches!(
		strict.acquire().await,
		Err(sqlx::Error::PoolTimedOut)
	));
	strict.close().await;

	let privileged = reader_pool(config(true))?.unwrap();
	let mut reader = privileged.acquire().await?;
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
	privileged.close().await;
	Ok(())
}
