use super::*;

#[test]
fn dashboard_database_options_keep_local_defaults_and_encode_remote_parts() -> Result<()> {
	let mut chosen = Options {
		database: Some("galaxy warehouse".into()),
		maintenance_user: Some("dash@fixture".into()),
		..Options::default()
	};
	let baseline = PgConnectOptions::new();
	let local = connect_options(&chosen)?.unwrap();
	assert_eq!(local.get_host(), baseline.get_host());
	assert_eq!(local.get_port(), baseline.get_port());
	assert_eq!(local.get_socket(), baseline.get_socket());

	chosen.database_host = Some("db.example.invalid".into());
	chosen.database_port = Some(6543);
	let remote = connect_options(&chosen)?.unwrap();
	assert_eq!(remote.get_host(), "db.example.invalid");
	assert_eq!(remote.get_port(), 6543);
	assert_eq!(remote.get_database(), Some("galaxy warehouse"));
	assert_eq!(remote.get_username(), "dash@fixture");
	assert_eq!(
		remote.get_application_name(),
		Some("edd-dashboard-maintenance")
	);
	assert_eq!(
		remote.get_options(),
		Some(
			"-c default_transaction_read_only=off -c statement_timeout=30000 -c lock_timeout=1000 -c idle_in_transaction_session_timeout=40000 -c search_path=pg_catalog,pg_temp"
		)
	);
	assert_eq!(
		options::remote_url(
			"dashboard",
			"galaxy warehouse",
			"dash@fixture",
			Some("db.example.invalid"),
			Some(6543)
		)?,
		"postgres:///?user=dash%40fixture&dbname=galaxy%20warehouse&host=db%2Eexample%2Einvalid&port=6543"
	);
	chosen.database_host = Some("2001:db8::1".into());
	assert_eq!(connect_options(&chosen)?.unwrap().get_host(), "2001:db8::1");
	chosen.database_host = Some("db.example.invalid?password=fixture".into());
	connect_options(&chosen).unwrap_err();
	chosen.database_host = None;
	chosen.maintenance_user = Some("dash:fixture".into());
	connect_options(&chosen).unwrap_err();
	chosen.maintenance_user = Some("dash".into());
	chosen.database = Some("galaxy password=fixture".into());
	connect_options(&chosen).unwrap_err();
	Ok(())
}
