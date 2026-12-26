//! Contract and security checks. Nothing here opens a network connection.
use super::{webhook::*, *};
use edd_events::JournalEvent;
use rmcp::ServiceExt;
use std::sync::atomic::{AtomicU16, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const CALLBACK: &str = "https://callback.example/test";

fn secret(key: &str) -> String {
	use base64::Engine;
	format!(
		"whsec_{}",
		base64::engine::general_purpose::STANDARD.encode(key)
	)
}

fn first_secret() -> String {
	secret("synthetic-test-key-never-live-1234")
}

struct Sent {
	target: Target,
	event_id: String,
	body: Vec<u8>,
}

struct Fixture {
	directory: tempfile::TempDir,
	push: Option<Push>,
	sent: Arc<Mutex<Vec<Sent>>>,
	status: Arc<AtomicU16>,
}

impl Fixture {
	fn new() -> Self {
		let mut fixture = Self {
			directory: tempfile::tempdir().unwrap(),
			push: None,
			sent: Arc::default(),
			status: Arc::new(AtomicU16::new(204)),
		};
		fixture.restart(10);
		fixture
	}

	fn sender(&self) -> Sender {
		let (sent, status) = (Arc::clone(&self.sent), Arc::clone(&self.status));
		Box::new(move |message| {
			let (sent, status) = (Arc::clone(&sent), Arc::clone(&status));
			Box::pin(async move {
				let body: Value = serde_json::from_slice(&message.body)?;
				sent.lock().unwrap().push(Sent {
					target: message.target,
					event_id: message.event_id,
					body: message.body,
				});
				Ok(if body["type"] == "verification" {
					Reply {
						status: 200,
						body: json!({"challenge": body["challenge"]})
							.to_string()
							.into_bytes(),
					}
				} else {
					Reply {
						status: status.load(Ordering::Relaxed),
						body: Vec::new(),
					}
				})
			})
		})
	}

	fn restart(&mut self, latest: u64) {
		self.push = None;
		let push =
			Push::with_sender(self.directory.path(), None, self.sender(), Duration::ZERO).unwrap();
		push.store()
			.message(
				StreamMessage::Ready {
					schema_version: 1,
					live_only: true,
					latest_sequence: latest,
				},
				unix_now(),
			)
			.unwrap();
		self.push = Some(push);
	}

	fn push(&self) -> &Push {
		self.push.as_ref().unwrap()
	}

	fn message(&self, event: JournalEvent) {
		self.push()
			.store()
			.message(StreamMessage::Event { event }, unix_now())
			.unwrap();
	}

	async fn deliver(&self) -> bool {
		self.push().deliver_one().await.unwrap()
	}

	fn last(&self) -> Value {
		serde_json::from_slice(&self.sent.lock().unwrap().last().unwrap().body).unwrap()
	}

	fn status(&self) -> Value {
		self.push().status().unwrap()
	}

	fn objective(&self) -> Value {
		self.push().context().unwrap()["objective"].clone()
	}

	fn arm(&self, now: f64, args: &ObjectiveArgs) -> Value {
		self.push()
			.store()
			.edit_context(|context, latest| companion::set_objective(context, args, latest, now))
			.unwrap()["objective"]
			.clone()
	}
}

fn event(sequence: u64, kind: &str) -> JournalEvent {
	JournalEvent {
		id: format!("source-{sequence}"),
		sequence,
		kind: kind.into(),
		observed_at: Some("2026-10-25T06:02:05Z".into()),
		received_at_unix: 1_792_908_125,
		system_address: None,
		payload: json!({"event": kind, "private_text": "DO NOT FORWARD"}),
		replay: false,
	}
}

fn docking(sequence: u64, when: f64, payload: &Value) -> JournalEvent {
	let mut full = json!({
		"event": "Docked",
		"StationName": "Example Port",
		"StarSystem": "Example System",
		"SystemAddress": u64::MAX,
		"MarketID": 9_007_199_254_740_993_u64,
	});
	for (key, value) in payload.as_object().unwrap() {
		full[key] = value.clone();
	}
	JournalEvent {
		observed_at: Some(iso(when)),
		payload: full,
		..event(sequence, "Docked")
	}
}

fn resolved() -> ObjectiveArgs {
	ObjectiveArgs {
		description: "Return to Example Port".into(),
		target_station: Some("Example Port".into()),
		target_system: Some("Example System".into()),
		target_system_address: Some(u64::MAX.to_string()),
		target_market_id: Some("9007199254740993".into()),
	}
}

fn params(types: &[&str], limit: &Value) -> Value {
	json!({
		"name": NAME,
		"arguments": {"types": types, "max_events": limit},
		"delivery": {"mode": "webhook", "url": CALLBACK, "secret": first_secret()},
	})
}

fn once() -> Value {
	params(&["Touchdown", "Disembark"], &json!(1))
}

fn ongoing() -> Value {
	params(&["Touchdown", "FSDJump", "Docked"], &Value::Null)
}

fn code(result: Result<Value>) -> i32 {
	result.unwrap_err().downcast::<ErrorData>().unwrap().code.0
}

#[tokio::test]
async fn delivers_only_new_matching_events_without_raw_payloads() {
	let fixture = Fixture::new();
	fixture.push().subscribe(once()).await.unwrap();
	fixture.message(event(10, "Touchdown")); // Not after the subscription.
	fixture.message(event(11, "Music"));
	fixture.message(JournalEvent {
		replay: true,
		..event(12, "Touchdown")
	});
	fixture.message(event(13, "Touchdown"));
	fixture.message(event(13, "Touchdown"));
	fixture.message(event(14, "Disembark")); // max_events is 1.
	assert!(fixture.deliver().await);
	assert!(!fixture.deliver().await);
	let delivered = fixture.last();
	assert_eq!(delivered["eventId"], "evt_source-13");
	assert_eq!(delivered["data"]["kind"], "Touchdown");
	assert!(delivered.get("type").is_none());
	assert!(!delivered.to_string().contains("DO NOT FORWARD"));
	let status = fixture.status();
	assert_eq!(status["subscriptions"][0]["delivered"], 1);
	for withheld in [
		first_secret().as_str(),
		"callback.example",
		"DO NOT FORWARD",
	] {
		assert!(!status.to_string().contains(withheld));
	}
}

#[tokio::test]
async fn ongoing_subscriptions_survive_refresh_and_bound_their_backlog() {
	let fixture = Fixture::new();
	fixture.push().subscribe(ongoing()).await.unwrap();
	for sequence in 11..36 {
		fixture.message(event(sequence, "Touchdown"));
		assert!(fixture.deliver().await);
	}
	fixture.push().subscribe(ongoing()).await.unwrap();
	fixture.message(event(36, "Touchdown"));
	assert!(fixture.deliver().await);
	let status = &fixture.status()["subscriptions"][0];
	assert!(status["arguments"]["max_events"].is_null());
	assert_eq!(
		(&status["captured"], &status["delivered"]),
		(&json!(26), &json!(26))
	);

	for sequence in 0..67 {
		fixture.message(event(40 + sequence, "Touchdown"));
	}
	let status = fixture.status();
	assert_eq!(status["pending_deliveries"], store::MAX_PENDING);
	assert_eq!(status["subscriptions"][0]["backlog_dropped"], 3);
}

#[tokio::test]
async fn a_slow_callback_does_not_block_ingestion() {
	let mut fixture = Fixture::new();
	fixture.push().subscribe(ongoing()).await.unwrap();
	fixture.message(event(11, "Touchdown"));
	let release = Arc::new(tokio::sync::Notify::new());
	let started = Arc::new(tokio::sync::Notify::new());
	let (wait, entered) = (Arc::clone(&release), Arc::clone(&started));
	fixture.push.as_mut().unwrap().send = Box::new(move |_| {
		let (wait, entered) = (Arc::clone(&wait), Arc::clone(&entered));
		Box::pin(async move {
			entered.notify_one();
			wait.notified().await;
			Ok(Reply {
				status: 204,
				body: Vec::new(),
			})
		})
	});
	tokio::join!(fixture.deliver(), async {
		started.notified().await;
		fixture.message(event(12, "Touchdown"));
		assert_eq!(fixture.status()["latest_sequence"], 12);
		release.notify_one();
	});
	assert_eq!(fixture.status()["pending_deliveries"], 1);
}

#[tokio::test]
async fn resolved_objectives_need_a_fresh_docking_at_both_ids() {
	let mut fixture = Fixture::new();
	let first = fixture.arm(100.0, &resolved());
	fixture
		.push()
		.remember(&NoteArgs {
			note: "Keep my return trip in context.".into(),
		})
		.unwrap();
	fixture.push().subscribe(ongoing()).await.unwrap();
	fixture.message(JournalEvent {
		payload: json!({"event": "FSDJump", "StarSystem": "Example System"}),
		..event(11, "FSDJump")
	});
	assert!(fixture.deliver().await);
	let snapshot = fixture.last()["data"]["context"].clone();
	assert_eq!(snapshot["objective"]["status"], "active");
	assert_eq!(snapshot["location"]["system"], "Example System");
	fixture.message(docking(12, 101.0, &json!({})));
	assert_eq!(fixture.objective()["status"], "completed");

	let second = fixture.arm(105.0, &resolved());
	assert_ne!(first["revision"], second["revision"]);
	assert_eq!(second["after_sequence"], 12);
	fixture.restart(12);
	for stale in [
		docking(12, 101.0, &json!({})),
		JournalEvent {
			replay: true,
			..docking(13, 108.0, &json!({}))
		},
		// A new sequence for an old observation, then the same second.
		docking(14, 101.0, &json!({})),
		docking(15, 105.0, &json!({})),
		docking(16, 109.0, &json!({"MarketID": 9_007_199_254_740_992_u64})),
		docking(17, 110.0, &json!({"SystemAddress": u64::MAX - 1})),
		docking(18, 111.0, &json!({"MarketID": null})),
	] {
		fixture.message(stale);
	}
	assert_eq!(fixture.objective(), second);
	fixture.message(docking(19, 112.0, &json!({"StationName": "Renamed"})));
	fixture.message(docking(20, 113.0, &json!({})));
	let context = fixture.push().context().unwrap();
	assert_eq!(context["objective"]["status"], "completed");
	assert_eq!(
		context["objective"]["completion_evidence"],
		json!({
			"kind": "Docked", "sequence": 19, "event_id": "source-19",
			"observed_at": iso(112.0), "objective_revision": second["revision"],
			"system_address": u64::MAX.to_string(), "market_id": "9007199254740993",
		})
	);
	assert_eq!(
		context["notes"][0]["text"],
		"Keep my return trip in context."
	);
}

#[test]
fn name_only_dockings_stay_unconfirmed() {
	let fixture = Fixture::new();
	fixture.arm(
		100.0,
		&ObjectiveArgs {
			target_system_address: None,
			target_market_id: None,
			..resolved()
		},
	);
	fixture.message(docking(11, 101.0, &json!({"StarSystem": "Other"})));
	assert!(fixture.objective()["unconfirmed_docking"].is_null());
	fixture.message(docking(12, 102.0, &json!({"StationName": "EXAMPLE PORT"})));
	let objective = fixture.objective();
	assert_eq!(objective["target_identity"], "name_only");
	assert_eq!(objective["status"], "active");
	assert!(objective["completion_evidence"].is_null());
	assert_eq!(
		objective["unconfirmed_docking"]["market_id"],
		"9007199254740993"
	);
}

#[test]
fn invalid_targets_keep_the_previous_objective() {
	let fixture = Fixture::new();
	let before = fixture.arm(100.0, &resolved());
	for (address, market) in [
		(None, Some("42")),
		(Some("18446744073709551616"), Some("3")),
		(Some("2"), Some("3e5")),
		(Some("02"), Some("3")),
		(Some(""), Some("3")),
	] {
		let args = ObjectiveArgs {
			target_system_address: address.map(Into::into),
			target_market_id: market.map(Into::into),
			..resolved()
		};
		fixture.push().set_objective(&args).unwrap_err();
	}
	assert_eq!(fixture.objective(), before);
}

#[test]
fn objectives_saved_without_a_revision_never_complete() {
	let fixture = Fixture::new();
	let legacy = json!({
		"description": "Legacy return", "target_station": "Example Port",
		"target_system": "Example System", "status": "active",
		"set_at": iso(100.0), "completion_evidence": null,
	});
	fixture
		.push()
		.store()
		.edit_context(|context, _| {
			context["objective"] = legacy.clone();
			Ok(())
		})
		.unwrap();
	fixture.message(docking(11, 101.0, &json!({})));
	assert_eq!(fixture.objective(), legacy);
}

#[test]
fn clearing_drops_only_an_active_objective_and_notes_are_bounded() {
	let mut fixture = Fixture::new();
	fixture.arm(100.0, &resolved());
	for number in 0..18 {
		let note = NoteArgs {
			note: format!("Note {}", number.min(16)),
		};
		fixture.push().remember(&note).unwrap();
	}
	let cleared = fixture.push().clear_objective().unwrap();
	assert!(cleared["objective"].is_null());
	assert_eq!(cleared["notes"].as_array().unwrap().len(), 16);
	fixture.restart(11);
	assert_eq!(fixture.push().context().unwrap(), cleared);
	fixture.arm(105.0, &resolved());
	fixture.message(docking(12, 106.0, &json!({})));
	assert_eq!(
		fixture.push().clear_objective().unwrap()["objective"]["status"],
		"completed"
	);
}

#[tokio::test]
async fn pending_deliveries_and_evidence_survive_a_restart() {
	let mut fixture = Fixture::new();
	fixture.push().subscribe(once()).await.unwrap();
	fixture.message(event(11, "Touchdown"));
	fixture.restart(11);
	assert!(fixture.deliver().await);
	fixture.push().unsubscribe(once()).await.unwrap();
	fixture.push().subscribe(once()).await.unwrap();
	fixture.restart(11);
	let status = fixture.status();
	let receipt = &status["recent_deliveries"][0];
	assert_eq!(receipt["event"]["data"]["sequence"], 11);
	assert_eq!(receipt["state"], "accepted");
	assert_eq!(receipt["http_status"], 204);
	assert_eq!(status["subscriptions"][0]["captured"], 0);
}

#[tokio::test]
async fn finished_evidence_is_bounded() {
	let fixture = Fixture::new();
	for number in 0..125 {
		fixture
			.push()
			.store()
			.db()
			.execute(
				"INSERT INTO delivery_evidence(subscription_id,event_id,event,captured_at,state)
					VALUES('test',?1,'{}',?1,'cancelled')",
				[number],
			)
			.unwrap();
	}
	assert!(!fixture.deliver().await);
	let kept: i64 = fixture
		.push()
		.store()
		.db()
		.query_row("SELECT COUNT(*) FROM delivery_evidence", [], |row| {
			row.get(0)
		})
		.unwrap();
	assert_eq!(kept, 100);
}

#[tokio::test]
async fn refresh_keeps_the_persisted_id_and_rotates_the_secret() {
	let mut fixture = Fixture::new();
	// The ID that the previous event server saved for the same subscription.
	let id = "sub_23d2030399360880d773531cbb09dbea35e6f154";
	assert_eq!(fixture.push().subscribe(once()).await.unwrap()["id"], id);
	fixture.restart(10);
	let mut again = params(&["Disembark", "Touchdown", "Touchdown"], &json!(1));
	again["delivery"]["secret"] = secret("another-synthetic-secret-key-1234").into();
	assert_eq!(fixture.push().subscribe(again).await.unwrap()["id"], id);
	assert_eq!(
		fixture.status()["subscriptions"].as_array().unwrap().len(),
		1
	);
	fixture.message(event(11, "Touchdown"));
	assert!(fixture.deliver().await);
	let sent = fixture.sent.lock().unwrap();
	let last = sent.last().unwrap();
	assert_eq!(last.target.old_secret, Some(first_secret()));
	let signed = signatures(&last.target, &last.event_id, "1", &last.body).unwrap();
	assert_eq!(signed.split(' ').count(), 2);
}

#[tokio::test]
async fn unsubscribing_cancels_pending_deliveries() {
	let fixture = Fixture::new();
	fixture.push().subscribe(once()).await.unwrap();
	fixture.message(event(11, "Touchdown"));
	let mut stop = once();
	stop["delivery"].as_object_mut().unwrap().remove("secret");
	fixture.push().unsubscribe(stop.clone()).await.unwrap();
	fixture.push().unsubscribe(stop).await.unwrap();
	assert!(!fixture.deliver().await);
	assert_eq!(fixture.status()["subscriptions"], json!([]));
	assert_eq!(
		fixture.status()["recent_deliveries"][0]["state"],
		"cancelled"
	);
}

#[tokio::test]
async fn failed_verification_never_activates() {
	let mut fixture = Fixture::new();
	fixture.push.as_mut().unwrap().send = Box::new(|_| {
		Box::pin(async {
			Ok(Reply {
				status: 200,
				body: br#"{"challenge":"wrong"}"#.to_vec(),
			})
		})
	});
	assert_eq!(code(fixture.push().subscribe(once()).await), -32015);
	fixture.push.as_mut().unwrap().send =
		Box::new(|_| Box::pin(async { Err(UnsafeAddress).context("callback request failed") }));
	let error = fixture.push().subscribe(once()).await.unwrap_err();
	assert_eq!(
		error.downcast::<ErrorData>().unwrap().data,
		Some(json!({"reason": "unsafe_address"}))
	);
	assert_eq!(fixture.status()["subscriptions"], json!([]));
}

#[tokio::test]
async fn expired_subscriptions_stop() {
	let fixture = Fixture::new();
	let mut short = once();
	short["ttlMs"] = 30000.into();
	fixture.push().subscribe(short).await.unwrap();
	fixture.message(event(11, "Touchdown"));
	{
		let store = fixture.push().store();
		let expires: f64 = store
			.db()
			.query_row("SELECT expires FROM subscriptions", [], |row| row.get(0))
			.unwrap();
		assert!(expires - unix_now() <= 30.0);
		store
			.db()
			.execute("UPDATE subscriptions SET expires=0", [])
			.unwrap();
	}
	assert!(!fixture.deliver().await);
	assert_eq!(fixture.status()["pending_deliveries"], 0);
}

#[tokio::test]
async fn retries_repeat_the_exact_message_and_terminal_answers_do_not() {
	let fixture = Fixture::new();
	fixture.push().subscribe(once()).await.unwrap();
	fixture.message(event(11, "Touchdown"));
	fixture.status.store(503, Ordering::Relaxed);
	assert!(fixture.deliver().await);
	assert!(!fixture.deliver().await); // Waits before the next attempt.
	fixture
		.push()
		.store()
		.db()
		.execute("UPDATE outbox SET due=0", [])
		.unwrap();
	assert!(fixture.deliver().await);
	{
		let sent = fixture.sent.lock().unwrap();
		let [.., first, second] = &sent[..] else {
			panic!("two attempts")
		};
		assert_eq!(
			(&first.event_id, &first.body),
			(&second.event_id, &second.body)
		);
	}
	for status in [410, 413] {
		let _ = fixture.push().unsubscribe(once()).await;
		fixture.push().subscribe(once()).await.unwrap();
		let next = fixture.status()["latest_sequence"].as_u64().unwrap() + 1;
		fixture.message(event(next, "Touchdown"));
		fixture.status.store(status, Ordering::Relaxed);
		assert!(fixture.deliver().await);
		assert!(!fixture.deliver().await);
		let left = fixture.status()["subscriptions"].as_array().unwrap().len();
		assert_eq!(left, usize::from(status != 410));
	}
}

#[tokio::test]
async fn invalid_subscriptions_are_refused() {
	let fixture = Fixture::new();
	for (pointer, value) in [
		("/name", json!("other")),
		("/arguments/types", json!([])),
		("/arguments/types", json!(["Bad name"])),
		("/arguments/max_events", json!(21)),
		("/delivery/mode", json!("poll")),
		("/delivery/secret", json!("whsec_bad")),
		("/delivery/secret", json!(secret("short"))),
	] {
		let mut request = once();
		*request.pointer_mut(pointer).unwrap() = value;
		assert_eq!(code(fixture.push().subscribe(request).await), -32602);
	}
	for (key, value) in [("cursor", json!("historical")), ("ttlMs", json!(0))] {
		let mut request = once();
		request[key] = value;
		assert_eq!(code(fixture.push().subscribe(request).await), -32602);
	}
	fixture.push().store().disconnected(false);
	assert_eq!(code(fixture.push().subscribe(once()).await), -32000);
	assert!(fixture.sent.lock().unwrap().is_empty());
}

#[test]
fn a_state_directory_has_one_owner() {
	let fixture = Fixture::new();
	let second = Push::with_sender(
		fixture.directory.path(),
		None,
		fixture.sender(),
		Duration::ZERO,
	);
	assert!(
		second
			.err()
			.unwrap()
			.to_string()
			.contains("another process")
	);
}

#[test]
fn signatures_follow_standard_webhooks() {
	// Example from the Standard Webhooks specification.
	let target = Target {
		id: "sub_test".into(),
		url: CALLBACK.into(),
		secret: "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw".into(),
		old_secret: None,
	};
	assert_eq!(
		signatures(
			&target,
			"msg_p5jXN8AQM9LWM0D4loKWxJek",
			"1614265330",
			br#"{"test": 2432232314}"#
		)
		.unwrap(),
		"v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE="
	);
}

#[test]
fn private_and_malformed_callbacks_are_refused() {
	for url in [
		"http://example.com",
		"https://user:pass@example.com",
		"https://example.com:8443/",
		"https://example.com/#fragment",
		"https://example.com/\r\ninjected",
		"https://127.0.0.1/",
		"https://2130706433/",
		"https://[::1]/",
		"https://[::ffff:10.0.0.1]/",
	] {
		assert!(callback(url).is_err(), "{url}");
	}
	callback("https://example.com:443/path?token=1").unwrap();
	let addresses = |ips: &[&str]| {
		ips.iter()
			.map(|ip| (ip.parse::<std::net::IpAddr>().unwrap(), 443).into())
			.collect::<Vec<_>>()
	};
	for ips in [
		&["127.0.0.1"][..],
		&["10.1.2.3"],
		&["100.64.0.1"],
		&["169.254.169.254"],
		&["0.0.0.0"],
		&["::1"],
		&["fd00::1"],
		&["fe80::1"],
		&["64:ff9b::7f00:1"],
		&["2002:7f00:1::"],
		&["8.8.8.8", "192.168.1.1"],
		&[],
	] {
		assert!(all_public(addresses(ips)).is_err(), "{ips:?}");
	}
	all_public(addresses(&["8.8.8.8", "2606:4700::1111"])).unwrap();
}

/// Speak to the server the way a tunnel client does: a legacy handshake first,
/// then forwarded discovery and event methods.
#[tokio::test]
async fn one_server_lists_tools_and_events() {
	let mut fixture = Fixture::new();
	let push = Arc::new(fixture.push.take().unwrap());
	let bridge = Bridge {
		base: "http://127.0.0.1:1".parse().unwrap(),
		token: crate::test_token("reader"),
		http: reqwest::Client::new(),
		slots: Arc::new(tokio::sync::Semaphore::new(1)),
		commander: crate::commander::Choice::default(),
		catalog: None,
		hydration: None,
		push: Some(Arc::clone(&push)),
	};
	assert!(
		!rmcp::ServerHandler::get_info(&bridge)
			.instructions
			.unwrap()
			.contains("no autonomous push")
	);
	let plain = Bridge {
		push: None,
		..bridge.clone()
	};
	assert!(rmcp::ServerHandler::get_tool(&plain, "get_companion_context").is_none());

	let (client, server) = tokio::io::duplex(1024 * 1024);
	let running = tokio::spawn(EventServer { bridge, push }.serve(server));
	let (read, mut write) = tokio::io::split(client);
	let mut lines = BufReader::new(read).lines();
	let mut call = async |method: &str, params: Value| -> Value {
		let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
		write
			.write_all(format!("{request}\n").as_bytes())
			.await
			.unwrap();
		serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
	};
	let ready = call(
		"initialize",
		json!({
			"protocolVersion": "2025-11-25", "capabilities": {},
			"clientInfo": {"name": "test", "version": "1"},
		}),
	)
	.await;
	assert!(ready["result"]["capabilities"]["tools"].is_object());
	let found = &call("server/discover", json!({})).await["result"];
	assert_eq!(found["capabilities"]["events"], json!({}));
	assert!(found["capabilities"]["tools"].is_object());
	assert!(
		found["supportedVersions"]
			.as_array()
			.unwrap()
			.contains(&json!("2026-07-28"))
	);
	let listed = call("events/list", json!({})).await;
	assert_eq!(listed["result"]["events"][0]["name"], NAME);
	let subscribed = call("events/subscribe", once()).await;
	assert!(subscribed["result"]["refreshBefore"].is_string());
	let refused = call("events/subscribe", json!({"name": NAME})).await;
	assert_eq!(refused["error"]["code"], -32602);
	assert_eq!(
		call("events/other", json!({})).await["error"]["code"],
		-32601
	);
	let tools = call("tools/list", json!({})).await["result"]["tools"].clone();
	let names: Vec<_> = tools
		.as_array()
		.unwrap()
		.iter()
		.filter_map(|tool| tool["name"].as_str())
		.collect();
	for name in [
		"get_missions",
		"galaxy_markets",
		"get_event_bridge_status",
		"get_companion_context",
		"set_companion_objective",
		"clear_companion_objective",
		"remember_companion_note",
	] {
		assert!(names.contains(&name), "{name}");
	}
	let noted = call(
		"tools/call",
		json!({"name": "remember_companion_note", "arguments": {"note": "Remember this"}}),
	)
	.await;
	assert!(noted.to_string().contains("Remember this"));
	drop(running);
}

#[test]
fn one_directory_keeps_to_one_commander() {
	let mut fixture = Fixture::new();
	let directory = tempfile::tempdir().unwrap();
	let bridge = |fixture: &Fixture, id: Option<&str>| Bridge {
		base: "http://127.0.0.1:1".parse().unwrap(),
		token: crate::test_token("reader"),
		http: reqwest::Client::new(),
		slots: Arc::new(tokio::sync::Semaphore::new(1)),
		commander: crate::commander::Choice::new(id.map(|id| id.parse().unwrap())),
		catalog: None,
		hydration: None,
		push: Some(Arc::new(
			Push::with_sender(directory.path(), None, fixture.sender(), Duration::ZERO).unwrap(),
		)),
	};
	// Nothing says yet whose objective and notes these are.
	bridge(&fixture, None).push().unwrap();
	assert!(bridge(&fixture, Some("one")).push().is_err());
	let known = bridge(&fixture, Some("one"));
	known.push.as_ref().unwrap().store().follow("one").unwrap();
	known.push().unwrap();
	assert_eq!(known.commander.answered(), Some("one"));
	let other = Bridge {
		commander: crate::commander::Choice::new(Some("two".parse().unwrap())),
		..known
	};
	assert!(other.push().is_err());

	fixture.push().store().follow("one").unwrap();
	fixture.restart(10);
	fixture.push().store().follow("one").unwrap();
	let refused = fixture.push().store().follow("two").unwrap_err();
	assert!(refused.to_string().contains("belongs to commander one"));
}
