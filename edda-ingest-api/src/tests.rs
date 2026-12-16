use super::*;
use crate::legacy::{atomic_write, atomic_write_new};
use crate::routes::{
	EventQuery, body_context, coarse_interest, context, event_filter, events, receive_event,
};
use axum::{
	Json,
	extract::{Query, State},
	http::{HeaderMap, StatusCode},
};
use edda_commander::StoredRecord;
use edda_domain::CommanderId;
use edda_domain::PositionLy;
use edda_events::Hub;
use edda_events::JournalEvent;
use edda_journal_archive::ArchiveBatch as StoredBatch;
use edda_journal_protocol::event_id;
use edda_journal_protocol::{JournalBatch, JournalRecord};
use serde_json::json;
use std::{
	fs::{self, OpenOptions},
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
	time::Duration,
};
use uuid::Uuid;
pub(super) struct Temp(pub(super) PathBuf);
impl Temp {
	pub(super) fn new() -> Self {
		let p = std::env::temp_dir().join(format!("edda-server-test-{}", Uuid::new_v4()));
		fs::create_dir_all(&p).unwrap();
		Self(p)
	}
}
impl Drop for Temp {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}
fn rec(sequence: u64, line: &str) -> JournalRecord {
	let raw_line = format!("{line}\n");
	let file_id = "file-a".to_owned();
	let byte_offset = sequence * 100;
	JournalRecord {
		sequence,
		event_id: event_id(&file_id, byte_offset, &raw_line),
		file_id,
		byte_offset,
		raw_line,
	}
}
fn batch(records: Vec<JournalRecord>) -> JournalBatch {
	JournalBatch {
		schema_version: 1,
		collector_id: "collector".into(),
		stream_id: "stream".into(),
		batch_id: Uuid::new_v4().to_string(),
		records,
	}
}

#[test]
fn authority_preparation_between_preflight_and_lock_refuses_legacy_open() {
	let temp = Temp::new();
	drop(Store::open(temp.0.clone(), "synthetic".into()).unwrap());
	let raw = temp.0.join("records/00000000000000000001.json");
	fs::write(&raw, b"synthetic retained raw").unwrap();
	let result = Store::open_with_preflight(temp.0.clone(), "synthetic".into(), || {
		// A separate authority preparer interleaves after legacy preflight,
		// owns the real store lock, publishes its marker, then releases it.
		let lock = OpenOptions::new()
			.read(true)
			.write(true)
			.open(temp.0.join("store.lock"))?;
		lock.try_lock()?;
		atomic_write_new(
			&temp.0.join(".commander-authority"),
			br#"{"synthetic":"prepared"}"#,
		)?;
		drop(lock);
		Ok(())
	});
	assert!(result.is_err());
	assert_eq!(fs::read(raw).unwrap(), b"synthetic retained raw");
	assert_eq!(
		fs::read(temp.0.join(".commander-authority")).unwrap(),
		br#"{"synthetic":"prepared"}"#
	);
}
#[test]
fn incomplete_restore_marker_refuses_store_open_without_touching_raw() {
	let temp = Temp::new();
	fs::write(
		temp.0.join(".restore-incomplete"),
		b"synthetic interrupted restore\n",
	)
	.unwrap();
	let Err(error) = Store::open(temp.0.clone(), "synthetic".into()) else {
		panic!("incomplete restore opened");
	};
	assert!(error.to_string().contains("restore archive is incomplete"));
	assert!(!temp.0.join("records").exists());
	assert!(!temp.0.join("batches").exists());
	assert!(!temp.0.join("processing.jsonl").exists());
	assert!(temp.0.join(".restore-incomplete").exists());
}

#[cfg(unix)]
#[test]
fn immutable_raw_publication_never_replaces_existing_files_or_symlinks() {
	let temp = Temp::new();
	let raw = temp.0.join("immutable.json");
	atomic_write_new(&raw, b"original raw").unwrap();
	assert!(atomic_write_new(&raw, b"replacement raw").is_err());
	assert_eq!(fs::read(&raw).unwrap(), b"original raw");
	let link = temp.0.join("dangling.json");
	std::os::unix::fs::symlink("missing-original", &link).unwrap();
	assert!(atomic_write_new(&link, b"replacement raw").is_err());
	assert_eq!(fs::read_link(link).unwrap(), Path::new("missing-original"));
	// Derived processing metadata intentionally permits replacement.
	let derived = temp.0.join("processing.jsonl");
	atomic_write(&derived, b"old derived").unwrap();
	atomic_write(&derived, b"rebuilt derived").unwrap();
	assert_eq!(fs::read(derived).unwrap(), b"rebuilt derived");
}

#[test]
fn audience_configuration_rejects_reused_malformed_or_unbounded_credentials() {
	let collector = "synthetic-collector-audience-token";
	let reader = "synthetic-reader-audience-token";
	assert!(
		Credentials::new(
			collector,
			reader,
			Some("synthetic-interest-audience-token"),
			false
		)
		.is_ok()
	);
	assert!(Credentials::new(collector, collector, None, false).is_err());
	assert!(
		Credentials::new(collector, collector, None, true)
			.unwrap()
			.legacy_shared
	);
	for interest in [collector, reader] {
		assert!(Credentials::new(collector, reader, Some(interest), true).is_err());
	}
	for invalid in [
		"short".into(),
		"x".repeat(4097),
		"synthetic-reader-with\nnewline".into(),
		"synthetic-reader-with a space".into(),
	] {
		assert!(Credentials::new(collector, &invalid, None, false).is_err());
	}
}

#[test]
fn scan_index_tracks_processed_prefix_and_rebuilds_after_reopening_archive() {
	let temp = Temp::new();
	let scan = rec(
		2,
		r#"{"event":"Scan","SystemAddress":18446744073709551615,"BodyID":1}"#,
	);
	let keys = [(u64::MAX, 1), (10, 1)];
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	store.ingest(batch(vec![scan])).unwrap();
	let behind_gap =
		store
			.journal_indexes
			.scan_evidence(&keys, store.received_through, store.has_gaps());
	assert_eq!(behind_gap["coverage"]["processed_through"], "0");
	assert_eq!(behind_gap["coverage"]["transport_gap"], true);
	assert_eq!(behind_gap["bodies"][0]["status"], "unknown");

	store
		.ingest(batch(vec![rec(
			1,
			r#"{"event":"Location","SystemAddress":10}"#,
		)]))
		.unwrap();
	let processed =
		store
			.journal_indexes
			.scan_evidence(&keys, store.received_through, store.has_gaps());
	assert_eq!(processed["coverage"]["processed_through"], "2");
	assert_eq!(processed["bodies"][0]["status"], "scanned");
	assert_eq!(
		processed["bodies"][1]["status"],
		"not_observed_in_imported_journals"
	);

	drop(store);
	let reopened = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(
		reopened.journal_indexes.scan_evidence(
			&keys,
			reopened.received_through,
			reopened.has_gaps()
		),
		processed
	);
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn router_enforces_collector_reader_and_interest_audiences() {
	use axum::{body::Body, http::Request};
	use tower::ServiceExt;
	let temp = Temp::new();
	let store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			Some("synthetic-interest-audience-token"),
			false,
		)
		.unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(0),
		shutdown,
	};
	let router = router(app.clone());
	for (token, expected) in [
		(None, StatusCode::UNAUTHORIZED),
		(
			Some("synthetic-collector-audience-token"),
			StatusCode::UNAUTHORIZED,
		),
		(
			Some("synthetic-interest-audience-token"),
			StatusCode::UNAUTHORIZED,
		),
		(
			Some("synthetic-reader-audience-token"),
			StatusCode::NO_CONTENT,
		),
	] {
		let mut request = Request::head("/health/reader");
		if let Some(token) = token {
			request = request.header("authorization", format!("Bearer {token}"));
		}
		let response = router
			.clone()
			.oneshot(request.body(Body::empty()).unwrap())
			.await
			.unwrap();
		assert_eq!(response.status(), expected);
		assert!(
			axum::body::to_bytes(response.into_body(), 0)
				.await
				.unwrap()
				.is_empty()
		);
	}
	let payload = serde_json::to_vec(&batch(vec![rec(
		1,
		r#"{"event":"Location","StarPos":[1,2,3],"SystemAddress":42}"#,
	)]))
	.unwrap();
	for token in [
		None,
		Some("synthetic-reader-audience-token"),
		Some("synthetic-interest-audience-token"),
	] {
		let mut request =
			Request::post("/v1/collector/events").header("content-type", "application/json");
		if let Some(token) = token {
			request = request.header("authorization", format!("Bearer {token}"));
		}
		assert_eq!(
			router
				.clone()
				.oneshot(request.body(Body::from(payload.clone())).unwrap())
				.await
				.unwrap()
				.status(),
			StatusCode::UNAUTHORIZED
		);
	}
	assert_eq!(
		app.store.lock().unwrap().received_through,
		0,
		"wrong audience changed durable input"
	);
	let write = Request::post("/v1/collector/events")
		.header("content-type", "application/json")
		.header("authorization", "Bearer synthetic-collector-audience-token")
		.body(Body::from(payload))
		.unwrap();
	assert_eq!(
		router.clone().oneshot(write).await.unwrap().status(),
		StatusCode::OK
	);
	for path in [
		"/v1/commander/context",
		"/v1/commander/inventory",
		"/v1/commander/body-context",
		"/v1/commander/body-scans?bodies=42%3A1%2C18446744073709551615%3A1",
		"/v1/commander/opportunities",
		"/v1/commander/unsold-data",
		"/v1/commander/ships",
		"/v1/commander/missions",
		"/v1/commander/events",
	] {
		for (token, expected) in [
			(None, StatusCode::UNAUTHORIZED),
			(
				Some("synthetic-collector-audience-token"),
				StatusCode::UNAUTHORIZED,
			),
			(
				Some("synthetic-interest-audience-token"),
				StatusCode::UNAUTHORIZED,
			),
			(Some("synthetic-reader-audience-token"), StatusCode::OK),
		] {
			let mut request = Request::get(path);
			if let Some(token) = token {
				request = request.header("authorization", format!("Bearer {token}"));
			}
			assert_eq!(
				router
					.clone()
					.oneshot(request.body(Body::empty()).unwrap())
					.await
					.unwrap()
					.status(),
				expected,
				"audience mismatch for {path}"
			);
		}
	}
	for (token, expected) in [
		(None, StatusCode::UNAUTHORIZED),
		(
			Some("synthetic-collector-audience-token"),
			StatusCode::UNAUTHORIZED,
		),
		(
			Some("synthetic-reader-audience-token"),
			StatusCode::UNAUTHORIZED,
		),
		(Some("synthetic-interest-audience-token"), StatusCode::OK),
	] {
		let mut request = Request::get("/internal/v1/commander-interest");
		if let Some(token) = token {
			request = request.header("authorization", format!("Bearer {token}"));
		}
		assert_eq!(
			router
				.clone()
				.oneshot(request.body(Body::empty()).unwrap())
				.await
				.unwrap()
				.status(),
			expected
		);
	}
	let body_scans = |path| {
		Request::get(path)
			.header("authorization", "Bearer synthetic-reader-audience-token")
			.body(Body::empty())
			.unwrap()
	};
	let scan_path = "/v1/commander/body-scans?bodies=42%3A1%2C18446744073709551615%3A1";
	let response = router.clone().oneshot(body_scans(scan_path)).await.unwrap();
	let bytes = axum::body::to_bytes(response.into_body(), 4096)
		.await
		.unwrap();
	let scan: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
	assert_eq!(scan["coverage"]["processed_through"], "1");
	assert_eq!(
		scan["bodies"][0]["status"],
		"not_observed_in_imported_journals"
	);
	assert_eq!(scan["bodies"][1]["system_address"], u64::MAX.to_string());
	assert_eq!(app.store.lock().unwrap().received_through, 1);
	let invalid = "/v1/commander/body-scans?bodies=42%3A%2B1";
	assert_eq!(
		router
			.clone()
			.oneshot(body_scans(invalid))
			.await
			.unwrap()
			.status(),
		StatusCode::BAD_REQUEST
	);
	// A received record has yet to be included in the processed view.
	app.store.lock().unwrap().received_through = 2;
	assert_eq!(
		router
			.clone()
			.oneshot(body_scans(scan_path))
			.await
			.unwrap()
			.status(),
		StatusCode::SERVICE_UNAVAILABLE
	);
	app.store.lock().unwrap().received_through = 1;
	for path in ["/health/live", "/health/ready"] {
		assert_eq!(
			router
				.clone()
				.oneshot(Request::get(path).body(Body::empty()).unwrap())
				.await
				.unwrap()
				.status(),
			StatusCode::OK
		);
	}
}

#[tokio::test]
async fn coarse_interest_has_independent_scope_and_replays_confirmed_prefix() {
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	store.ingest(batch(vec![
            rec(1,r#"{"event":"Location","StarSystem":"Private Name","SystemAddress":99,"StarPos":[1,2,3],"timestamp":"2000-01-01T00:00:00Z"}"#),
            rec(2,r#"{"event":"FSDTarget","Name":"Planned Secret","StarPos":[999,999,999]}"#),
            rec(3,r#"{"event":"Materials","Raw":[{"Name":"polonium","Count":7}]}"#),
        ])).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let mut app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-transport-test-token",
			"synthetic-main-private-token",
			Some("synthetic-cache-interest-token"),
			false,
		)
		.unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(3),
		shutdown,
	};
	let mut main = HeaderMap::new();
	main.insert(
		"authorization",
		"Bearer synthetic-main-private-token".parse().unwrap(),
	);
	assert_eq!(
		coarse_interest(State(app.clone()), main)
			.await
			.err()
			.unwrap()
			.0,
		StatusCode::UNAUTHORIZED
	);
	let mut headers = HeaderMap::new();
	headers.insert(
		"authorization",
		"Bearer synthetic-cache-interest-token".parse().unwrap(),
	);
	assert_eq!(
		context(State(app.clone()), headers.clone())
			.await
			.err()
			.unwrap()
			.0,
		StatusCode::UNAUTHORIZED
	);
	let Json(value) = coarse_interest(State(app.clone()), headers.clone())
		.await
		.unwrap();
	assert_eq!(
		value.confirmed_position,
		Some(PositionLy {
			x: 1.0,
			y: 2.0,
			z: 3.0
		})
	);
	assert_eq!(value.source_revision, 3);
	assert_eq!(value.observed_at.as_deref(), Some("2000-01-01T00:00:00Z"));
	let raw = serde_json::to_string(&value).unwrap();
	assert!(
		!raw.contains("Private Name")
			&& !raw.contains("Planned Secret")
			&& !raw.contains("polonium")
			&& !raw.contains("system_address")
	);
	app.store.lock().unwrap().failed = true;
	assert_eq!(
		app.interest().await.unwrap_err().code,
		"store_restart_required"
	);
	assert_eq!(
		coarse_interest(State(app.clone()), headers.clone())
			.await
			.err()
			.unwrap()
			.0,
		StatusCode::SERVICE_UNAVAILABLE
	);
	drop(app.store);
	app.store = Arc::new(Mutex::new(
		Store::open(temp.0.clone(), "collector".into()).unwrap(),
	))
	.into();
	let Json(replayed) = coarse_interest(State(app.clone()), headers.clone())
		.await
		.unwrap();
	assert_eq!(value, replayed);
	app.credentials.interest = None;
	assert_eq!(
		coarse_interest(State(app), headers).await.err().unwrap().0,
		StatusCode::UNAUTHORIZED
	);
}

#[tokio::test]
async fn coarse_interest_filesystem_replay_matches_sql_view_rows() {
	use crate::sql_backend::{InterestRow, interest_from_row};

	let temp = Temp::new();
	let open = || Store::open(temp.0.clone(), "collector".into()).unwrap();
	let mut store = open();
	store.ingest(batch(vec![])).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let mut app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-transport-test-token",
			"synthetic-main-private-token",
			None,
			false,
		)
		.unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(3),
		shutdown,
	};
	let location = r#"{"event":"Location","StarPos":[1,0,-3],"timestamp":"2000-01-01T00:00:00Z"}"#;
	let target = r#"{"event":"FSDTarget","StarPos":[9,9,9]}"#;
	let arrival = r#"{"event":"FSDJump","StarPos":[0,0,0],"timestamp":""}"#;
	let observed_at = Some("2000-01-01T00:00:00Z");
	let generation = "a".repeat(64);
	// Hand-written SQL rows verify the read mapper alongside filesystem replay; the SQL reducer never runs here.
	for (records, revision, position, observed_at, received_at, gap) in [
		(vec![], "0", None, None, None, false),
		(
			vec![(1, location, 123), (3, target, 124)],
			"1",
			Some([1.0, 0.0, -3.0]),
			observed_at,
			Some("123"),
			true,
		),
		(
			vec![(2, target, 125)],
			"3",
			Some([1.0, 0.0, -3.0]),
			observed_at,
			Some("123"),
			false,
		),
		(
			vec![(4, arrival, 0)],
			"4",
			Some([0.0; 3]),
			Some(""),
			Some("0"),
			false,
		),
	] {
		for (sequence, line, received_at_unix) in records {
			let path = app.store.lock().unwrap().record_path(sequence);
			let stored = StoredRecord {
				record: rec(sequence, line),
				received_at_unix,
			};
			atomic_write_new(&path, &serde_json::to_vec(&stored).unwrap()).unwrap();
		}
		drop(app.store);
		app.store = Arc::new(Mutex::new(open())).into();
		let mut filesystem = app.interest().await.unwrap();
		let sql = interest_from_row(
			Some(InterestRow {
				commander_id: "synthetic".into(),
				source_generation: generation.clone(),
				source_revision: revision.into(),
				confirmed_position: position.map(Vec::from),
				observed_at: observed_at.map(str::to_owned),
				received_at_unix: received_at.map(str::to_owned),
				transport_gap: gap,
			}),
			&app.commander_id,
		)
		.unwrap();
		assert_eq!(filesystem.source_revision.to_string(), revision);
		assert_eq!(
			filesystem.confirmed_position,
			position.map(|[x, y, z]| PositionLy { x, y, z })
		);
		assert_eq!(filesystem.observed_at.as_deref(), observed_at);
		assert_eq!(
			filesystem.received_at_unix,
			received_at.map(|value| value.parse().unwrap())
		);
		assert_eq!(filesystem.transport_gap, gap);
		assert_ne!(filesystem.source_generation, sql.source_generation);
		filesystem
			.source_generation
			.clone_from(&sql.source_generation);
		assert_eq!(filesystem, sql);
	}
}

#[test]
fn coarse_interest_sql_distinguishes_unlocated_unavailable_and_invalid() {
	use crate::sql_backend::{InterestRow, interest_from_row};

	let commander = CommanderId::new("synthetic").unwrap();
	let unlocated = || InterestRow {
		commander_id: "synthetic".into(),
		source_generation: "a".repeat(64),
		source_revision: "0".into(),
		confirmed_position: None,
		observed_at: None,
		received_at_unix: None,
		transport_gap: false,
	};
	let interest = interest_from_row(Some(unlocated()), &commander).unwrap();
	assert_eq!(interest.confirmed_position, None);
	assert_eq!(interest.source_revision, 0);
	let missing = interest_from_row(None, &commander).unwrap_err();
	assert_eq!(missing.code, "commander_interest_unavailable");
	assert!(matches!(
		missing.kind,
		crate::failure::FailureKind::Unavailable
	));
	for invalid in [
		InterestRow {
			received_at_unix: Some("0".into()),
			..unlocated()
		},
		InterestRow {
			confirmed_position: Some(vec![]),
			..unlocated()
		},
		InterestRow {
			commander_id: "other".into(),
			..unlocated()
		},
	] {
		let invalid = interest_from_row(Some(invalid), &commander).unwrap_err();
		assert_eq!(invalid.code, "commander_interest_invalid");
		assert!(matches!(
			invalid.kind,
			crate::failure::FailureKind::Unavailable
		));
	}
}

#[tokio::test]
async fn body_context_is_authenticated_and_rebuilt_from_durable_archive() {
	let temp = Temp::new();
	let before = {
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		store.ingest(batch(vec![
                rec(1, r#"{"event":"Location","SystemAddress":10,"StarSystem":"Synthetic","StarPos":[0,0,0]}"#),
                rec(2, r#"{"event":"Scan","SystemAddress":10,"BodyID":15,"BodyName":"Synthetic c","Landable":true}"#),
                rec(3, r#"{"event":"ApproachBody","SystemAddress":10,"BodyID":15,"Body":"Synthetic c"}"#),
                rec(4, r#"{"event":"SAASignalsFound","SystemAddress":10,"BodyID":15,"Signals":[{"Type":"$SAA_SignalType_Human;","Count":1}]}"#),
            ])).unwrap();
		store.projection.body_context.snapshot()
	};
	let store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(store.projection.body_context.snapshot(), before);
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-transport-test-token",
			"synthetic-body-private-reader-token",
			None,
			false,
		)
		.unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(8),
		shutdown,
	};
	assert_eq!(
		body_context(State(app.clone()), HeaderMap::new())
			.await
			.err()
			.unwrap()
			.0,
		StatusCode::UNAUTHORIZED
	);
	let mut headers = HeaderMap::new();
	headers.insert(
		"authorization",
		"Bearer synthetic-body-private-reader-token"
			.parse()
			.unwrap(),
	);
	let Json(snapshot) = body_context(State(app.clone()), headers.clone())
		.await
		.unwrap();
	assert_eq!(snapshot["processed_through"], 4);
	assert_eq!(snapshot["current_body"]["basis"], "approach");
	assert_eq!(
		snapshot["current_body"]["dossier"]["scan"]["landable"],
		true
	);
	assert_eq!(
		snapshot["current_body"]["dossier"]["signal_reports"][0]["signals"][0]["category"],
		"human"
	);
	assert_eq!(snapshot["selected_target"]["status"], "unsupported");
	app.store
		.lock()
		.unwrap()
		.ingest(batch(vec![rec(5, r#"{"event":"LeaveBody"}"#)]))
		.unwrap();
	let Json(left) = body_context(State(app.clone()), headers.clone())
		.await
		.unwrap();
	assert!(left["current_body"].is_null());
	assert_eq!(left["last_scanned_body"]["body_id"], 15);
	app.store.lock().unwrap().failed = true;
	assert_eq!(
		body_context(State(app), headers).await.err().unwrap().0,
		StatusCode::SERVICE_UNAVAILABLE
	);
}

#[test]
fn event_type_filters_are_bounded_and_literal() {
	assert_eq!(event_filter(None).unwrap(), [] as [std::string::String; 0]);
	assert_eq!(
		event_filter(Some("")).unwrap(),
		[] as [std::string::String; 0]
	);
	assert_eq!(
		event_filter(Some("Bounty,CommitCrime,Bounty")).unwrap(),
		vec!["Bounty", "CommitCrime"]
	);
	for invalid in [
		"Bounty,,Scan",
		"bad,name!",
		" Scan",
		"a\nb",
		&"x".repeat(65),
	] {
		assert!(event_filter(Some(invalid)).is_err());
	}
	assert!(event_filter(Some(&vec!["Bounty"; 65].join(","))).is_err());
}

#[tokio::test]
async fn sse_requires_auth_valid_filters_and_a_subscriber_slot() {
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let hub = Hub::new(0);
	store.attach_hub(hub.clone());
	let (_shutdown_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		hub: hub.clone(),
		shutdown,
		credentials: Credentials::new(
			"synthetic-transport-test-token",
			"synthetic-private-test-token",
			None,
			false,
		)
		.unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
	};
	assert_eq!(
		events(
			State(app.clone()),
			HeaderMap::new(),
			Query(EventQuery::default())
		)
		.await
		.err()
		.unwrap()
		.0,
		StatusCode::UNAUTHORIZED
	);
	let mut headers = HeaderMap::new();
	headers.insert(
		"authorization",
		"Bearer synthetic-private-test-token".parse().unwrap(),
	);
	let mut resume_headers = headers.clone();
	resume_headers.insert("last-event-id", "10".parse().unwrap());
	let replay = events(
		State(app.clone()),
		resume_headers,
		Query(EventQuery::default()),
	)
	.await
	.err()
	.unwrap();
	assert_eq!(replay.0, StatusCode::BAD_REQUEST);
	assert_eq!(replay.1.0["error"], json!("replay_not_supported"));
	assert_eq!(
		events(
			State(app.clone()),
			headers.clone(),
			Query(EventQuery {
				types: Some("bad name".into())
			})
		)
		.await
		.err()
		.unwrap()
		.0,
		StatusCode::BAD_REQUEST
	);
	let subscriptions = (0..edda_events::MAX_SUBSCRIBERS)
		.map(|_| hub.subscribe(Vec::new(), 1).unwrap())
		.collect::<Vec<_>>();
	assert_eq!(
		events(
			State(app.clone()),
			headers.clone(),
			Query(EventQuery::default())
		)
		.await
		.err()
		.unwrap()
		.0,
		StatusCode::TOO_MANY_REQUESTS
	);
	drop(subscriptions);
	assert!(
		events(
			State(app),
			headers,
			Query(EventQuery {
				types: Some("Bounty".into())
			})
		)
		.await
		.is_ok()
	);
}

#[tokio::test]
async fn shutdown_closes_an_idle_sse_subscription_without_a_hub_event() {
	let hub = Hub::new(0);
	let mut subscription = hub.subscribe(Vec::new(), 1).unwrap();
	subscription.recv().await; // drain Ready; the feed now has nothing to send
	let (sender, mut shutdown) = tokio::sync::watch::channel(false);
	let waiting =
		tokio::spawn(async move { receive_event(&mut subscription, &mut shutdown).await });
	tokio::task::yield_now().await;
	sender.send_replace(true);
	assert!(
		tokio::time::timeout(Duration::from_secs(1), waiting)
			.await
			.unwrap()
			.unwrap()
			.is_none()
	);
}

#[tokio::test]
async fn live_feed_is_ordered_preserves_unknown_fields_and_skips_malformed_json() {
	use edda_events::StreamMessage;
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let hub = Hub::new(0);
	store.attach_hub(hub.clone());
	let mut subscription = hub.subscribe(vec!["FutureEvent".into()], 16).unwrap();
	assert!(matches!(
		subscription.recv().await,
		Some(StreamMessage::Ready {
			latest_sequence: 0,
			live_only: true,
			..
		})
	));
	assert!(matches!(
		subscription.recv().await,
		Some(StreamMessage::Snapshot { .. })
	));
	store.ingest(batch(vec![rec(2, r#"{"event":"FutureEvent","timestamp":"2026-10-25T01:02:03Z","unknown":{"unsigned":18446744073709551615}}"#), rec(3, "malformed JSON")])).unwrap();
	assert!(
		tokio::time::timeout(Duration::from_millis(20), subscription.recv())
			.await
			.is_err()
	);
	let receipt = store
		.ingest(batch(vec![rec(
			1,
			r#"{"event":"Location","SystemAddress":42,"StarPos":[1,2,3]}"#,
		)]))
		.unwrap();
	assert_eq!(receipt.processed_through, 3);
	assert!(matches!(
		subscription.recv().await,
		Some(StreamMessage::Snapshot { .. })
	));
	let Some(StreamMessage::Event { event }) = subscription.recv().await else {
		panic!("missing live event");
	};
	assert_eq!(event.sequence, 2);
	assert_eq!(event.kind, "FutureEvent");
	assert_eq!(event.system_address.as_deref(), Some("42"));
	assert_eq!(
		event.payload["unknown"]["unsigned"].as_u64(),
		Some(u64::MAX)
	);
	assert_eq!(event.observed_at.as_deref(), Some("2026-10-25T01:02:03Z"));
	assert!(!event.replay);
	assert!(
		tokio::time::timeout(Duration::from_millis(20), subscription.recv())
			.await
			.is_err()
	);
	assert_eq!(store.projection.malformed_events, 1);
}

#[tokio::test]
async fn pre_start_gap_records_never_publish_but_new_state_still_supersedes() {
	use edda_events::StreamMessage;
	let temp = Temp::new();
	{
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		store
			.ingest(batch(vec![rec(2, r#"{"event":"FutureEvent"}"#)]))
			.unwrap();
	}
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let hub = Hub::new(store.highest_stored_sequence());
	store.attach_hub(hub.clone());
	let mut subscription = hub.subscribe(Vec::new(), 16).unwrap();
	assert!(matches!(
		subscription.recv().await,
		Some(StreamMessage::Ready {
			latest_sequence: 2,
			..
		})
	));
	subscription.recv().await;
	store
		.ingest(batch(vec![rec(
			1,
			r#"{"event":"Location","SystemAddress":42,"StarPos":[1,2,3]}"#,
		)]))
		.unwrap();
	let Some(StreamMessage::Snapshot { snapshot }) = subscription.recv().await else {
		panic!("missing gap-fill state");
	};
	assert_eq!(snapshot.system_address.as_deref(), Some("42"));
	assert!(
		tokio::time::timeout(Duration::from_millis(20), subscription.recv())
			.await
			.is_err()
	);
	store
		.ingest(batch(vec![rec(3, r#"{"event":"FutureEvent"}"#)]))
		.unwrap();
	assert!(matches!(
		subscription.recv().await,
		Some(StreamMessage::Event {
			event: JournalEvent {
				sequence: 3,
				replay: false,
				..
			}
		})
	));
}

#[tokio::test]
async fn derived_changes_and_unfiltered_dss_snapshot_have_distinct_delivery() {
	use edda_events::StreamMessage;
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let hub = Hub::new(0);
	store.attach_hub(hub.clone());
	let mut subscription = hub
		.subscribe(vec!["ExplorationOpportunity".into()], 16)
		.unwrap();
	subscription.recv().await;
	subscription.recv().await;
	store.ingest(batch(vec![
            rec(1, r#"{"event":"Location","SystemAddress":42,"Population":0,"StarPos":[1,2,3]}"#),
            rec(2, r#"{"event":"Scan","SystemAddress":42,"BodyID":7,"Landable":true}"#),
            rec(3, r#"{"event":"FSSBodySignals","SystemAddress":42,"BodyID":7,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":3}]}"#),
        ])).unwrap();
	let Some(StreamMessage::Snapshot { snapshot }) = subscription.recv().await else {
		panic!("missing eligibility");
	};
	assert_eq!(
		snapshot.payload["opportunities"].as_array().unwrap().len(),
		1
	);
	let Some(StreamMessage::Event { event }) = subscription.recv().await else {
		panic!("missing derived event");
	};
	assert_eq!(event.kind, "ExplorationOpportunity");
	assert_eq!(event.payload["body_id"], json!(7));
	assert_eq!(event.payload["evidence_change_sequence"], json!(3));
	store
		.ingest(batch(vec![rec(
			4,
			r#"{"event":"Scan","SystemAddress":42,"BodyID":7,"Landable":true}"#,
		)]))
		.unwrap();
	assert!(matches!(
		subscription.recv().await,
		Some(StreamMessage::Snapshot { .. })
	));
	assert!(
		tokio::time::timeout(Duration::from_millis(20), subscription.recv())
			.await
			.is_err()
	);
	store
		.ingest(batch(vec![rec(
			5,
			r#"{"event":"SAAScanComplete","SystemAddress":42,"BodyID":7}"#,
		)]))
		.unwrap();
	let Some(StreamMessage::Snapshot { snapshot }) = subscription.recv().await else {
		panic!("missing DSS invalidation");
	};
	assert_eq!(
		snapshot.payload["opportunities"]
			.as_array()
			.unwrap()
			.as_slice(),
		&[] as &[Value]
	);
}

#[tokio::test]
async fn subscriber_backpressure_does_not_reject_durable_ingestion() {
	use edda_events::StreamMessage;
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let hub = Hub::new(0);
	store.attach_hub(hub.clone());
	let mut subscription = hub.subscribe(vec!["Bounty".into()], 1).unwrap();
	subscription.recv().await;
	subscription.recv().await;
	let records = (1..=64)
		.map(|seq| rec(seq, r#"{"event":"Bounty","TotalReward":100}"#))
		.collect();
	let receipt = store.ingest(batch(records)).unwrap();
	assert_eq!(receipt.accepted.len(), 64);
	assert_eq!(receipt.received_through, 64);
	assert!(matches!(
		subscription.recv().await,
		Some(StreamMessage::Lagged { dropped: 63 })
	));
}
#[test]
fn raw_receipt_survives_restart_and_replay_deduplicates() {
	let temp = Temp::new();
	let record = rec(
		1,
		r#"{"event":"Location","StarSystem":"Example","SystemAddress":18446744073709551615,"StarPos":[-1,2,3]}"#,
	);
	{
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		assert_eq!(
			store
				.ingest(batch(vec![record.clone()]))
				.unwrap()
				.accepted
				.len(),
			1
		);
		assert_eq!(
			store
				.projection
				.confirmed_location
				.as_ref()
				.unwrap()
				.system_address
				.as_deref(),
			Some("18446744073709551615")
		);
	}
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(
		store.ingest(batch(vec![record])).unwrap().duplicates.len(),
		1
	);
	assert_eq!(
		store
			.projection
			.confirmed_location
			.as_ref()
			.unwrap()
			.star_pos_ly,
		[-1., 2., 3.]
	);
}
#[test]
fn gaps_delay_reduction_and_targets_never_replace_confirmed() {
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let location = rec(1, r#"{"event":"Location","StarPos":[1,2,3]}"#);
	let target = rec(2, r#"{"event":"StartJump","StarPos":[10,20,30]}"#);
	let receipt = store.ingest(batch(vec![target])).unwrap();
	assert_eq!(receipt.received_through, 0);
	assert!(store.has_gaps());
	let receipt = store.ingest(batch(vec![location])).unwrap();
	assert_eq!(receipt.processed_through, 2);
	assert!(!store.has_gaps());
	assert_eq!(
		store
			.projection
			.confirmed_location
			.as_ref()
			.unwrap()
			.star_pos_ly,
		[1., 2., 3.]
	);
}
#[test]
fn material_snapshots_and_deltas_are_ordered_and_exactly_once() {
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let snapshot = rec(
		1,
		r#"{"event":"Materials","Raw":[{"Name":"polonium","Count":10}],"Manufactured":[],"Encoded":[]}"#,
	);
	let collected = rec(
		2,
		r#"{"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":3}"#,
	);
	let trade = rec(
		3,
		r#"{"event":"MaterialTrade","Paid":{"Category":"Raw","Material":"polonium","Quantity":2},"Received":{"Category":"Raw","Material":"iron","Quantity":12}}"#,
	);
	store
		.ingest(batch(vec![collected.clone(), snapshot, trade]))
		.unwrap();
	store.ingest(batch(vec![collected])).unwrap();
	assert_eq!(store.projection.material_inventory["Raw"]["polonium"], 11);
	assert_eq!(store.projection.material_inventory["Raw"]["iron"], 12);
	assert!(store.projection.inventory_complete["Raw"]);
	store
		.ingest(batch(vec![rec(
			4,
			r#"{"event":"MaterialDiscarded","Category":"Raw","Name":"polonium","Count":99}"#,
		)]))
		.unwrap();
	assert!(!store.projection.inventory_complete["Raw"]);
	assert_eq!(store.projection.material_inventory["Raw"]["polonium"], 11);
}
#[test]
fn unknown_malformed_and_sequence_conflicts_are_visible() {
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	store
		.ingest(batch(vec![
			rec(1, "not json"),
			rec(2, r#"{"event":"FutureEvent","unknown":true}"#),
		]))
		.unwrap();
	assert_eq!(store.projection.malformed_events, 1);
	assert_eq!(store.projection.unknown_events, 1);
	assert_eq!(store.projection.processed_through, 2);
	let receipt = store
		.ingest(batch(vec![rec(1, r#"{"event":"Other"}"#)]))
		.unwrap();
	assert_eq!(receipt.rejected[0].reason, "sequence_conflict");
	assert!(!store.projection.inventory_complete["Raw"]);
}
#[test]
fn hash_and_line_validation_prevent_corrupt_records() {
	let mut r = rec(1, r#"{"event":"Location"}"#);
	r.raw_line.push('x');
	assert_eq!(Store::validate_record(&r), Some("incomplete_line"));
	r.raw_line.push('\n');
	assert_eq!(Store::validate_record(&r), Some("multiple_lines"));
}

#[test]
fn exploration_joins_orders_filters_systems_and_preserves_meaningful_replay_evidence() {
	for reverse in [false, true] {
		let temp = Temp::new();
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		let timestamp = chrono::DateTime::from_timestamp(i64::try_from(now()).unwrap(), 0)
			.unwrap()
			.to_rfc3339();
		let location = json!({"event":"Location", "timestamp":timestamp,
                "SystemAddress":42, "Population":0, "StarPos":[1,2,3]});
		let scan = json!({"event":"Scan", "timestamp":timestamp,
                "SystemAddress":42, "BodyID":7, "BodyName":"Synthetic 7",
                "Landable":true, "WasMapped":false, "WasFootfalled":false});
		let signals = json!({"event":"FSSBodySignals", "timestamp":timestamp,
                "SystemAddress":42, "BodyID":7,
                "Signals":[{"Type":"$SAA_SignalType_Biological;", "Count":3}]});
		store
			.ingest(batch(vec![rec(1, &location.to_string())]))
			.unwrap();
		let events = if reverse {
			[signals, scan.clone()]
		} else {
			[scan.clone(), signals]
		};
		store
			.ingest(batch(vec![rec(2, &events[0].to_string())]))
			.unwrap();
		assert!(store.projection.opportunities().is_empty());
		store
			.ingest(batch(vec![rec(3, &events[1].to_string())]))
			.unwrap();
		let opportunity = store.projection.opportunities().remove(0);
		assert_eq!(
			opportunity.footfall_status,
			edda_exploration::FootfallStatus::ReportedAbsent
		);
		assert_eq!(
			store.projection.opportunities()[0].evidence_change_sequence,
			3
		);
		store
			.ingest(batch(vec![rec(4, &scan.to_string())]))
			.unwrap();
		let repeated = store.projection.opportunities().remove(0);
		assert_eq!(opportunity.evidence_key, repeated.evidence_key);
		assert_eq!(repeated.evidence_change_sequence, 3);
		let mut jump = location.clone();
		jump["event"] = json!("FSDJump");
		jump["SystemAddress"] = json!(43);
		store
			.ingest(batch(vec![rec(5, &jump.to_string())]))
			.unwrap();
		assert!(store.projection.opportunities().is_empty());
		store
			.ingest(batch(vec![rec(6, &location.to_string())]))
			.unwrap();
		assert_eq!(store.projection.opportunities().len(), 1);
		drop(store);
		let mut recovered = Store::open(temp.0.clone(), "collector".into()).unwrap();
		let replayed = recovered.projection.opportunities().remove(0);
		assert_eq!(replayed.evidence_change_sequence, 3);
		assert!(replayed.evidence_change_sequence <= recovered.projection.processed_through);
		recovered
			.ingest(batch(vec![rec(
				7,
				&json!({"event":"SAAScanComplete",
                "timestamp":timestamp, "SystemAddress":42, "BodyID":7})
				.to_string(),
			)]))
			.unwrap();
		assert!(recovered.projection.opportunities().is_empty());
	}
}

#[test]
fn timestamp_less_opportunities_preserve_unknown_evidence_time() {
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	store.ingest(batch(vec![
            rec(1, r#"{"event":"Location","SystemAddress":42,"StarPos":[1,2,3]}"#),
            rec(2, r#"{"event":"Scan","SystemAddress":42,"BodyID":7,"Landable":true}"#),
            rec(3, r#"{"event":"FSSBodySignals","SystemAddress":42,"BodyID":7,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":3}]}"#),
        ])).unwrap();
	assert_eq!(store.projection.opportunities().len(), 1);
	assert!(
		store.projection.opportunities()[0]
			.evidence_change_observed_at
			.is_none()
	);
}

#[test]
fn pre_start_buffered_records_are_below_the_event_startup_cutoff() {
	let temp = Temp::new();
	let timestamp = chrono::DateTime::from_timestamp(i64::try_from(now()).unwrap(), 0)
		.unwrap()
		.to_rfc3339();
	{
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		store
			.ingest(batch(vec![
				rec(
					2,
					&json!({"event":"Scan","timestamp":timestamp,"SystemAddress":42,
                    "BodyID":7,"Landable":true})
					.to_string(),
				),
				rec(
					3,
					&json!({"event":"FSSBodySignals","timestamp":timestamp,"SystemAddress":42,
                    "BodyID":7,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":3}]})
					.to_string(),
				),
			]))
			.unwrap();
		assert_eq!(store.projection.processed_through, 0);
	}
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let activation = store.event_startup_sequence;
	assert_eq!(activation, 3);
	assert_eq!(store.projection.processed_through, 0);
	store
		.ingest(batch(vec![rec(
			1,
			&json!({"event":"Location","timestamp":timestamp,
            "SystemAddress":42,"StarPos":[1,2,3]})
			.to_string(),
		)]))
		.unwrap();
	let candidate = store.projection.opportunities().remove(0);
	assert!(candidate.evidence_change_sequence <= activation);
}

#[test]
fn fresh_combined_evidence_preserves_individual_old_fact_timestamps() {
	for old_biology in [false, true] {
		let temp = Temp::new();
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		let current = now();
		let fresh = chrono::DateTime::from_timestamp(i64::try_from(current).unwrap(), 0)
			.unwrap()
			.to_rfc3339();
		let old = chrono::DateTime::from_timestamp(
			i64::try_from(current.saturating_sub(3600)).unwrap(),
			0,
		)
		.unwrap()
		.to_rfc3339();
		let scan = json!({"event":"Scan","timestamp":if old_biology {&fresh} else {&old},
                "SystemAddress":42,"BodyID":7,"Landable":true});
		let signals = json!({"event":"FSSBodySignals","timestamp":if old_biology {&old} else {&fresh},
                "SystemAddress":42,"BodyID":7,"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":3}]});
		let events = if old_biology {
			[signals, scan]
		} else {
			[scan, signals]
		};
		store
			.ingest(batch(vec![
				rec(
					1,
					r#"{"event":"Location","SystemAddress":42,"StarPos":[1,2,3]}"#,
				),
				rec(2, &events[0].to_string()),
				rec(3, &events[1].to_string()),
			]))
			.unwrap();
		assert_eq!(store.projection.opportunities().len(), 1); // old facts stay readable
		let candidate = store.projection.opportunities().remove(0);
		assert_eq!(
			event_unix(candidate.evidence_change_observed_at.as_deref()),
			Some(current)
		);
		let old_component = if old_biology {
			event_unix(candidate.biology_observed_at.as_deref()).unwrap()
		} else {
			event_unix(candidate.landable_observed_at.as_deref()).unwrap()
		};
		assert!(current.saturating_sub(old_component) > 120);
	}
}

#[test]
fn mixed_legacy_and_batch_archives_replay_without_migration() {
	let temp = Temp::new();
	let snapshot = rec(
		1,
		r#"{"event":"Materials","Raw":[{"Name":"polonium","Count":10}]}"#,
	);
	{
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		store.ingest(batch(vec![snapshot])).unwrap();
		let legacy = StoredRecord {
			record: rec(
				2,
				r#"{"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}"#,
			),
			received_at_unix: 123,
		};
		atomic_write(&store.record_path(2), &serde_json::to_vec(&legacy).unwrap()).unwrap();
	}
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(store.projection.material_inventory["Raw"]["polonium"], 12);
	let legacy_path = store.record_path(2);
	let legacy_before = fs::read(&legacy_path).unwrap();
	store
		.ingest(batch(vec![rec(
			3,
			r#"{"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":3}"#,
		)]))
		.unwrap();
	drop(store);
	let store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(store.projection.material_inventory["Raw"]["polonium"], 15);
	assert_eq!(fs::read(legacy_path).unwrap(), legacy_before);
}

#[test]
fn pending_conflicts_and_batch_retries_commit_only_new_records() {
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let first = rec(1, r#"{"event":"Fileheader"}"#);
	let conflicting = rec(1, r#"{"event":"Other"}"#);
	let second = rec(2, r#"{"event":"Shutdown"}"#);
	let input = vec![first.clone(), first.clone(), conflicting, second];
	let request = batch(input);
	let receipt = store.ingest(request.clone()).unwrap();
	assert_eq!(receipt.accepted.len(), 2);
	assert_eq!(receipt.duplicates, vec![first.event_id]);
	assert_eq!(receipt.rejected[0].reason, "sequence_conflict");
	assert_eq!(fs::read_dir(temp.0.join("batches")).unwrap().count(), 1);
	let receipt = store.ingest(request).unwrap();
	assert_eq!(receipt.accepted, [] as [std::string::String; 0]);
	assert_eq!(receipt.duplicates.len(), 3);
	assert_eq!(fs::read_dir(temp.0.join("batches")).unwrap().count(), 1);
	assert_eq!(store.projection.processed_through, 2);
	drop(store);
	assert_eq!(
		Store::open(temp.0.clone(), "collector".into())
			.unwrap()
			.received_through,
		2
	);
}

#[test]
fn uncertain_commit_stops_writes_then_recovers_without_double_delta() {
	let temp = Temp::new();
	let delta = rec(
		2,
		r#"{"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}"#,
	);
	{
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		store
			.ingest(batch(vec![rec(
				1,
				r#"{"event":"Materials","Raw":[{"Name":"polonium","Count":10}]}"#,
			)]))
			.unwrap();
		store.fail_after_commit = true;
		assert!(store.ingest(batch(vec![delta.clone()])).is_err());
		assert!(store.failed);
		assert!(
			store
				.ingest(batch(vec![delta.clone()]))
				.unwrap_err()
				.to_string()
				.starts_with("store_failed")
		);
		assert_eq!(fs::read_dir(temp.0.join("batches")).unwrap().count(), 2);
	}
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(store.projection.material_inventory["Raw"]["polonium"], 12);
	assert_eq!(
		store.ingest(batch(vec![delta])).unwrap().duplicates.len(),
		1
	);
	assert_eq!(store.projection.material_inventory["Raw"]["polonium"], 12);
}

#[test]
fn corrupt_batches_fail_closed_and_uncommitted_temporary_files_are_ignored() {
	let temp = Temp::new();
	{
		let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
		store
			.ingest(batch(vec![rec(1, r#"{"event":"Fileheader"}"#)]))
			.unwrap();
	}
	fs::write(temp.0.join("batches/.interrupted.tmp"), b"incomplete write").unwrap();
	let store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(store.received_through, 1);
	drop(store);
	let path = fs::read_dir(temp.0.join("batches"))
		.unwrap()
		.map(|e| e.unwrap().path())
		.find(|p| p.extension().is_some_and(|x| x == "json"))
		.unwrap();
	let mut archive: StoredBatch = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
	archive.records[0].record.event_id = "bad hash".into();
	fs::write(path, serde_json::to_vec(&archive).unwrap()).unwrap();
	assert!(Store::open(temp.0.clone(), "collector".into()).is_err());
}

#[test]
#[ignore = "isolated synthetic archive timing; no live data"]
fn synthetic_ingest_timing() {
	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let started = std::time::Instant::now();
	for batch_index in 0..8 {
		let records = (1..=256).map(|i| rec(batch_index * 256 + i,
                r#"{"timestamp":"2026-10-24T23:00:00Z","event":"Location","StarSystem":"Synthetic","SystemAddress":18446744073709551615,"StarPos":[-1,2,3]}"#)).collect();
		store.ingest(batch(records)).unwrap();
	}
	let ingest_ms = started.elapsed().as_millis();
	drop(store);
	let started = std::time::Instant::now();
	let recovered = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(recovered.received_through, 2048);
	eprintln!(
		"SYNTHETIC_TIMING records=2048 batches=8 ingest_ms={ingest_ms} replay_ms={}",
		started.elapsed().as_millis()
	);
}

#[test]
fn expanded_parser_replays_raw_history_with_versioned_dispositions_and_no_double_costs() {
	let temp = Temp::new();
	let records = vec![
		rec(
			1,
			r#"{"event":"Materials","Raw":[{"Name":"iron","Count":20}],"Manufactured":[],"Encoded":[]}"#,
		),
		rec(
			2,
			r#"{"event":"Synthesis","Materials":[{"Name":"iron","Count":10}]}"#,
		),
		rec(3, r#"{"event":"Music","MusicTrack":"Exploration"}"#),
	];
	let mut store = Store::open_with_parser(temp.0.clone(), "collector".into(), 3).unwrap();
	store.ingest(batch(records.clone())).unwrap();
	assert_eq!(store.projection.material_inventory["Raw"]["iron"], 10);
	assert!(store.projection.inventory_complete["Raw"]);
	let before = serde_json::to_value(&store.projection).unwrap();
	drop(store);
	let mut recovered = Store::open_with_parser(temp.0.clone(), "collector".into(), 3).unwrap();
	assert_eq!(serde_json::to_value(&recovered.projection).unwrap(), before);
	recovered.ingest(batch(records)).unwrap();
	assert_eq!(serde_json::to_value(&recovered.projection).unwrap(), before);
	for line in fs::read_to_string(temp.0.join("processing.jsonl"))
		.unwrap()
		.lines()
	{
		let disposition: serde_json::Value = serde_json::from_str(line).unwrap();
		assert_eq!(disposition["parser_version"], 3);
	}
	drop(recovered);
	// Explicit legacy replay retains its old interpretation of exactly the same bytes.
	let legacy = Store::open(temp.0.clone(), "collector".into()).unwrap();
	assert_eq!(legacy.projection.material_inventory["Raw"]["iron"], 20);
	assert_eq!(legacy.projection.unknown_events, 2);
}

#[test]
fn material_neutral_parser_replays_data_sales_without_invalidating_inventory() {
	let temp = Temp::new();
	let records = vec![
		rec(
			1,
			r#"{"event":"Materials","Raw":[{"Name":"iron","Count":20}],"Manufactured":[],"Encoded":[]}"#,
		),
		rec(2, r#"{"event":"SellExplorationData","TotalEarnings":100}"#),
		rec(
			3,
			r#"{"event":"SellOrganicData","MarketID":1,"BioData":[]}"#,
		),
	];
	let mut store = Store::open_with_parser(
		temp.0.clone(),
		"collector".into(),
		edda_commander::MATERIAL_NEUTRAL_PARSER_VERSION,
	)
	.unwrap();
	store.ingest(batch(records)).unwrap();
	assert_eq!(store.projection.unknown_events, 0);
	assert!(store.projection.inventory_complete["Raw"]);
	drop(store);
	for line in fs::read_to_string(temp.0.join("processing.jsonl"))
		.unwrap()
		.lines()
	{
		let disposition: serde_json::Value = serde_json::from_str(line).unwrap();
		assert_eq!(disposition["parser_version"], 4);
	}
	let expanded = Store::open_with_parser(temp.0.clone(), "collector".into(), 3).unwrap();
	assert_eq!(expanded.projection.unknown_events, 2);
	assert!(!expanded.projection.inventory_complete["Raw"]);
	drop(expanded);
	assert!(Store::open_with_parser(temp.0.clone(), "collector".into(), 5).is_err());
}

/// Confirms a commander position the way a journal upload does.
pub(super) fn record_location(app: &App, system: &str, star_pos: [f64; 3]) -> anyhow::Result<()> {
	let line =
		json!({"event":"Location","StarPos":star_pos,"StarSystem":system,"SystemAddress":42});
	app.store
		.lock()
		.unwrap()
		.ingest(batch(vec![rec(1, &line.to_string())]))?;
	Ok(())
}

pub(super) fn query_test_app(temp: &Temp) -> App {
	let store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			Some("synthetic-interest-audience-token"),
			false,
		)
		.unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(0),
		shutdown,
	}
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "one route fixture checks authorization, validation, and confirmed center evidence"
)]
async fn galaxy_route_auth_validation_and_confirmed_center() {
	use axum::{
		body::{Body, to_bytes},
		http::Request,
	};
	use tower::ServiceExt;
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let router = crate::galaxy::router(app.clone(), None, None).unwrap();
	for (token, payload, status, code) in [
		(None, "not-json", 401, "unauthorized"),
		(
			Some("synthetic-collector-audience-token"),
			r#"{"commodity":"gold"}"#,
			401,
			"unauthorized",
		),
		(
			Some("synthetic-interest-audience-token"),
			r#"{"commodity":"gold"}"#,
			401,
			"unauthorized",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","limit":0}"#,
			400,
			"invalid_commodity_query",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","radius_ly":-1}"#,
			400,
			"invalid_commodity_query",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","center":[1,2]}"#,
			400,
			"invalid_commodity_query",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","commander_id":"other"}"#,
			400,
			"invalid_commodity_query",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","center":[0,0,0],"max_age_seconds":3153600001}"#,
			400,
			"invalid_commodity_query",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","center":[0,0,0],"max_age_seconds":3153600000}"#,
			503,
			"galaxy_unavailable",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold"}"#,
			409,
			"center_unavailable",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","center":[0,0,0]}"#,
			503,
			"galaxy_unavailable",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","center_ly":[10000000,-10000000,0],"radius_ly":100000,"limit":100,"min_stock":9223372036854775807,"max_age_seconds":3153600000,"include_carriers":false}"#,
			503,
			"galaxy_unavailable",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","center":[0,0,0],"center_ly":[0,0,0]}"#,
			400,
			"invalid_commodity_query",
		),
		(
			Some("synthetic-reader-audience-token"),
			r#"{"commodity":"gold","limit":101}"#,
			400,
			"invalid_commodity_query",
		),
	] {
		let mut req =
			Request::post("/v1/galaxy/find-commodity").header("content-type", "application/json");
		if let Some(token) = token {
			req = req.header("authorization", format!("Bearer {token}"));
		}
		let response = router
			.clone()
			.oneshot(req.body(Body::from(payload)).unwrap())
			.await
			.unwrap();
		assert_eq!(response.status().as_u16(), status, "{payload}");
		let body = to_bytes(response.into_body(), 8192).await.unwrap();
		if status != 401 {
			assert!(String::from_utf8_lossy(&body).contains(code));
		}
	}
	// An unauthorized caller must be rejected before its body is polled.
	let pending_body = || {
		Body::from_stream(futures_util::stream::pending::<
			Result<axum::body::Bytes, std::io::Error>,
		>())
	};
	let response = tokio::time::timeout(
		std::time::Duration::from_secs(1),
		router.clone().oneshot(
			Request::post("/v1/galaxy/find-commodity")
				.body(pending_body())
				.unwrap(),
		),
	)
	.await
	.expect("authentication waited for an untrusted body")
	.unwrap();
	assert_eq!(response.status(), 401);
	assert_eq!(response.headers()["cache-control"], "no-store");
	let authorized = |body| {
		Request::post("/v1/galaxy/find-commodity")
			.header("authorization", "Bearer synthetic-reader-audience-token")
			.body(body)
			.unwrap()
	};
	let response = router
		.clone()
		.oneshot(authorized(Body::from("x".repeat(4097))))
		.await
		.unwrap();
	assert_eq!(response.status(), 413);
	// Slow authenticated bodies consume a finite number of slots, then expire.
	let mut first = Box::pin(router.clone().oneshot(authorized(pending_body())));
	let mut second = Box::pin(router.clone().oneshot(authorized(pending_body())));
	std::future::poll_fn(|cx| {
		assert!(std::future::Future::poll(first.as_mut(), cx).is_pending());
		assert!(std::future::Future::poll(second.as_mut(), cx).is_pending());
		std::task::Poll::Ready(())
	})
	.await;
	let response = router
		.clone()
		.oneshot(authorized(Body::from("{}")))
		.await
		.unwrap();
	assert_eq!(response.status(), 429);
	drop(second);
	let response = tokio::time::timeout(std::time::Duration::from_secs(6), first)
		.await
		.expect("incomplete body lacked a deadline")
		.unwrap();
	assert_eq!(response.status(), 408);
	app.store
		.lock()
		.unwrap()
		.ingest(batch(vec![rec(
			1,
			r#"{"event":"Location","StarPos":[1,2,3],"StarSystem":"Synthetic","SystemAddress":42}"#,
		)]))
		.unwrap();
	let response = router
		.oneshot(
			Request::post("/v1/galaxy/find-commodity")
				.header("authorization", "Bearer synthetic-reader-audience-token")
				.body(Body::from(r#"{"commodity":"gold"}"#))
				.unwrap(),
		)
		.await
		.unwrap();
	let body = to_bytes(response.into_body(), 8192).await.unwrap();
	assert!(
		String::from_utf8_lossy(&body).contains("galaxy_unavailable"),
		"confirmed context should resolve without live collector: {body:?}"
	);
}

#[tokio::test]
async fn construction_route_keeps_reader_scope_query_limits_and_decimal_ids() {
	use axum::{
		body::{Body, to_bytes},
		http::Request,
	};
	use tower::ServiceExt;
	let temp = Temp::new();
	let app = query_test_app(&temp);
	app.store.lock().unwrap().ingest(batch(vec![
		rec(1, r#"{"event":"Docked","StationName":"Synthetic Depot","MarketID":18446744073709551615,"SystemAddress":18446744073709551614}"#),
		rec(2, r#"{"event":"ColonisationConstructionDepot","MarketID":18446744073709551615,"ResourcesRequired":[]}"#),
		rec(3, r#"{"event":"ColonisationConstructionDepot","MarketID":18446744073709551615,"ResourcesRequired":[]}"#),
	])).unwrap();
	let router = router(app);
	for (method, query, token, status) in [
		("GET", "", "synthetic-collector-audience-token", 401),
		("POST", "", "synthetic-reader-audience-token", 405),
		("GET", "", "synthetic-reader-audience-token", 200),
		(
			"GET",
			"?market_id=18446744073709551615&view=history&limit=1",
			"synthetic-reader-audience-token",
			200,
		),
		(
			"GET",
			"?market_id=18446744073709551615&view=history&limit=100",
			"synthetic-reader-audience-token",
			200,
		),
		(
			"GET",
			"?market_id=18446744073709551616",
			"synthetic-reader-audience-token",
			400,
		),
		("GET", "?limit=0", "synthetic-reader-audience-token", 400),
		("GET", "?limit=101", "synthetic-reader-audience-token", 400),
		(
			"GET",
			"?unexpected=true",
			"synthetic-reader-audience-token",
			400,
		),
	] {
		let response = router
			.clone()
			.oneshot(
				Request::builder()
					.method(method)
					.uri(format!("/v1/commander/construction{query}"))
					.header("authorization", format!("Bearer {token}"))
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status().as_u16(), status, "{method} {query}");
		if status == 200 {
			let body: Value =
				serde_json::from_slice(&to_bytes(response.into_body(), 8192).await.unwrap())
					.unwrap();
			assert_eq!(body["site"]["market_id"], "18446744073709551615");
			assert_eq!(
				body["site"]["identity"]["system_address"],
				"18446744073709551614"
			);
			if query.is_empty() {
				assert_eq!(body["snapshot"]["evidence"]["sequence"], "3");
			} else {
				let expected_count = if query.ends_with("limit=1") { 1 } else { 2 };
				assert_eq!(
					body["observations"].as_array().unwrap().len(),
					expected_count
				);
			}
		}
	}
}

async fn read_unsold(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/unsold-data{query}")).await
}

async fn read_ships(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	read_private(router, &format!("/v1/commander/ships{query}")).await
}

async fn read_missions(router: &axum::Router, query: &str) -> (StatusCode, Value) {
	let (status, mut body) = read_private(router, &format!("/v1/commander/missions{query}")).await;
	if status == StatusCode::OK {
		// The only value that differs between two identical reads.
		let as_of = body["missions"].as_object_mut().unwrap().remove("as_of");
		assert!(super::event_unix(as_of.unwrap().as_str()).unwrap() > 1_700_000_000);
	}
	(status, body)
}

async fn read_private(router: &axum::Router, uri: &str) -> (StatusCode, Value) {
	use axum::{
		body::{Body, to_bytes},
		http::Request,
	};
	use tower::ServiceExt;
	let response = router
		.clone()
		.oneshot(
			Request::get(uri)
				.header("authorization", "Bearer synthetic-reader-audience-token")
				.body(Body::empty())
				.unwrap(),
		)
		.await
		.unwrap();
	let status = response.status();
	if status == StatusCode::OK {
		assert_eq!(response.headers()["cache-control"], "no-store");
	}
	let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
	(status, serde_json::from_slice(&bytes).unwrap())
}

/// An Earth-like world, seen at the minute that its sequence gives.
fn unsold_scan(sequence: u64, address: u64, name: &str) -> JournalRecord {
	let scan = json!({
		"event":"Scan", "timestamp":format!("2026-01-01T00:0{sequence}:00Z"),
		"ScanType":"Detailed", "SystemAddress":address, "StarSystem":name, "BodyID":1,
		"BodyName":format!("{name} 1"), "PlanetClass":"Earthlike body", "MassEM":1.0,
		"WasDiscovered":false, "WasMapped":false,
	});
	rec(sequence, &scan.to_string())
}

#[tokio::test]
async fn unsold_data_pages_and_rebuilds_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let sale = rec(
		4,
		r#"{"event":"MultiSellExplorationData","Discovered":[{"SystemName":"Alpha","NumBodies":1}],"BaseValue":10,"Bonus":5,"TotalEarnings":15}"#,
	);
	app.store
		.lock()
		.unwrap()
		.ingest(batch(vec![
			unsold_scan(1, 41, "Alpha"),
			unsold_scan(2, u64::MAX, "Beta"),
			unsold_scan(3, 43, "Gamma"),
			sale,
		]))
		.unwrap();
	let live = router(app.clone());
	let (status, first) = read_unsold(&live, "?limit=1").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(first["unsold"]["exploration"]["systems"], 2);
	assert_eq!(
		first["unsold"]["oldest"],
		json!({"sequence":"2","observed_at":"2026-01-01T00:02:00Z"})
	);
	let row = &first["page"]["rows"][0];
	assert_eq!(row["system_address"], u64::MAX.to_string());
	assert_eq!(first["page"]["total"], 2);
	assert_eq!(first["page"]["next_offset"], 1);
	assert_eq!(first["coverage"]["processed_through"], "4");
	assert_eq!(first["coverage"]["transport_gap"], false);
	assert_eq!(first["coverage"]["truncated"], false);
	let (_, last) = read_unsold(&live, "?offset=1").await;
	assert_eq!(last["page"]["rows"][0]["system_address"], "43");
	assert_eq!(last["page"]["next_offset"], Value::Null);
	let (_, past) = read_unsold(&live, &format!("?offset={}", usize::MAX)).await;
	assert_eq!(past["page"]["rows"], json!([]));
	let (_, sales) = read_unsold(&live, "?view=sales").await;
	let sale = &sales["page"]["rows"][0];
	assert_eq!(sale["kind"], "exploration");
	assert_eq!(sale["reported"]["value"], 15);
	assert_eq!(sale["systems"][0]["system_address"], "41");

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	for (query, before) in [
		("?limit=1", first),
		("?offset=1", last),
		("?view=sales", sales),
	] {
		assert_eq!(read_unsold(&rebuilt, query).await.1, before, "{query}");
	}
}

/// Docked at Alpha Port in ship 1 with a full list of ships and modules, then
/// swapped to ship 2. The last ship's ID does not fit a JavaScript number.
fn ship_records() -> Vec<JournalRecord> {
	let port = r#""StarSystem":"Alpha","StationName":"Alpha Port","MarketID":77"#;
	[
		format!(r#"{{"event":"Docked",{port}}}"#),
		r#"{"event":"Loadout","Ship":"python","ShipID":1,"ShipName":"Kite","ShipIdent":"KI-1","CargoCapacity":64,"Modules":[{"Slot":"Armour","Item":"python_armour_grade1"},{"Slot":"PowerPlant","Item":"int_powerplant_size4_class5","Engineering":{"BlueprintName":"PowerPlant_Boosted","Level":3,"Quality":0.5}}]}"#.into(),
		format!(r#"{{"event":"StoredModules",{port},"Items":[{{"Name":"$int_engine_size3_class5_name;","StorageSlot":5,"StarSystem":"Alpha","MarketID":77,"TransferCost":0,"TransferTime":0}}]}}"#),
		format!(r#"{{"event":"StoredShips",{port},"ShipsHere":[{{"ShipID":2,"ShipType":"asp","Value":9}}],"ShipsRemote":[{{"ShipID":{},"ShipType":"adder","StarSystem":"Beta","ShipMarketID":78,"TransferPrice":50,"TransferTime":600}}]}}"#, u64::MAX),
		r#"{"event":"ShipyardSwap","ShipType":"asp","ShipID":2,"StoreOldShip":"python","StoreShipID":1,"MarketID":77}"#.into(),
	]
	.iter()
	.zip(1..)
	.map(|(line, sequence)| {
		let time = format!(r#"{{"timestamp":"2026-01-01T00:0{sequence}:00Z","#);
		rec(sequence, &line.replacen('{', &time, 1))
	})
	.collect()
}

#[tokio::test]
async fn ships_page_by_view_and_rebuild_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let records = batch(ship_records());
	app.store.lock().unwrap().ingest(records).unwrap();
	let live = router(app.clone());
	let (status, first) = read_ships(&live, "?limit=2").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(first["ships"]["total"], 3);
	assert_eq!(first["ships"]["active_ship_id"], "2");
	assert_eq!(first["ships"]["last_listed"]["market_id"], "77");
	assert_eq!(first["page"]["next_offset"], 2);
	assert!(first.get("ship").is_none());
	let rows = first["page"]["rows"].as_array().unwrap();
	assert_eq!([&rows[0]["ship_id"], &rows[1]["ship_id"]], ["2", "1"]);
	assert_eq!(rows[0]["place"]["kind"], "flown");
	assert_eq!(rows[1]["name"], "Kite");
	assert_eq!(rows[1]["loadout"]["cargo_capacity"], 64);
	assert_eq!(rows[1]["place"]["station_name"], "Alpha Port");
	assert_eq!(
		rows[1]["place"]["source"],
		json!({"event":"ShipyardSwap","sequence":"5","observed_at":"2026-01-01T00:05:00Z"})
	);
	assert_eq!(first["coverage"]["processed_through"], "5");
	for flag in [
		"transport_gap",
		"truncated",
		"ships_may_be_outdated",
		"stored_modules_may_be_outdated",
	] {
		assert_eq!(first["coverage"][flag], false, "{flag}");
	}
	let (_, last) = read_ships(&live, "?offset=2").await;
	assert_eq!(last["page"]["rows"][0]["ship_id"], u64::MAX.to_string());
	assert_eq!(last["page"]["rows"][0]["place"]["transfer_price"], 50);
	assert_eq!(last["page"]["next_offset"], Value::Null);
	let (_, modules) = read_ships(&live, "?view=modules&ship_id=1&offset=1").await;
	assert_eq!(modules["ship"]["ship_id"], "1");
	assert_eq!(modules["page"]["total"], 2);
	assert_eq!(modules["page"]["rows"][0]["engineering"]["level"], 3);
	// The active ship has no loadout yet. That is not a ship without modules.
	let (_, unseen) = read_ships(&live, "?view=modules").await;
	assert_eq!(unseen["ship"]["ship_id"], "2");
	assert_eq!(unseen["ship"]["loadout"], Value::Null);
	assert_eq!(unseen["page"]["total"], 0);
	let (_, unknown) = read_ships(&live, "?view=modules&ship_id=9").await;
	assert_eq!(unknown["ship"], Value::Null);
	let (_, stored) = read_ships(&live, "?view=stored_modules").await;
	assert_eq!(stored["page"]["rows"][0]["market_id"], "77");
	assert_eq!(stored["page"]["rows"][0]["station_name"], "Alpha Port");
	let (_, former) = read_ships(&live, "?view=former_ships").await;
	assert_eq!(former["page"]["rows"], json!([]));

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	for (query, before) in [
		("?limit=2", first),
		("?offset=2", last),
		("?view=modules&ship_id=1&offset=1", modules),
		("?view=stored_modules", stored),
	] {
		assert_eq!(read_ships(&rebuilt, query).await.1, before, "{query}");
	}
}

#[tokio::test]
async fn ships_refuse_bad_queries_and_report_missing_records() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let ingest = |record| {
		let mut store = app.store.lock().unwrap();
		store.ingest(batch(vec![record])).unwrap();
	};
	let router = router(app.clone());
	for invalid in [
		"?limit=0",
		"?limit=51",
		"?view=fleet",
		"?offset=-1",
		"?ship_id=1",
		"?view=modules&ship_id=",
		"?view=modules&ship_id=%2B1",
		"?view=modules&ship_id=18446744073709551616",
		"?unexpected=true",
	] {
		let (status, body) = read_ships(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_owned_ships_query", "{invalid}");
	}
	// An empty journal must not read as a commander without ships.
	let (_, empty) = read_ships(&router, "").await;
	assert_eq!(empty["ships"]["total"], 0);
	assert_eq!(empty["ships"]["last_listed"], Value::Null);
	assert_eq!(empty["coverage"]["ships_may_be_outdated"], true);
	assert_eq!(empty["coverage"]["stored_modules_may_be_outdated"], true);
	for record in ship_records() {
		ingest(record);
	}
	// Record 6 never arrived, so record 7 waits.
	ingest(rec(7, r#"{"event":"ShipyardSell","SellShipID":1}"#));
	let (_, gap) = read_ships(&router, "").await;
	assert_eq!(gap["coverage"]["transport_gap"], true);
	assert_eq!(gap["coverage"]["ships_may_be_outdated"], true);
	assert_eq!(gap["coverage"]["processed_through"], "5");
	assert_eq!(gap["page"]["rows"][1]["loadout"]["may_be_outdated"], true);
	assert_eq!(gap["ships"]["total"], 3);
	// It was torn. The sale applies, and the doubt stays.
	ingest(rec(6, r#"{"event":"ShipyardSw"#));
	let (_, torn) = read_ships(&router, "?view=former_ships").await;
	assert_eq!(torn["coverage"]["transport_gap"], false);
	assert_eq!(torn["coverage"]["ships_may_be_outdated"], true);
	assert_eq!(torn["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(torn["page"]["rows"][0]["reason"], "sold");
	assert_eq!(torn["ships"]["former_total"], 1);
	assert_eq!(torn["ships"]["total"], 2);
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 8;
	assert_eq!(
		read_ships(&router, "").await.0,
		StatusCode::SERVICE_UNAVAILABLE
	);
}

/// One mission past its expiry, one with all the time left, one that only the
/// list has, and one that was completed.
fn mission_records() -> Vec<JournalRecord> {
	let accepted = |id: u64, expiry: &str| {
		format!(
			r#"{{"event":"MissionAccepted","MissionID":{id},"Name":"Mission_Delivery","LocalisedName":"Deliver beer","Faction":"Synthetic Union","Commodity":"$Beer_Name;","Count":10,"DestinationSystem":"Alpha","DestinationStation":"Alpha Port","Wing":true,"Expiry":"{expiry}","Reward":100}}"#
		)
	};
	[
		accepted(1, "2026-01-02T00:00:00Z"),
		accepted(u64::MAX, "9999-01-01T00:00:00Z"),
		accepted(3, "2026-01-02T00:00:00Z"),
		format!(r#"{{"event":"Missions","Active":[{{"MissionID":1,"Name":"Mission_Delivery_name","PassengerMission":false,"Expires":60}},{{"MissionID":{},"Name":"Mission_Delivery_name","PassengerMission":false,"Expires":60}},{{"MissionID":3,"Name":"Mission_Delivery_name","PassengerMission":false,"Expires":60}},{{"MissionID":4,"Name":"Mission_Massacre_name","PassengerMission":false,"Expires":0}}],"Failed":[],"Complete":[]}}"#, u64::MAX),
		r#"{"event":"MissionCompleted","MissionID":3,"Name":"Mission_Delivery_name","Faction":"Synthetic Union","Reward":90}"#.into(),
		format!(r#"{{"event":"CargoDepot","MissionID":{},"UpdateType":"WingUpdate","ItemsCollected":6,"ItemsDelivered":4,"TotalItemsToDeliver":10,"Progress":0.2}}"#, u64::MAX),
	]
	.iter()
	.zip(1..)
	.map(|(line, sequence)| {
		let time = format!(r#"{{"timestamp":"2026-01-01T00:0{sequence}:00Z","#);
		rec(sequence, &line.replacen('{', &time, 1))
	})
	.collect()
}

#[tokio::test]
async fn missions_page_by_view_and_rebuild_after_a_restart() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let records = batch(mission_records());
	app.store.lock().unwrap().ingest(records).unwrap();
	let live = router(app.clone());
	let (status, first) = read_missions(&live, "?limit=2").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(
		first["missions"],
		json!({
			"open":3, "expired":1, "ended":1,
			"offered_reward":{"credits":100,"missions_without_stated_reward":1},
			"last_listed":{"event":"Missions","sequence":"4","observed_at":"2026-01-01T00:04:00Z"},
		})
	);
	assert_eq!(first["page"]["next_offset"], 2);
	let rows = first["page"]["rows"].as_array().unwrap();
	assert_eq!(rows[0]["mission_id"], u64::MAX.to_string());
	assert_eq!(rows[0]["expires_at"], "9999-01-01T00:00:00Z");
	assert_eq!(rows[0]["expired"], false);
	assert_eq!(rows[0]["cargo_progress"]["items_remaining"], 6);
	assert_eq!(rows[0]["cargo_progress"]["source"]["sequence"], "6");
	assert_eq!(rows[1]["mission_id"], "4");
	assert_eq!(rows[1]["accepted"], Value::Null);
	assert_eq!(rows[1]["expired"], Value::Null);
	assert!(rows[1].get("since").is_none());
	assert_eq!(first["coverage"]["processed_through"], "6");
	for flag in ["transport_gap", "truncated", "missions_may_be_outdated"] {
		assert_eq!(first["coverage"][flag], false, "{flag}");
	}
	let (_, last) = read_missions(&live, "?offset=2").await;
	assert_eq!(last["page"]["rows"][0]["mission_id"], "1");
	assert_eq!(last["page"]["rows"][0]["expired"], true);
	assert_eq!(last["page"]["next_offset"], Value::Null);
	let (_, ended) = read_missions(&live, "?view=ended").await;
	let row = &ended["page"]["rows"][0];
	assert_eq!(row["outcome"], "completed");
	assert_eq!(
		(&row["reward"], &row["reward_paid"]),
		(&json!(100), &json!(90))
	);
	assert_eq!(row["ended"]["sequence"], "5");

	drop((live, app));
	let rebuilt = router(query_test_app(&temp));
	for (query, before) in [
		("?limit=2", first),
		("?offset=2", last),
		("?view=ended", ended),
	] {
		assert_eq!(read_missions(&rebuilt, query).await.1, before, "{query}");
	}
}

#[tokio::test]
async fn missions_refuse_bad_queries_and_report_missing_records() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let ingest = |record| {
		let mut store = app.store.lock().unwrap();
		store.ingest(batch(vec![record])).unwrap();
	};
	let router = router(app.clone());
	for invalid in [
		"?limit=0",
		"?limit=51",
		"?view=failed",
		"?offset=-1",
		"?unexpected=true",
	] {
		let (status, body) = read_missions(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_missions_query", "{invalid}");
	}
	// An empty journal must not read as a commander without missions.
	let (_, empty) = read_missions(&router, "").await;
	assert_eq!(empty["missions"]["open"], 0);
	assert_eq!(empty["missions"]["last_listed"], Value::Null);
	assert_eq!(empty["coverage"]["missions_may_be_outdated"], true);
	for record in mission_records() {
		ingest(record);
	}
	// Record 7 never arrived, so record 8 waits.
	ingest(rec(8, r#"{"event":"MissionFailed","MissionID":4}"#));
	let (_, gap) = read_missions(&router, "").await;
	assert_eq!(gap["coverage"]["transport_gap"], true);
	assert_eq!(gap["coverage"]["missions_may_be_outdated"], true);
	assert_eq!(gap["page"]["rows"][0]["may_be_outdated"], true);
	assert_eq!(gap["missions"]["open"], 3);
	// It was torn. The failure applies, and the doubt stays until the next list.
	ingest(rec(7, r#"{"event":"MissionRedir"#));
	let (_, torn) = read_missions(&router, "?view=ended").await;
	assert_eq!(torn["coverage"]["transport_gap"], false);
	assert_eq!(torn["coverage"]["missions_may_be_outdated"], true);
	assert_eq!(torn["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(torn["page"]["rows"][0]["outcome"], "failed");
	ingest(rec(
		9,
		r#"{"event":"Missions","Active":[],"Failed":[],"Complete":[]}"#,
	));
	let (_, listed) = read_missions(&router, "").await;
	assert_eq!(listed["coverage"]["missions_may_be_outdated"], false);
	assert_eq!(listed["missions"]["open"], 0);
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 10;
	assert_eq!(
		read_missions(&router, "").await.0,
		StatusCode::SERVICE_UNAVAILABLE
	);
}

#[tokio::test]
async fn unsold_data_refuses_bad_pages_and_reports_missing_records() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let ingest = |record| {
		let mut store = app.store.lock().unwrap();
		store.ingest(batch(vec![record])).unwrap();
	};
	ingest(unsold_scan(1, 41, "Alpha"));
	let router = router(app.clone());
	for invalid in [
		"?limit=0",
		"?limit=51",
		"?view=sales&limit=11",
		"?view=bodies",
		"?offset=-1",
		"?unexpected=true",
	] {
		let (status, body) = read_unsold(&router, invalid).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
		assert_eq!(body["error"], "invalid_unsold_data_query", "{invalid}");
	}
	// Record 2 never arrived, so nothing after record 1 is applied.
	ingest(unsold_scan(3, 43, "Gamma"));
	let (status, gap) = read_unsold(&router, "").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(gap["coverage"]["transport_gap"], true);
	assert_eq!(gap["coverage"]["holdings_may_be_overstated"], true);
	assert_eq!(gap["coverage"]["processed_through"], "1");
	assert_eq!(gap["coverage"]["received_through"], "1");
	assert_eq!(gap["page"]["total"], 1);
	ingest(unsold_scan(2, 42, "Beta"));
	let (_, filled) = read_unsold(&router, "").await;
	assert_eq!(filled["coverage"]["transport_gap"], false);
	assert_eq!(filled["page"]["total"], 3);
	assert_eq!(filled["coverage"]["truncated"], false);
	assert_eq!(filled["coverage"]["holdings_may_be_overstated"], false);
	// Neither a torn line nor a malformed sale can pass as a full reduction.
	ingest(rec(4, r#"{"event":"MultiSellExplorationData","Disc"#));
	ingest(rec(5, r#"{"event":"MultiSellExplorationData"}"#));
	let (_, partial) = read_unsold(&router, "").await;
	assert_eq!(partial["coverage"]["processed_through"], "5");
	assert_eq!(partial["coverage"]["truncated"], true);
	assert_eq!(partial["coverage"]["holdings_may_be_overstated"], true);
	assert_eq!(partial["coverage"]["omitted"]["unreadable_lines"], 1);
	assert_eq!(partial["coverage"]["omitted"]["invalid_sales"], 1);
	assert_eq!(partial["unsold"]["last_death"], Value::Null);
	ingest(rec(
		6,
		r#"{"event":"Died","timestamp":"2026-01-01T00:06:00Z"}"#,
	));
	let (_, dead) = read_unsold(&router, "").await;
	assert_eq!(
		dead["unsold"]["last_death"],
		json!({
			"evidence":{"sequence":"6","observed_at":"2026-01-01T00:06:00Z"},
			"vehicle":"unknown", "rule":"exploration_possibly_lost",
		})
	);
	// A stored record that the index lacks makes the read unavailable.
	app.store.lock().unwrap().received_through = 7;
	assert_eq!(
		read_unsold(&router, "").await.0,
		StatusCode::SERVICE_UNAVAILABLE
	);
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL galaxy HTTP fixture; no edda-dev access"]
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn galaxy_route_queries_fixture_with_restricted_reader() -> anyhow::Result<()> {
	use axum::{
		body::{Body, to_bytes},
		http::Request,
	};
	use tower::ServiceExt;
	let mut database = edda_test_support::TestDatabase::create().await?;
	let role = format!("{}_reader", database.name());
	database.register_role_cleanup(vec![role.clone()])?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql(&format!("CREATE ROLE {role} LOGIN; REVOKE CREATE ON SCHEMA public FROM PUBLIC; REVOKE CREATE ON DATABASE {} FROM PUBLIC; GRANT CONNECT ON DATABASE {} TO {role};", database.name(), database.name())).execute(&mut db).await?;
	edda_galaxy::grant_reader(&mut db, &role).await?;
	for (id, name, x) in [(42, "Near", 3), (43, "Far", 30)] {
		edda_galaxy::ingest_spansh_system(&mut db, &json!({"id64":id,"name":name,"date":"2026-10-31T00:00:00Z","coords":{"x":x,"y":0,"z":0},"stations":[{"id":id+100,"name":"Fixture port","type":"Coriolis Starport","distanceToArrival":100-x,"updateTime":"2026-10-31T00:00:00Z","market":{"updateTime":"2026-10-31T00:00:00Z","commodities":[{"name":"Gold","symbol":"gold","stock":50,"buyPrice":100,"sellPrice":90}]}}]}), "fixture").await?;
	}
	let temp = Temp::new();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(Store::open(temp.0.clone(), "collector".into())?)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			None,
			false,
		)?,
		commander_id: CommanderId::new("synthetic")?,
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(0),
		shutdown,
	};
	let router = crate::galaxy::router(app.clone(), Some(database.name()), Some(&role))?;
	for (query, count, distance) in [
		(json!({"commodity":"Gold","center":[0,0,0]}), 2, 3.0),
		(json!({"commodity":"polonium","center":[0,0,0]}), 0, 0.0),
		(
			json!({"commodity":"Gold","center":[0,0,0],"min_pad":"large","max_arrival_ls":70,"allow_inferred_pads":true}),
			1,
			30.0,
		),
	] {
		let response = router
			.clone()
			.oneshot(
				Request::post("/v1/galaxy/find-commodity")
					.header("authorization", "Bearer synthetic-reader-audience-token")
					.body(Body::from(query.to_string()))?,
			)
			.await?;
		assert_eq!(response.status(), 200);
		let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
		assert_eq!(value["results"].as_array().unwrap().len(), count);
		if count > 0 {
			assert_eq!(value["results"][0]["distance_ly"], distance);
			assert_eq!(value["results"][0]["commodity_symbol"], "gold");
			assert_eq!(value["results"][0]["commodity"]["buyPrice"], 100);
			assert!(value["results"][0]["observation_age_seconds"].is_number());
			assert!(!value["results"][0]["provenance"].is_null());
			assert_eq!(value["coverage"], "partial");
			if count == 1 {
				assert_eq!(value["results"][0]["pad_basis"], "inferred_from_type");
				assert_eq!(value["results"][0]["distance_to_arrival_ls"], 70);
			}
		}
	}
	app.store.lock().unwrap().ingest(batch(vec![rec(
		1,
		r#"{"event":"Location","StarPos":[30,0,0],"StarSystem":"Far","SystemAddress":43}"#,
	)]))?;
	let response = router
		.clone()
		.oneshot(
			Request::post("/v1/galaxy/find-commodity")
				.header("authorization", "Bearer synthetic-reader-audience-token")
				.body(Body::from(r#"{"commodity":"gold"}"#))?,
		)
		.await?;
	assert_eq!(response.status(), 200);
	let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
	assert_eq!(value["results"][0]["system_name"], "Far");
	assert_eq!(value["results"][0]["distance_ly"], 0.0);
	assert_eq!(value["center_context"]["kind"], "last_confirmed_commander");
	assert_eq!(
		value["center_context"]["location"]["star_pos_ly"],
		json!([30.0, 0.0, 0.0])
	);
	// A dormant write grant must refuse even though sessions default to read-only.
	sqlx::query(&format!("GRANT UPDATE ON edda_galaxy.entity TO {role}"))
		.execute(&mut db)
		.await?;
	let unsafe_router = crate::galaxy::router(app.clone(), Some(database.name()), Some(&role))?;
	let response = unsafe_router
		.oneshot(
			Request::post("/v1/galaxy/find-commodity")
				.header("authorization", "Bearer synthetic-reader-audience-token")
				.body(Body::from(r#"{"commodity":"gold","center":[0,0,0]}"#))?,
		)
		.await?;
	assert_eq!(
		response.status(),
		503,
		"public reader with writes must be refused"
	);
	// Default-read-only alone cannot neutralize an executable definer capability.
	sqlx::raw_sql(&format!("REVOKE UPDATE ON edda_galaxy.entity FROM {role}; CREATE FUNCTION edda_galaxy.unsafe_fixture() RETURNS integer LANGUAGE sql SECURITY DEFINER AS 'SELECT 1';"))
		.execute(&mut db).await?;
	let unsafe_router = crate::galaxy::router(app, Some(database.name()), Some(&role))?;
	let response = unsafe_router
		.oneshot(
			Request::post("/v1/galaxy/find-commodity")
				.header("authorization", "Bearer synthetic-reader-audience-token")
				.body(Body::from(r#"{"commodity":"gold","center":[0,0,0]}"#))?,
		)
		.await?;
	assert_eq!(
		response.status(),
		503,
		"galaxy definer capability must be refused"
	);
	Ok(())
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "the same hub proves reader authorization and unchanged live subscriber capacity"
)]
async fn recent_events_route_requires_a_reader_and_uses_no_live_subscriber_slot() {
	use axum::{
		body::{Body, to_bytes},
		http::{Request, header},
	};
	use edda_events::StreamMessage;
	use tower::ServiceExt;

	let temp = Temp::new();
	let store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let hub = Hub::new(0);
	let router = router(App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(
			"synthetic-collector-audience-token",
			"synthetic-reader-audience-token",
			Some("synthetic-interest-audience-token"),
			false,
		)
		.unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: hub.clone(),
		shutdown,
	});
	let subscriptions: Vec<_> = (0..edda_events::MAX_SUBSCRIBERS)
		.map(|_| hub.subscribe(vec![], 1).unwrap())
		.collect();
	let send = |path: String, token: Option<&str>| {
		let mut req = Request::get(path);
		if let Some(token) = token {
			req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
		}
		router.clone().oneshot(req.body(Body::empty()).unwrap())
	};

	let path = "/v1/commander/events/recent";
	for token in [
		None,
		Some("synthetic-collector-audience-token"),
		Some("synthetic-interest-audience-token"),
	] {
		let response = send(path.to_owned(), token).await.unwrap();
		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	}

	let reader = Some("synthetic-reader-audience-token");
	for query in [
		"after=",
		"after=%2B1",
		"after=-1",
		"after=1.5",
		"after=18446744073709551616",
		"after=1&after=2",
		"limit=0",
		"limit=101",
		"limit=bad",
		"types=Scan,,Docked",
		"unknown=1",
	] {
		let response = send(format!("{path}?{query}"), reader).await.unwrap();
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	}

	let event = JournalEvent {
		id: "fixture".into(),
		sequence: 1,
		kind: "Scan".into(),
		observed_at: None,
		received_at_unix: 0,
		system_address: None,
		payload: json!({"event":"Scan","SystemAddress":u64::MAX}),
		replay: false,
	};
	hub.publish(event.clone());
	hub.publish(JournalEvent {
		sequence: 2,
		kind: "Docked".into(),
		..event.clone()
	});
	let response = send(format!("{path}?after=0&types=Scan&limit=1"), reader)
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::OK);
	assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	let body = to_bytes(response.into_body(), 4096).await.unwrap();
	let page: Value = serde_json::from_slice(&body).unwrap();
	assert_eq!(
		page,
		json!({
			"live_only_stream": true,
			"ring": {"capacity_frames":256,"capacity_bytes":1_048_576,"retained":2,"oldest_sequence":1,"latest_sequence":2},
			"frames": [StreamMessage::Event {event}],
			"next_after": 2,
			"has_more": false,
			"gap": null,
		})
	);
	assert!(hub.subscribe(vec![], 1).is_err());
	drop(subscriptions);
	assert!(hub.subscribe(vec![], 1).is_ok());
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "the same captured evidence proves haul advice leaves the depot reports unchanged"
)]
async fn construction_haul_reader_route_uses_captured_stock_without_changing_reports() {
	use axum::{
		body::{Body, to_bytes},
		http::Request,
	};
	use edda_journal_protocol::CompanionSnapshot;
	use sha2::{Digest, Sha256};
	use tower::ServiceExt;

	const READER: &str = "synthetic-reader-audience-token";
	const COLLECTOR: &str = "synthetic-collector-audience-token";
	const INTEREST: &str = "synthetic-interest-audience-token";
	const HAUL: &str = "/v1/commander/construction/haul";

	let temp = Temp::new();
	let mut store = Store::open(temp.0.clone(), "collector".into()).unwrap();
	store.ingest(batch(vec![
		rec(1, r#"{"event":"Docked","MarketID":42,"StationName":"Depot"}"#),
		rec(2, r#"{"event":"ColonisationConstructionDepot","MarketID":42,"timestamp":"2026-10-31T22:00:00Z","ResourcesRequired":[{"Name":"steel","RequiredAmount":20,"ProvidedAmount":5}]}"#),
	])).unwrap();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let app = App {
		store: Arc::new(Mutex::new(store)).into(),
		read_slots: store_reads::slots(),
		freshness: None,
		credentials: Credentials::new(COLLECTOR, READER, Some(INTEREST), false).unwrap(),
		commander_id: CommanderId::new("synthetic").unwrap(),
		collector_id: Arc::new("collector".into()),
		hub: Hub::new(2),
		shutdown,
	};
	let router =
		router(app.clone()).merge(crate::companion::router(temp.0.join("companion"), app).unwrap());
	let get = |suffix: &str, token: &str| {
		Request::get(format!("{HAUL}{suffix}"))
			.header("authorization", format!("Bearer {token}"))
			.body(Body::empty())
			.unwrap()
	};
	for token in [COLLECTOR, INTEREST, "unrecognized"] {
		let response = router
			.clone()
			.oneshot(get("?cargo_capacity=10", token))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
		assert_eq!(response.headers()["cache-control"], "no-store");
	}
	for query in [
		"",
		"?cargo_capacity=0",
		"?cargo_capacity=4097",
		"?cargo_capacity=1&max_market_age_seconds=59",
		"?cargo_capacity=1&market_id=042",
		"?cargo_capacity=1&market_id=42&station_name=Depot",
	] {
		let response = router.clone().oneshot(get(query, READER)).await.unwrap();
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
		assert_eq!(response.headers()["cache-control"], "no-store");
	}

	let timestamp: chrono::DateTime<chrono::Utc> = std::time::SystemTime::now().into();
	let content = json!({
		"MarketID":u64::MAX, "StationName":"Supply", "StarSystem":"Synthetic",
		"timestamp":timestamp.to_rfc3339(),
		"Items":[{"Name":"$STEEL_NAME;","Stock":12,"BuyPrice":1}]
	})
	.to_string();
	let snapshot = CompanionSnapshot {
		schema_version: 1,
		collector_id: "collector".into(),
		name: "Market.json".into(),
		captured_at_unix: 1,
		sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
		content,
	};
	let upload = Request::post("/v1/collector/files")
		.header("authorization", format!("Bearer {COLLECTOR}"))
		.header("content-type", "application/json")
		.body(Body::from(serde_json::to_vec(&snapshot).unwrap()))
		.unwrap();
	assert_eq!(
		router.clone().oneshot(upload).await.unwrap().status(),
		StatusCode::OK
	);

	for query in [
		"?cargo_capacity=10",
		"?cargo_capacity=10&station_name=depot",
		"?cargo_capacity=10&market_id=42",
	] {
		let response = router.clone().oneshot(get(query, READER)).await.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(response.headers()["cache-control"], "no-store");
		let body: Value =
			serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
		assert_eq!(body["status"], "ok");
		assert_eq!(body["site"]["market_id"], "42");
		assert_eq!(body["site"]["latest_observation"]["sequence"], "2");
		assert_eq!(body["market"]["market_id"], u64::MAX.to_string());
		assert_eq!(body["market"]["snapshot_id"], snapshot.sha256);
		assert_eq!(body["total_units"], 10);
		assert_eq!(body["load"][0]["remaining"], 15);
		assert_eq!(body["load"][0]["stock"], 12);
	}
	let response = router
		.oneshot(get("?cargo_capacity=10&market_id=43", READER))
		.await
		.unwrap();
	let body: Value =
		serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
	assert_eq!(body["status"], "no_report");
	assert_eq!(body["load"], json!([]));
}

/// Creates the typed tables with some Spansh records and lets a role read them.
pub(crate) async fn typed_galaxy(
	db: &mut sqlx::PgConnection,
	writer: sqlx::PgConnection,
	reader: &str,
	systems: &[Value],
) -> anyhow::Result<()> {
	edda_galaxy_store::install(db).await?;
	sqlx::raw_sql(&format!(
		"GRANT USAGE ON SCHEMA galaxy TO {reader};
		GRANT SELECT ON ALL TABLES IN SCHEMA galaxy TO {reader}"
	))
	.execute(db)
	.await?;
	let reports = systems
		.iter()
		.map(|system| edda_galaxy_model::spansh::read(system.to_string().as_bytes()))
		.collect::<Result<Vec<_>, _>>()?;
	edda_galaxy_store::Writer::new(writer)
		.await?
		.reports(reports)
		.await?;
	Ok(())
}

/// 64 systems in a database without the retained tables, for `directory_reader`.
async fn directory_galaxy(database: &edda_test_support::IsolatedDatabase) -> anyhow::Result<()> {
	/// The largest address of a system, far beyond the numbers of JavaScript.
	const LARGEST: u64 = (1 << 55) - 1;

	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db).await?;
	sqlx::query("CREATE ROLE directory_reader LOGIN")
		.execute(&mut db)
		.await?;
	let systems: Vec<_> = (0..64)
		.map(|n| {
			json!({
				"id64": LARGEST - n,
				"name": format!("Fixture {n:02}"),
				"coords": {"x": n, "y": 0, "z": 1},
				"date": "2025-01-01T00:00:00Z",
				"population": n,
				"stations": [{"id": n + 1, "name": "Port", "updateTime": "2025-01-01T00:00:00Z"}]
			})
		})
		.collect();
	typed_galaxy(
		&mut db,
		database.connect().await?,
		"directory_reader",
		&systems,
	)
	.await?;
	edda_test_support::drop_retained_tables(&mut db).await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL directory HTTP fixture"]
async fn galaxy_directory_routes() -> anyhow::Result<()> {
	use axum::{
		body::{Body, to_bytes},
		http::Request,
	};
	use tower::ServiceExt;

	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	directory_galaxy(&database).await?;
	let pool = sqlx::PgPool::connect_lazy_with(database.options().username("directory_reader"));
	let temp = Temp::new();
	let router = crate::galaxy::directory_router(query_test_app(&temp), Some(pool.clone()));
	for (path, status, count) in [
		("/v1/galaxy/systems?q=fIXTure&limit=3", 200, Some(3)),
		("/v1/galaxy/systems?q=Fixture&limit=1000", 200, Some(50)),
		("/v1/galaxy/systems?q=missing", 200, Some(0)),
		("/v1/galaxy/systems?q=", 400, None),
		("/v1/galaxy/systems", 400, None),
		("/v1/galaxy/systems?q=Fixture&limit=0", 400, None),
		(
			"/v1/galaxy/systems?x0=8&z0=0&x1=12&z1=2&limit=2",
			200,
			Some(2),
		),
		("/v1/galaxy/systems?x0=12&z0=0&x1=8&z1=2", 400, None),
		("/v1/galaxy/systems?x0=8&z0=0&x1=8&z1=2", 400, None),
		("/v1/galaxy/systems?x0=NaN&z0=0&x1=8&z1=2", 400, None),
		("/v1/galaxy/systems?x0=8&z0=0&x1=inf&z1=2", 400, None),
		("/v1/galaxy/systems?x0=8&z0=0&x1=12", 400, None),
		(
			"/v1/galaxy/systems?q=Fixture&x0=8&z0=0&x1=12&z1=2",
			400,
			None,
		),
		("/v1/galaxy/systems?q=Fixture&limit=-1", 400, None),
		("/v1/galaxy/system/-1", 400, None),
		("/v1/galaxy/system/36028797018963967", 200, None),
		("/v1/galaxy/system/18446744073709551615", 404, None),
		("/v1/galaxy/system/1", 404, None),
		("/v1/galaxy/system/18446744073709551616", 400, None),
	] {
		let response = router
			.clone()
			.oneshot(
				Request::get(path)
					.header("authorization", "Bearer synthetic-reader-audience-token")
					.body(Body::empty())?,
			)
			.await?;
		assert_eq!(response.status().as_u16(), status, "{path}");
		if status == 200 {
			let value: Value =
				serde_json::from_slice(&to_bytes(response.into_body(), 16384).await?)?;
			if let Some(count) = count {
				let systems = value["systems"].as_array().unwrap();
				assert_eq!(systems.len(), count, "{path}");
				assert_eq!(value["search_complete"], count == 0, "{path}");
				if path.contains("x0=") {
					assert_eq!(systems[0]["position_ly"], json!([10, 0, 1]));
				} else if count > 0 {
					assert_eq!(systems[0]["address"], "36028797018963967");
				}
			} else {
				assert_eq!(value["address"], "36028797018963967");
				assert_eq!(value["name"], "Fixture 00");
				assert_eq!(value["population"], 0);
				assert_eq!(value["allegiance"], Value::Null);
				assert_eq!(value["stations"][0]["name"], "Port");
				assert_eq!(value["bodies"], Value::Null);
			}
		}
	}
	let response = router
		.oneshot(Request::get("/v1/galaxy/systems?q=Fixture").body(Body::empty())?)
		.await?;
	assert_eq!(response.status().as_u16(), 401);

	galaxy_directory_trusted_access(&temp, pool).await?;
	pg.stop().await?;
	Ok(())
}

/// Trusted-device dashboards reach the directory like their other feeds.
async fn galaxy_directory_trusted_access(temp: &Temp, pool: sqlx::PgPool) -> anyhow::Result<()> {
	use axum::{body::Body, http::Request};
	use tower::ServiceExt;

	let trusted = crate::dashboard::router_with_options(
		query_test_app(temp),
		None,
		Some(pool),
		&crate::dashboard::Options {
			trusted_devices: true,
			..Default::default()
		},
	)?;
	for (auth, origin, status) in [
		(None, None, 200),
		// A token that a client still sends takes nothing away.
		(Some("Bearer synthetic-reader-audience-token"), None, 200),
		(None, Some("http://other.local"), 403),
	] {
		let mut request =
			Request::get("/v1/galaxy/systems?q=Fixture&limit=1").header("host", "edda.local");
		if let Some(auth) = auth {
			request = request.header("authorization", auth);
		}
		if let Some(origin) = origin {
			request = request.header("origin", origin);
		}
		let response = trusted
			.clone()
			.oneshot(request.body(Body::empty())?)
			.await?;
		assert_eq!(response.status().as_u16(), status, "{auth:?} {origin:?}");
	}
	Ok(())
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture verifies route APIs through capture, journal replay and restart"
)]
async fn plotted_routes_follow_the_processed_archive_and_survive_restart() {
	use axum::{
		Router,
		body::{Body, to_bytes},
		http::Request,
	};
	use edda_journal_protocol::CompanionSnapshot;
	use sha2::{Digest, Sha256};
	use tower::ServiceExt;

	const READER: &str = "synthetic-reader-audience-token";
	const COLLECTOR: &str = "synthetic-collector-audience-token";
	const HISTORY: &str = "/v1/commander/routes";
	const CURRENT: &str = "/v1/commander/routes/current";

	let temp = Temp::new();
	let (_sender, shutdown) = tokio::sync::watch::channel(false);
	let open = || {
		let store = Arc::new(Mutex::new(
			Store::open(temp.0.clone(), "collector".into()).unwrap(),
		));
		let app = App {
			store: store.clone().into(),
			read_slots: store_reads::slots(),
			freshness: None,
			credentials: Credentials::new(COLLECTOR, READER, None, false).unwrap(),
			commander_id: CommanderId::new("synthetic").unwrap(),
			collector_id: Arc::new("collector".into()),
			hub: Hub::new(0),
			shutdown: shutdown.clone(),
		};
		(
			crate::companion::router(temp.0.join("companion"), app).unwrap(),
			store,
		)
	};
	let get = async |router: &Router, path: &str| {
		let response = router
			.clone()
			.oneshot(
				Request::get(path)
					.header("authorization", format!("Bearer {READER}"))
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(response.headers()["cache-control"], "no-store");
		serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 65536).await.unwrap())
			.unwrap()
	};
	let upload = async |router: &Router, timestamp: &str, targets: &[&str]| {
		let waypoints: Vec<_> = targets
			.iter()
			.map(|target| {
				json!({
					"StarSystem":target, "SystemAddress":u64::MAX,
					"StarPos":[1.5,2.0,3.0], "StarClass":"N",
				})
			})
			.collect();
		let content = json!({"timestamp":timestamp,"Route":waypoints}).to_string();
		let snapshot = CompanionSnapshot {
			schema_version: 1,
			collector_id: "collector".into(),
			name: "NavRoute.json".into(),
			captured_at_unix: 200,
			sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
			content,
		};
		let response = router
			.clone()
			.oneshot(
				Request::post("/v1/collector/files")
					.header("authorization", format!("Bearer {COLLECTOR}"))
					.header("content-type", "application/json")
					.body(Body::from(serde_json::to_vec(&snapshot).unwrap()))
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		snapshot.sha256
	};
	let journal = |sequence, event, timestamp| {
		let mut record = json!({"event":event,"timestamp":timestamp});
		if event == "FSDJump" {
			record["SystemAddress"] = json!(u64::MAX);
			record["StarPos"] = json!([1.5, 2.0, 3.0]);
		}
		rec(sequence, &record.to_string())
	};
	let (router, store) = open();
	assert_eq!(get(&router, CURRENT).await["status"], "never_captured");
	let unauthorized = router
		.clone()
		.oneshot(
			Request::get(CURRENT)
				.header("authorization", format!("Bearer {COLLECTOR}"))
				.body(Body::empty())
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

	let empty = "2025-12-31T23:59:59Z";
	upload(&router, empty, &[]).await;
	assert_eq!(
		get(&router, CURRENT).await["clear"],
		json!({"timestamp":empty,"source":"file"})
	);

	let first = "2026-01-01T00:00:00Z";
	let second = "2026-01-01T00:01:00Z";
	let clear = "2026-01-01T00:02:00Z";
	store
		.lock()
		.unwrap()
		.ingest(batch(vec![journal(1, "NavRoute", first)]))
		.unwrap();
	let missed = get(&router, CURRENT).await;
	assert_eq!(missed["status"], "unobserved");
	assert!(missed["route"]["waypoints"].is_null());
	let digest = upload(
		&router,
		first,
		&["Start", "Intermediate", "First destination"],
	)
	.await;
	assert_eq!(
		upload(
			&router,
			first,
			&["Start", "Intermediate", "First destination"]
		)
		.await,
		digest
	);
	let active = get(&router, &format!("{CURRENT}?offset=1&limit=1")).await;
	assert_eq!(active["status"], "active");
	assert_eq!(active["route"]["route_id"], format!("{first}:{digest}"));
	assert_eq!(
		active["route"]["waypoints"][0]["system_address"],
		u64::MAX.to_string()
	);
	assert_eq!(
		active["route"]["waypoints"][0]["star_pos"],
		json!([1.5, 2.0, 3.0])
	);
	assert_eq!(active["route"]["page"]["next_offset"], 2);
	store
		.lock()
		.unwrap()
		.ingest(batch(vec![journal(2, "FSDJump", "2026-01-01T00:00:55Z")]))
		.unwrap();
	assert_eq!(
		get(&router, CURRENT).await["route"]["route_id"],
		active["route"]["route_id"]
	);

	upload(
		&router,
		"2026-01-01T00:01:02Z",
		&["Intermediate", "Second destination"],
	)
	.await;
	store
		.lock()
		.unwrap()
		.ingest(batch(vec![
			journal(3, "NavRoute", second),
			journal(4, "FSDJump", "2026-01-01T00:01:59Z"),
			journal(5, "NavRouteClear", clear),
		]))
		.unwrap();
	let history = get(&router, HISTORY).await;
	assert_eq!(history["routes"].as_array().unwrap().len(), 2);
	assert_eq!(history["routes"][0]["plotted_at"], second);
	assert_eq!(history["routes"][0]["cleared_at"], clear);
	assert_eq!(
		history["routes"][0]["last_system"]["star_system"],
		"Second destination"
	);
	assert_eq!(history["routes"][1]["plotted_at"], first);
	assert_eq!(history["routes"][1]["ended_at"], second);
	assert_eq!(history["routes"][1]["end_reason"], "replotted");
	assert_eq!(get(&router, CURRENT).await["status"], "cleared");
	upload(&router, clear, &[]).await;
	let current = get(&router, CURRENT).await;
	assert_eq!(
		current["clear"],
		json!({"timestamp":clear,"source":"journal"})
	);

	drop((router, store));
	let (reopened, _store) = open();
	assert_eq!(get(&reopened, HISTORY).await, history);
	assert_eq!(get(&reopened, CURRENT).await, current);
}
