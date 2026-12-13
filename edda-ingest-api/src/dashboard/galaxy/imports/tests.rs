use super::*;
use crate::dashboard::tests::Fixture;
use std::time::Duration;

fn sample(payload: Value, inode: u64) -> Sample {
	Sample {
		checkpoint: serde_json::from_value(payload).unwrap(),
		file_identity: Some((1, inode)),
		modified_at_unix: Some(42),
	}
}

#[test]
fn parses_legacy_counters_and_optional_future_patch_counter() {
	let sample = sample(
		json!({"ordinal":u64::MAX,"selected":2,"outside":3,"deferred":4,"complete":true,
			"skipped_future_patches":5,"scope_hash":"fixture","extra":"ignored"}),
		1,
	);
	assert_eq!(
		sample.checkpoint.counters(),
		[Some(u64::MAX), Some(2), Some(3), Some(4), Some(5)]
	);
	assert_eq!(sample.checkpoint.complete, Some(true));
	assert_eq!(sample.checkpoint.scope_hash.as_deref(), Some("fixture"));
	let old: Checkpoint = serde_json::from_value(json!({"ordinal":0,"complete":false})).unwrap();
	assert_eq!(old.counters(), [Some(0), None, None, None, None]);
	assert_eq!(old.complete, Some(false));
	assert!(serde_json::from_value::<Checkpoint>(json!({"sequence":5})).is_err());
}

#[test]
fn uses_poll_time_and_detects_resets_without_mistaking_atomic_publication_for_restart() {
	let at = Instant::now();
	let later = at + Duration::from_secs(4);
	let first = sample(json!({"ordinal":10,"complete":false,"selected":4}), 1);
	let old = Some((&first, at));
	let advancing = sample(json!({"ordinal":30,"complete":false,"selected":5}), 2);
	assert_eq!(rate(old, Some(&advancing), later), (Some(5.0), false));
	assert_eq!(rate(old, Some(&first), later), (Some(0.0), false));
	assert_eq!(rate(old, Some(&first), at), (None, false));
	for (payload, inode) in [
		(json!({"ordinal":3,"complete":false}), 1),
		(json!({"ordinal":30,"complete":false,"selected":2}), 2),
		(json!({"ordinal":10,"complete":false,"selected":4}), 2),
		(
			json!({"ordinal":30,"complete":false,"scope_hash":"changed"}),
			2,
		),
	] {
		assert_eq!(
			rate(old, Some(&sample(payload, inode)), later),
			(None, true)
		);
	}
	let completed = sample(json!({"ordinal":10,"selected":4,"complete":true}), 2);
	assert_eq!(rate(old, Some(&completed), later), (None, false));
	assert_eq!(rate(old, None, later), (None, false));
	assert_eq!(rate(None, Some(&first), later), (None, false));
}

#[test]
fn reports_missing_and_unreadable_checkpoints_and_bounds_the_listing() {
	let fixture = Fixture::new();
	let root = &fixture.0;
	let now = Instant::now();
	let mut tracker = Tracker::default();
	assert_eq!(tracker.record(scan(root), now)["status"], "missing");
	fs::create_dir(root.join("imports")).unwrap();
	fixture.write("imports/ok.json", &json!({"ordinal":10,"complete":false}));
	fs::write(root.join("imports/bad.json"), b"not json").unwrap();
	fs::write(
		root.join("imports/large.json"),
		vec![b' '; usize::try_from(MAX_BYTES).expect("bounded fixture size") + 1],
	)
	.unwrap();
	#[cfg(unix)]
	std::os::unix::fs::symlink("ok.json", root.join("imports/link.json")).unwrap();
	fs::create_dir(root.join("imports/nested")).unwrap();
	fixture.write("imports/nested/ignored.json", &json!({"ordinal":20}));
	let first = tracker.record(scan(root), now);
	let files = first["imports"].as_array().unwrap();
	let ok = files.iter().find(|item| item["name"] == "ok.json").unwrap();
	assert_eq!(ok["ordinal"], 10);
	assert!(ok["modified_at_unix"].is_u64());
	assert!(ok["items_per_second"].is_null());
	assert_eq!(files.len(), if cfg!(unix) { 4 } else { 3 });
	assert!(
		files
			.iter()
			.filter(|item| item["name"] != "ok.json")
			.all(|item| item["status"] == "unavailable")
	);
	fs::remove_file(root.join("imports/ok.json")).unwrap();
	let second = tracker.record(scan(root), now + Duration::from_secs(5));
	let missing = second["imports"].as_array().unwrap().last().unwrap();
	assert_eq!(missing, &json!({"name":"ok.json","status":"missing"}));
	for n in 0..MAX_ENTRIES {
		fixture.write(&format!("imports/{n:03}.json"), &json!({"ordinal":0}));
	}
	let limited = tracker.record(scan(root), now + Duration::from_secs(10));
	assert_eq!(limited["imports"].as_array().unwrap().len(), MAX_FILES);
	assert_eq!(limited["truncated"], true);
}
