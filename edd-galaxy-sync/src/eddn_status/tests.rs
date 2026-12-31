use super::*;

#[test]
fn host_keeps_only_the_first_lowercased_label() {
	assert_eq!(host_label("Pasiphae.example.ts.net"), "pasiphae");
	assert_eq!(host_label("pasiphae.local"), "pasiphae");
	assert_eq!(host_label("db-host"), "db-host");
	assert_eq!(host_label(""), "unknown-host");
	assert_eq!(host_label(".local"), "unknown-host");
}

#[test]
fn excerpts_keep_bounded_scalars_and_identity() {
	let long = "x".repeat(10_000);
	let mut message = Map::new();
	message.insert("event".into(), "FSDJump".into());
	message.insert("StarSystem".into(), long.clone().into());
	message.insert("StarPos".into(), json!([1.5, 2, -3]));
	message.insert("SystemAddress".into(), json!(10_477_373_803u64));
	message.insert("Factions".into(), json!([{"Name":"nested"}]));
	message.insert("k".repeat(80), "too long key".into());
	for n in 0..200 {
		message.insert(format!("Field{n}"), long.clone().into());
	}
	let envelope = json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
		"header":{"gameversion":"4.0.0.0","gatewayTimestamp":"2026-01-02T03:04:05.678Z","uploaderID":"private"},
		"message":message,
	});
	let observed = observe_envelope(Some(&envelope));
	let excerpt = &observed.excerpt;
	assert!(excerpt.to_string().len() <= EXCERPT_BYTES);
	assert_eq!(excerpt["message"]["StarPos"], json!([1.5, 2, -3]));
	assert_eq!(
		excerpt["message"]["SystemAddress"],
		json!(10_477_373_803u64)
	);
	assert_eq!(excerpt["message"]["event"], "FSDJump");
	assert!(excerpt["message"].get("Factions").is_none());
	assert!(excerpt["header"].get("uploaderID").is_none());
	assert_eq!(excerpt["header"]["gameversion"], "4.0.0.0");
	assert_eq!(observed.system.as_deref().map(str::len), Some(TEXT_BYTES));
	assert_eq!(
		observed.gateway_at.map(|at| at.timestamp()),
		Some(1_767_323_045)
	);
	assert_eq!(truncate("é", 1), "");
	let empty = observe_envelope(None);
	assert!(empty.schema.is_none() && empty.excerpt["message"] == json!({}));
}

/// Values PostgreSQL rejects (U+0000) or expands (exponent numbers).
fn hostile_envelope() -> Value {
	let mut message = Map::new();
	message.insert("event".into(), "FSD\u{0}Jump".into());
	message.insert("StarSystem".into(), "Sol\u{0}".into());
	message.insert("Key\u{0}".into(), true.into());
	message.insert("StarPos".into(), json!([0.0, 1e300, 0.0]));
	message.insert("Huge".into(), json!(1e300));
	message.insert("Tiny".into(), json!(-1e-300));
	message.insert("SystemAddress".into(), json!(10_477_373_803u64));
	for n in 0..2_000 {
		message.insert(format!("N{n}"), json!(1.5e300));
	}
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1\u{0}",
		"header":{"softwareName":"\u{0}\u{0}","gameversion":"4.0\u{0}"},
		"message":message,
	})
}

#[test]
fn excerpts_and_reports_strip_nul_and_drop_exponent_numbers() {
	let observed = observe_envelope(Some(&hostile_envelope()));
	let text = observed.excerpt.to_string();
	assert!(!text.contains("\\u0000"));
	assert!(!text.contains("e300") && !text.contains("e-300"));
	assert_eq!(observed.excerpt["message"]["event"], "FSDJump");
	assert_eq!(observed.excerpt["message"]["Key"], true);
	assert_eq!(observed.excerpt["header"]["gameversion"], "4.0");
	assert!(observed.excerpt["header"].get("softwareName").is_none());
	assert!(observed.excerpt["message"].get("StarPos").is_none());
	assert!(observed.excerpt["message"].get("Huge").is_none());
	assert_eq!(observed.system.as_deref(), Some("Sol"));
	assert_eq!(
		observed.schema.as_deref(),
		Some("https://eddn.edcd.io/schemas/journal/1")
	);
	let report = bounded_report(&json!({
		"sequence":1, "classification":"rej\u{0}ected", "value":1e300, "items":[1, 2e-300],
		"k\u{0}":"v\u{0}",
	}));
	assert_eq!(
		report,
		json!({"sequence":1,"classification":"rejected","value":null,"items":[1,null],"k":"v"})
	);
	assert_eq!(classification(&report), "rejected");
	assert_eq!(strip_nul(&worker_host()).len(), worker_host().len());
}

#[test]
fn reports_classify_every_outcome_shape_and_stay_bounded() {
	let selected =
		json!({"sequence":1,"report":{"scope":"selected","report":{"classification":"applied"}}});
	let outside =
		json!({"sequence":2,"report":{"scope":"outside","classification":"ignored_outside_scope"}});
	let rejected = json!({"sequence":3,"classification":"rejected","error":"x".repeat(9000)});
	assert_eq!(classification(&selected), "applied");
	assert_eq!(classification(&outside), "ignored_outside_scope");
	assert_eq!(classification(&json!({})), "unknown");
	let bounded = bounded_report(&rejected);
	assert_eq!(bounded["truncated"], true);
	assert_eq!(bounded["classification"], "rejected");
	assert_eq!(bounded["sequence"], 3);
	assert_eq!(bounded_report(&selected), selected);
}

#[test]
fn memory_keeps_the_newest_outcomes_and_restarts_after_a_replay() {
	let d = tempfile::tempdir().unwrap();
	let mut publisher = Publisher::new(d.path(), "scope".into());
	for n in 1..=RECENT_OUTCOMES + 10 {
		publisher.observe(n, observe_envelope(None), &json!({"sequence":n}));
	}
	assert_eq!(publisher.recent.len() as u64, RECENT_OUTCOMES);
	assert_eq!(publisher.recent.front().map(|o| o.sequence), Some(11));
	publisher.observe(5, observe_envelope(None), &json!({"sequence":5}));
	assert_eq!(publisher.recent.len(), 1);
}

/// Owns its disposable database lifecycle; never reads `DATABASE_URL`.
#[cfg(unix)]
#[tokio::test]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn hostile_outcomes_are_stored_or_dropped_without_blocking_status() -> anyhow::Result<()> {
	let pg = edd_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let spool = tempfile::tempdir()?;
	std::fs::write(
		spool.path().join("listener.json"),
		"{\"note\":\"a\\u0000b\",\"big\":1e300,\"dropped\":3}",
	)?;
	let mut publisher = Publisher::new(spool.path(), "scope".into());
	let host = publisher.host.clone();
	let root = publisher.root.clone().unwrap();
	// NUL strings and exponent numbers in envelopes and reports are stored.
	for n in 1..=3 {
		publisher.observe(
			n,
			observe_envelope(Some(&hostile_envelope())),
			&json!({"sequence":n,"classification":"rejected","error":"bad\u{0}","value":1e300}),
		);
	}
	publisher.publish(&mut db, 3, |_| (5, None)).await;
	assert!(publisher.retry_at.is_none() && publisher.recent.is_empty());
	let (ack, captured, listener): (i64, i64, Value) = sqlx::query_as(
		"SELECT ack, captured_through, listener FROM edda_galaxy.eddn_worker_status
		WHERE host = $1 AND root = $2",
	)
	.bind(&host)
	.bind(&root)
	.fetch_one(&mut db)
	.await?;
	assert_eq!((ack, captured), (3, 5));
	assert_eq!(listener, json!({"note":"ab","big":null,"dropped":3}));
	let stored: Vec<(i64, String, Option<String>, Value)> = sqlx::query_as(
		"SELECT sequence, classification, system_name, excerpt FROM edda_galaxy.eddn_recent_outcome
		WHERE host = $1 AND root = $2 ORDER BY sequence",
	)
	.bind(&host)
	.bind(&root)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(stored.len(), 3);
	assert_eq!(stored[0].1, "rejected");
	assert_eq!(stored[0].2.as_deref(), Some("Sol"));
	assert_eq!(stored[0].3["message"]["event"], "FSDJump");
	let longest: i32 = sqlx::query_scalar(
		"SELECT max(octet_length(excerpt::text)) FROM edda_galaxy.eddn_recent_outcome",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(usize::try_from(longest)? < 16 * 1024);

	// An outcome the database still refuses is dropped once; the status
	// row is written without it and later outcomes are unaffected.
	let mut poisoned = observe_envelope(None);
	poisoned.excerpt = json!({"excerpt":true,"message":{"event":"a\u{0}b"}});
	publisher.recent.push_back(Outcome {
		sequence: 4,
		recorded_at: Utc::now(),
		classification: "applied".into(),
		report: json!({}),
		observed: poisoned,
	});
	publisher.observe(5, observe_envelope(None), &json!({"sequence":5}));
	publisher.publish(&mut db, 5, |_| (5, None)).await;
	assert!(publisher.retry_at.is_none() && publisher.recent.is_empty());
	let (ack, rows): (i64, i64) = sqlx::query_as(
		"SELECT s.ack, (SELECT count(*) FROM edda_galaxy.eddn_recent_outcome o
			WHERE o.host = s.host AND o.root = s.root)
		FROM edda_galaxy.eddn_worker_status s WHERE host = $1 AND root = $2",
	)
	.bind(&host)
	.bind(&root)
	.fetch_one(&mut db)
	.await?;
	assert_eq!((ack, rows), (5, 3));
	publisher.observe(6, observe_envelope(None), &json!({"sequence":6}));
	publisher.publish(&mut db, 6, |_| (6, None)).await;
	let newest: i64 = sqlx::query_scalar(
		"SELECT max(sequence) FROM edda_galaxy.eddn_recent_outcome \
		WHERE host = $1 AND root = $2",
	)
	.bind(&host)
	.bind(&root)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(newest, 6);
	Ok(())
}
