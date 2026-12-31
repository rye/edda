use super::*;

#[tokio::test]
async fn galaxy_pool_connection_options_preserve_defaults_and_accept_remote_endpoint() -> Result<()>
{
	let config = |host, port| GalaxyConfig {
		database: Some("galaxy warehouse"),
		user: Some("reader@fixture"),
		host,
		port,
		..Default::default()
	};
	assert!(GalaxyReader::new(GalaxyConfig::default())?.is_none());
	let baseline = PgConnectOptions::new();
	let local = GalaxyReader::new(config(None, None))?.unwrap();
	let local = local.pool.connect_options();
	assert_eq!(local.get_host(), baseline.get_host());
	assert_eq!(local.get_port(), baseline.get_port());
	assert_eq!(local.get_socket(), baseline.get_socket());

	let host_only = GalaxyReader::new(config(Some("db.example.invalid"), None))?.unwrap();
	assert_eq!(
		host_only.pool.connect_options().get_host(),
		"db.example.invalid"
	);
	assert_eq!(
		host_only.pool.connect_options().get_port(),
		baseline.get_port()
	);

	let port_only = GalaxyReader::new(config(None, Some(6543)))?.unwrap();
	assert_eq!(
		port_only.pool.connect_options().get_host(),
		baseline.get_host()
	);
	assert_eq!(port_only.pool.connect_options().get_port(), 6543);

	for allow_privileged_login in [false, true] {
		let remote = GalaxyReader::new(GalaxyConfig {
			allow_privileged_login,
			..config(Some("2001:db8::1"), Some(6543))
		})?
		.unwrap();
		let remote = remote.pool.connect_options();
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
async fn galaxy_pool_owner_login_requires_opt_in_and_rejects_writes() -> Result<()> {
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
		strict.pool.acquire().await,
		Err(sqlx::Error::PoolTimedOut)
	));
	strict.pool.close().await;

	let privileged = GalaxyReader::new(config(true))?.unwrap();
	let mut reader = privileged.pool.acquire().await?;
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
	privileged.pool.close().await;
	Ok(())
}

/// Accounts are a schema beside the galaxy, with a login of their own.
#[tokio::test]
#[ignore = "disposable PostgreSQL required"]
async fn galaxy_and_accounts_share_a_database_but_not_a_login() -> Result<()> {
	let mut database = edd_test_support::TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let logins = ["reader", "accounts"].map(|name| format!("{}_{name}", database.name()));
	database.register_role_cleanup(logins.to_vec())?;
	for login in &logins {
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {login} LOGIN")))
			.execute(&mut db)
			.await?;
		edd_galaxy::grant_reader(&mut db, login).await?;
	}
	let [reader, accounts] = &logins;
	let connect = |user| {
		GalaxyReader::new(GalaxyConfig {
			database: Some(database.name()),
			user: Some(user),
			..Default::default()
		})
	};
	let before = connect(reader)?.unwrap();
	let mut running = before.acquire().await?;

	edd_accounts::install(&mut db, accounts).await?;
	sqlx::query("SELECT count(*) FROM edda_galaxy.explorer_tile")
		.execute(&mut *running)
		.await?;
	drop(running);
	connect(reader)?.unwrap().acquire().await?;
	let refused = connect(accounts)?.unwrap().acquire().await.err();
	assert!(
		refused.is_some(),
		"a login that can write searched the galaxy"
	);

	// The dashboard asks for dumps, so it can share the login of the accounts only.
	edd_galaxy::grant_dashboard(&mut db, accounts).await?;
	connect(reader)?.unwrap().acquire().await?;
	edd_galaxy::grant_dashboard(&mut db, reader).await?;
	let refused = connect(reader)?.unwrap().acquire().await.err();
	assert!(
		refused.is_some(),
		"a login that asks for dumps searched the galaxy"
	);

	// An operator can allow one login for everything. Its searches still only read.
	let shared = GalaxyReader::new(GalaxyConfig {
		database: Some(database.name()),
		user: Some(accounts),
		allow_privileged_login: true,
		..Default::default()
	})?;
	let mut search = shared.unwrap().acquire().await?;
	sqlx::query("SELECT count(*) FROM edda_galaxy.explorer_tile")
		.execute(&mut *search)
		.await?;
	let refused = sqlx::query("INSERT INTO edd_account.account(email, name) VALUES ('a@b.c', 'A')")
		.execute(&mut *search)
		.await
		.unwrap_err();
	assert_eq!(
		refused.as_database_error().unwrap().code().as_deref(),
		Some("25006"),
		"a search can write"
	);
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
		&pool.pool,
		"-c edda.galaxy_layout=legacy -c work_mem=4MB -c default_transaction_read_only=on -c statement_timeout=5000 -c idle_in_transaction_session_timeout=10000 -c search_path=pg_catalog,public",
	);
}

#[test]
fn comparisons_refuse_a_login_that_can_write() {
	let config = GalaxyConfig {
		database: Some("fixture_galaxy"),
		user: Some("fixture_reader"),
		allow_privileged_login: true,
		..GalaxyConfig::default()
	};
	let refused = GalaxyReader::for_comparisons(config).err().unwrap();
	assert!(refused.to_string().contains("can only read"), "{refused}");
	let nothing = GalaxyReader::for_comparisons(GalaxyConfig::default());
	assert!(nothing.is_err(), "there is no galaxy to compare in");
}

#[tokio::test]
#[ignore = "disposable PostgreSQL required"]
async fn a_comparison_only_reads_and_leaves_no_session() -> Result<()> {
	let mut database = edd_test_support::TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let login = format!("{}_comparison", database.name());
	database.register_role_cleanup(vec![login.clone()])?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {login} LOGIN")))
		.execute(&mut db)
		.await?;
	edd_galaxy::grant_reader(&mut db, &login).await?;
	let config = GalaxyConfig {
		database: Some(database.name()),
		user: Some(&login),
		..GalaxyConfig::default()
	};
	let reader = GalaxyReader::for_comparisons(config)?;
	let mut session = reader.acquire().await?;
	let name: String = sqlx::query_scalar("SELECT current_setting('application_name')")
		.fetch_one(&mut *session)
		.await?;
	assert_eq!(name, COMPARISON);
	let refused = sqlx::query("CREATE TABLE public.written (id integer)")
		.execute(&mut *session)
		.await
		.unwrap_err();
	let code = refused
		.as_database_error()
		.and_then(sqlx::error::DatabaseError::code);
	assert_eq!(code.as_deref(), Some("25006"), "the session only reads");
	assert_eq!(reader.in_use(), 1);

	// The server ends a statement whose answer nobody waits for.
	let endless = sqlx::query("SELECT pg_sleep(4)").execute(&mut *session);
	tokio::time::timeout(Duration::from_millis(200), endless)
		.await
		.unwrap_err();
	drop(session);
	let start = std::time::Instant::now();
	while sqlx::query_scalar::<_, bool>(
		"SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname = current_database() \
		AND application_name = $1)",
	)
	.bind(COMPARISON)
	.fetch_one(&mut db)
	.await?
	{
		assert!(start.elapsed() < Duration::from_secs(3), "it still runs");
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	Ok(())
}
