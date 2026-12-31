use super::*;
use std::{fmt::Write, time::Duration};

fn at(seconds: i64) -> DateTime<Utc> {
	DateTime::from_timestamp(1_700_000_000 + seconds, 123_456_789).unwrap()
}

fn line(kind: &str, seconds: i64) -> String {
	format!(
		"{}\n",
		json!({"at":at(seconds),"kind":kind,"detail":"fixture"})
	)
}

/// One receipt, then `count` closed gaps of 10 seconds every 100 seconds.
fn gaps(count: i64) -> String {
	(1..=count).fold(line("capture_receipt", 0), |mut log, n| {
		log.push_str(&line("capture_failed", n * 100));
		log.push_str(&line("capture_receipt", n * 100 + 10));
		log
	})
}

fn spool(log: &str) -> (tempfile::TempDir, ListenerReader) {
	let root = tempfile::tempdir().unwrap();
	fs::write(root.path().join("listener.json"), "{\"last\":1}").unwrap();
	fs::write(root.path().join("capture-events.jsonl"), log).unwrap();
	let reader = ListenerReader::new(root.path());
	(root, reader)
}

#[test]
fn history_lists_closed_and_open_gaps_after_the_first_receipt() {
	// Legacy entries precede the first receipt, a line is malformed, and a
	// receive-side loss is logged after the receipt that followed it.
	let mut log = line("reconnect", -50) + &line("capture_receipt", 0);
	log.push_str("not json\n");
	log.push_str(&line("capture_receipt", 110));
	log.push_str(&line("capture_loss", 100));
	let (root, mut reader) = spool(&log);
	let closed = json!({"from":at(100),"until":at(110),"cause":"capture_loss"});
	assert_eq!(
		reader.read().unwrap(),
		json!({"last":1,"capture":{"since":at(0),"gaps":[closed],"truncated":false}})
	);
	// An unclean restart opens a gap at the last durable record.
	write!(
		log,
		"{}\n{}{{\"kind\":\"capture_rec",
		json!({"at":at(300),"kind":"capture_start","last_durable_at":at(200)}),
		line("reconnect", 310),
	)
	.unwrap();
	fs::write(root.path().join("capture-events.jsonl"), log).unwrap();
	assert_eq!(
		reader.read().unwrap()["capture"]["gaps"],
		json!([closed, {"from":at(200),"until":null,"cause":"capture_start"}])
	);
}

#[test]
fn old_gaps_are_dropped_by_count_and_since_moves_to_the_end_of_the_newest_dropped() {
	let count = i64::try_from(GAPS).unwrap();
	let (root, mut reader) = spool(&gaps(count));
	let capture = reader.read().unwrap()["capture"].take();
	assert_eq!(capture["gaps"].as_array().unwrap().len(), GAPS);
	assert_eq!(capture["since"], json!(at(0)));
	assert_eq!(capture["truncated"], false);
	let log = gaps(count + 3) + &line("capture_stop", 9_000);
	fs::write(root.path().join("capture-events.jsonl"), log).unwrap();
	let capture = reader.read().unwrap()["capture"].take();
	let kept = capture["gaps"].as_array().unwrap();
	assert_eq!(kept.len(), GAPS);
	assert_eq!(capture["since"], json!(at(410)));
	assert_eq!(kept[0]["from"], json!(at(500)));
	assert_eq!(kept[GAPS - 1]["until"], Value::Null);
	assert_eq!(kept[GAPS - 1]["cause"], "capture_stop");
	assert_eq!(capture["truncated"], true);
}

/// A listener object whose jsonb text has close to `TEXT_BYTES` bytes.
fn large_listener(spare: usize) -> Value {
	let mut listener = json!({"counts":vec![1; 1000], "note":""});
	let missing = TEXT_BYTES - spare - jsonb_text_len(&listener);
	listener["note"] = "x".repeat(missing).into();
	assert_eq!(jsonb_text_len(&listener), TEXT_BYTES - spare);
	listener
}

#[test]
fn gaps_are_dropped_until_the_whole_listener_fits() {
	let (root, _) = spool(&gaps(40));
	let path = root.path().join("capture-events.jsonl");
	let (_, history, _) = read_history(&path, LOG_BYTES, Utc::now()).unwrap();
	let fitted = with_capture(large_listener(1000), history.clone()).unwrap();
	assert!(jsonb_text_len(&fitted) <= TEXT_BYTES);
	let kept = fitted["capture"]["gaps"].as_array().unwrap();
	assert!((1..GAPS).contains(&kept.len()));
	assert_eq!(kept.last().unwrap()["from"], json!(at(4_000)));
	let first = 40 - i64::try_from(kept.len()).unwrap();
	assert_eq!(fitted["capture"]["since"], json!(at(first * 100 + 10)));
	assert_eq!(fitted["capture"]["truncated"], true);
	// No room for any history, then no room for the counters themselves.
	let bare = large_listener(10);
	assert_eq!(with_capture(bare.clone(), history.clone()), Some(bare));
	let oversized = json!({"note":"x".repeat(TEXT_BYTES)});
	assert_eq!(with_capture(oversized, history), None);
}

#[test]
fn a_cut_log_starts_at_the_first_receipt_read() {
	let (root, _) = spool(&gaps(20));
	let path = root.path().join("capture-events.jsonl");
	let read = |limit| read_history(&path, limit, Utc::now()).unwrap().1;
	let whole = fs::metadata(&path).unwrap().len();
	assert!(!read(whole).unwrap().truncated);
	let receipt = line("capture_receipt", 0).len() as u64;
	let failed = line("capture_failed", 0).len() as u64;
	// Cut inside the failure of gap 19 and exactly before its receipt: either
	// way that receipt is the first one read and gap 19 is not reported.
	for limit in [2 * receipt + failed + 5, 2 * receipt + failed] {
		let history = read(limit).unwrap();
		assert_eq!(history.since, at(1_910));
		assert_eq!(history.gaps.len(), 1);
		assert_eq!(history.gaps[0].from, at(2_000));
		assert!(history.truncated);
	}
	// A cut that leaves no receipt establishes nothing.
	assert_eq!(read(10), None);
}

#[test]
fn missing_or_receiptless_history_keeps_the_counters() {
	let (root, mut reader) = spool(&line("capture_start", 0));
	let log = root.path().join("capture-events.jsonl");
	let bare = Some(json!({"last":1}));
	assert_eq!(reader.read(), bare);
	fs::write(&log, "garbage\nmore\n").unwrap();
	assert_eq!(reader.read(), bare);
	fs::remove_file(&log).unwrap();
	assert_eq!(reader.read(), bare);
	fs::create_dir(&log).unwrap();
	assert_eq!(reader.read(), bare);
	fs::remove_file(root.path().join("listener.json")).unwrap();
	assert_eq!(reader.read(), None);
}

#[test]
fn the_log_is_reread_only_after_its_length_or_time_changes() {
	let (root, mut reader) = spool(&gaps(1));
	let path = root.path().join("capture-events.jsonl");
	let set_modified = |time| {
		File::options()
			.write(true)
			.open(&path)
			.unwrap()
			.set_modified(time)
			.unwrap();
	};
	let modified = fs::metadata(&path).unwrap().modified().unwrap();
	let first = reader.read();
	// Same length and time: the changed content is not read.
	let changed = gaps(1).replace("capture_failed", "capture_xxxxxx");
	fs::write(&path, &changed).unwrap();
	set_modified(modified);
	assert_eq!(reader.read(), first);
	set_modified(modified + Duration::from_secs(1));
	assert_eq!(reader.read().unwrap()["capture"]["gaps"], json!([]));
	// An event ahead of the clock is left out and the result is not reused.
	let ahead = json!({"at":Utc::now() + chrono::Duration::hours(1),"kind":"reconnect"});
	fs::write(&path, format!("{changed}{ahead}\n")).unwrap();
	assert_eq!(reader.read().unwrap()["capture"]["gaps"], json!([]));
	assert!(reader.cached.is_none());
}

/// Owns its disposable database lifecycle; never reads `DATABASE_URL`.
#[cfg(unix)]
#[tokio::test]
#[ignore = "explicit owned PostgreSQL fixture proof"]
async fn the_status_column_accepts_the_largest_listener_and_history() -> Result<()> {
	let pg = edd_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	let (root, mut reader) = spool(&(gaps(40) + &line("capture_loss", 9_000)));
	let listener = root.path().join("listener.json");
	// The largest file the reader accepts, in shapes jsonb prints differently.
	let filled = |prefix: &str, unit: &str, suffix: &str| {
		let available = 4 * 1024 - prefix.len() - suffix.len();
		let text = prefix.to_owned() + &unit.repeat(available / unit.len()) + suffix;
		let padding = " ".repeat(4 * 1024 - text.len());
		text + &padding
	};
	let mut publisher = crate::eddn_status::Publisher::new(root.path(), "scope".into());
	for (ack, (content, all)) in (1..).zip([
		("{\"last\":1}".to_owned(), true),
		// Escapes and multibyte text print at their own size.
		(filled("{\"note\":\"", "\\u0001\u{e9}\\\"", "\"}"), true),
		// Separators grow the most: jsonb adds a space to every one.
		(filled("{\"n\":[0", ",1", "]}"), false),
		// Exponents are stored as null.
		(filled("{\"n\":[0", ",1e9", "]}"), false),
	]) {
		fs::write(&listener, content)?;
		publisher.publish(&mut db, ack, |ack| (ack, None)).await;
		let (written, value, bytes): (i64, Value, i32) = sqlx::query_as(
			"SELECT ack, listener, octet_length(listener::text) \
			FROM edda_galaxy.eddn_worker_status",
		)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(written, i64::try_from(ack)?, "the row was refused");
		assert_eq!(Some(&value), reader.read().as_ref());
		assert_eq!(usize::try_from(bytes)?, jsonb_text_len(&value));
		assert!(usize::try_from(bytes)? <= TEXT_BYTES);
		let capture = &value["capture"];
		assert_eq!(capture["truncated"], true);
		let kept = capture["gaps"].as_array().unwrap();
		assert_eq!(kept.len() == GAPS, all);
		assert_eq!(kept.last().unwrap()["until"], Value::Null);
	}
	Ok(())
}
