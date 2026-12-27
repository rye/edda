//! What is kept, for whom, and for how long. No database is needed.
use super::*;
use edd_galaxy_search::Near;
use std::{fs, path::Path};

const OWNER: Uuid = Uuid::from_u128(1);
const OTHER: Uuid = Uuid::from_u128(2);

fn private_store() -> tempfile::TempDir {
	let temp = tempfile::tempdir().unwrap();
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
	}
	temp
}

fn open(directory: &Path) -> Book {
	open_with(directory, Limits::USUAL)
}

fn open_with(directory: &Path, limits: Limits) -> Book {
	Book::open(directory.to_owned(), limits).unwrap()
}

/// A search that differs from others by its radius.
fn new(account: Uuid, radius: usize) -> New {
	New {
		account,
		commander: Some("synthetic".into()),
		kind: "markets".into(),
		request: json!({"center": [1.5, 0.1, -3.0], "radius_ly": radius, "limit": 5,
			"filter": {"commodity": "Secret Gold"}}),
		center_context: json!({"kind": "explicit_coordinates"}),
		view: json!({"q": "secret view"}),
	}
}

fn add(book: &mut Book, radius: usize) -> String {
	let (id, is_new) = book.add(new(OWNER, radius)).unwrap();
	assert!(is_new);
	id
}

fn paused() -> Paused {
	let near = Near {
		center: [1.5, 0.1, -3.0],
		radius_ly: 100.0,
		limit: 5,
	};
	Paused {
		from: Checkpoint::new(near, 16.0, Vec::new()),
		version: DataVersion::default(),
	}
}

fn step(answer: Value) -> Step {
	Step {
		answer,
		worked: Duration::from_secs(20),
		paused: Some(paused()),
	}
}

fn partial() -> Value {
	json!({"rows": [{"system": "Secret 1"}], "search_complete": false, "searched_radius_ly": 16.0})
}

fn state(book: &mut Book, id: &str) -> (Value, Value) {
	let found = book.read(OWNER, id).unwrap();
	(found["state"].clone(), found["reason"].clone())
}

fn files(directory: &Path) -> usize {
	let all = fs::read_dir(directory).unwrap();
	all.filter(|entry| {
		let path = entry.as_ref().unwrap().path();
		path.extension()
			.is_some_and(|extension| extension == "json")
	})
	.count()
}

#[test]
fn the_queue_and_the_store_are_bounded() {
	let temp = private_store();
	let mut book = open(temp.path());
	let first = add(&mut book, 1);
	let run = book.take().unwrap();
	let waiting: Vec<_> = (2..2 + MOST_WAITING).map(|n| add(&mut book, n)).collect();
	assert_eq!(book.add(new(OWNER, 99)), Err(Refusal::QueueFull));
	assert_eq!(book.has_room(OTHER), Err(Refusal::QueueFull));
	assert_eq!(
		files(temp.path()),
		1 + MOST_WAITING,
		"a refusal keeps nothing"
	);

	// The same search is not there twice, whether it waits or runs. Somebody else's is
	// another one.
	assert_eq!(book.add(new(OWNER, 1)), Ok((first.clone(), false)));
	assert_eq!(book.add(new(OWNER, 3)), Ok((waiting[1].clone(), false)));
	assert_eq!(book.rerun(OWNER, &first), Ok((first.clone(), false)));
	assert_eq!(book.add(new(OTHER, 1)), Err(Refusal::QueueFull));
	let ahead = book.summary(OWNER, &waiting[1]).unwrap()["ahead_in_queue"].clone();
	assert_eq!(ahead, 2);

	book.finish(&run, Some(Duration::from_secs(1)), &End::Complete);
	for id in &waiting {
		book.stop(OWNER, id).unwrap();
	}
	assert!(book.take().is_none(), "what was stopped doesn't run");
	for n in book.jobs.len()..MOST_PER_ACCOUNT {
		let id = add(&mut book, 100 + n);
		book.stop(OWNER, &id).unwrap();
	}
	// Nothing is thrown away for a new one.
	assert_eq!(book.add(new(OWNER, 99)), Err(Refusal::StorageFull));
	book.has_room(OTHER).unwrap();
	book.delete(OWNER, &first).unwrap();
	assert_eq!(files(temp.path()), MOST_PER_ACCOUNT - 1);
	add(&mut book, 99);
}

#[test]
fn a_search_belongs_to_one_account() {
	let temp = private_store();
	let mut book = open(temp.path());
	let id = add(&mut book, 1);
	let unknown = "0".repeat(32);
	for id in [id.as_str(), &unknown, "../secret", ""] {
		assert_eq!(book.read(OTHER, id), Err(Refusal::NotFound));
		assert_eq!(book.summary(OTHER, id), Err(Refusal::NotFound));
		assert_eq!(book.stop(OTHER, id), Err(Refusal::NotFound));
		assert_eq!(book.resume(OTHER, id), Err(Refusal::NotFound));
		assert_eq!(book.rerun(OTHER, id), Err(Refusal::NotFound));
		assert_eq!(book.delete(OTHER, id), Err(Refusal::NotFound));
	}
	assert_eq!(book.list(OTHER), [] as [Value; 0]);
	assert_eq!(book.list(OWNER).len(), 1);
	assert_eq!(state(&mut book, &id).0, "queued");
}

#[test]
fn a_stopped_search_keeps_what_it_found_and_can_go_on() {
	let temp = private_store();
	let mut book = open(temp.path());
	let id = add(&mut book, 100);
	let run = book.take().unwrap();
	assert!(run.paused.is_none());
	assert_eq!(run.time, Limits::USUAL.work);
	book.progress(&run, step(partial())).unwrap();
	assert_eq!(state(&mut book, &id), (json!("running"), Value::Null));

	book.stop(OWNER, &id).unwrap();
	assert_eq!(state(&mut book, &id), (json!("stopped"), json!("canceled")));
	// The worker was not done yet. What it reports now counts for nothing.
	let late = json!({"rows": [], "search_complete": true, "searched_radius_ly": 100.0});
	assert_eq!(book.progress(&run, step(late)), Err(Reason::Canceled));
	book.finish(&run, Some(Duration::from_secs(99)), &End::Complete);
	let found = book.read(OWNER, &id).unwrap();
	assert_eq!(found["state"], "stopped");
	assert_eq!(found["answer"], partial());
	assert_eq!(found["searched_radius_ly"], 16.0);
	assert_eq!(
		(&found["rows"], &found["worked_seconds"]),
		(&json!(1), &json!(20))
	);
	assert_eq!(found["can_resume"], true);

	book.resume(OWNER, &id).unwrap();
	book.resume(OWNER, &id).unwrap();
	assert_eq!(book.waiting.len(), 1, "a second click changes nothing");
	let again = book.take().unwrap();
	assert_eq!(
		again.time,
		Limits::USUAL.work.saturating_sub(Duration::from_secs(20))
	);
	assert_eq!(
		again.paused.as_ref().unwrap().from.searched_radius_ly(),
		16.0
	);
	book.finish(&run, Some(Duration::ZERO), &End::Complete);
	assert_eq!(
		state(&mut book, &id).0,
		"running",
		"an earlier run says nothing"
	);
	book.finish(
		&again,
		Some(Duration::from_secs(5)),
		&End::Stopped(Reason::DataChanged),
	);
	let found = book.read(OWNER, &id).unwrap();
	assert_eq!(found["reason"], "data_changed");
	assert_eq!(found["worked_seconds"], 25);
	assert_eq!(found["answer"], partial(), "what was found stays");
	assert_eq!(book.resume(OWNER, &id), Err(Refusal::CannotResume));

	// Again from the start, beside the earlier results.
	let (new, is_new) = book.rerun(OWNER, &id).unwrap();
	assert!(is_new && new != id);
	assert!(book.take().unwrap().paused.is_none());
	assert_eq!(book.list(OWNER).len(), 2);
}

#[test]
fn a_pause_and_the_work_have_an_end() {
	let temp = private_store();
	let limits = Limits {
		pause: Duration::from_millis(1),
		work: Duration::from_secs(60),
		..Limits::USUAL
	};
	let mut book = open_with(temp.path(), limits);
	let id = add(&mut book, 1);
	let run = book.take().unwrap();
	book.progress(&run, step(partial())).unwrap();
	book.stop(OWNER, &id).unwrap();
	std::thread::sleep(Duration::from_millis(5));
	assert_eq!(book.resume(OWNER, &id), Err(Refusal::CannotResume));
	book.prune();
	assert!(book.jobs[&id].paused.is_none(), "the memory is free again");

	for (reason, goes_on) in [
		(Reason::GaveWay, true),
		(Reason::Canceled, true),
		(Reason::TimeLimit, false),
		(Reason::NoProgress, false),
		(Reason::TooLarge, false),
		(Reason::NotAllowed, false),
	] {
		let mut book = open_with(&temp.path().join(format!("{reason:?}")), Limits::USUAL);
		let id = add(&mut book, 1);
		let run = book.take().unwrap();
		book.progress(&run, step(partial())).unwrap();
		book.finish(&run, None, &End::Stopped(reason));
		let found = book.read(OWNER, &id).unwrap();
		assert_eq!(found["can_resume"], goes_on, "{reason:?}");
		assert_eq!(found["worked_seconds"], 20);
		assert_eq!(found["answer"], partial());
	}
}

#[test]
fn work_that_is_cut_off_counts_too() {
	let temp = private_store();
	let limits = Limits {
		work: Duration::from_millis(20_050),
		..Limits::USUAL
	};
	let mut book = open_with(temp.path(), limits);
	let id = add(&mut book, 100);
	let run = book.take().unwrap();
	book.began(&run, Utc::now());
	book.progress(&run, step(partial())).unwrap();
	assert_eq!(book.jobs[&id].kept.worked_ms, 20_000);
	std::thread::sleep(Duration::from_millis(60));
	book.stop(OWNER, &id).unwrap();
	assert!(book.jobs[&id].kept.worked_ms >= 20_060);
	assert_eq!(book.resume(OWNER, &id), Err(Refusal::CannotResume));
}

#[test]
fn results_are_bounded() {
	let temp = private_store();
	let mut book = open(temp.path());
	let id = add(&mut book, 1);
	let run = book.take().unwrap();
	book.progress(&run, step(partial())).unwrap();
	let mut large = partial();
	large["rows"] = json!(["x".repeat(MOST_BYTES)]);
	assert_eq!(book.progress(&run, step(large)), Err(Reason::TooLarge));
	book.finish(&run, None, &End::Stopped(Reason::TooLarge));
	let found = book.read(OWNER, &id).unwrap();
	assert_eq!(found["reason"], "too_large");
	assert_eq!(
		found["answer"],
		partial(),
		"the shells before are still there"
	);

	// All of them together have a bound as well.
	add(&mut book, 2);
	let run = book.take().unwrap();
	book.jobs.get_mut(&id).unwrap().bytes = MOST_BYTES_OF_ALL;
	assert_eq!(book.progress(&run, step(partial())), Err(Reason::TooLarge));
}

#[test]
fn a_restart_keeps_what_waited_and_what_was_found() {
	let temp = private_store();
	let mut book = open(temp.path());
	let done = add(&mut book, 1);
	let run = book.take().unwrap();
	let whole = json!({"rows": [{"price": 0.1, "id": 9_007_199_254_740_993_u64}],
		"search_complete": true, "searched_radius_ly": 1.0});
	book.began(&run, Utc::now());
	book.progress(&run, step(whole.clone())).unwrap();
	book.finish(&run, None, &End::Complete);
	let failed = add(&mut book, 2);
	let run = book.take().unwrap();
	let problem = json!({"error": "galaxy_query_timeout"});
	book.finish(&run, None, &End::Failed(problem.clone()));
	let resumed = add(&mut book, 3);
	let run = book.take().unwrap();
	book.progress(&run, step(partial())).unwrap();
	book.stop(OWNER, &resumed).unwrap();
	book.resume(OWNER, &resumed).unwrap();
	let resumed_run = book.take().unwrap();
	book.progress(&resumed_run, step(partial())).unwrap();
	let waited = [add(&mut book, 4), add(&mut book, 5)];
	let done_before = book.read(OWNER, &done).unwrap();

	let second = Book::open(temp.path().to_owned(), Limits::USUAL);
	assert!(second.is_err(), "only one process may write here");
	drop(book);
	fs::write(temp.path().join("not-ours.txt"), "x").unwrap();
	fs::write(temp.path().join(".left.tmp"), "x").unwrap();
	let interrupted = temp.path().join(format!(".{}.tmp", Uuid::new_v4()));
	fs::write(&interrupted, "unfinished").unwrap();
	let broken = temp.path().join(format!("{}.json", "a".repeat(32)));
	fs::write(&broken, "{\"secret\": ").unwrap();
	// Another name than the ID in it.
	let copy = temp.path().join(format!("{}.json", "b".repeat(32)));
	fs::copy(temp.path().join(format!("{done}.json")), &copy).unwrap();

	let mut book = open(temp.path());
	assert_eq!(book.list(OWNER).len(), 5);
	assert_eq!(book.read(OWNER, &done).unwrap(), done_before);
	assert_eq!(done_before["answer"], whole, "numbers are exact");
	let found = book.read(OWNER, &failed).unwrap();
	assert_eq!(
		(&found["reason"], &found["problem"]),
		(&json!("failed"), &problem)
	);
	let found = book.read(OWNER, &resumed).unwrap();
	assert_eq!(
		(&found["state"], &found["reason"]),
		(&json!("stopped"), &json!("restarted"))
	);
	assert_eq!(found["answer"], partial());
	assert_eq!(found["can_resume"], false, "its place was only in memory");
	assert_eq!(book.waiting, waited, "in the same order");
	assert!(broken.exists() && copy.exists() && temp.path().join("not-ours.txt").exists());
	assert!(temp.path().join(".left.tmp").exists());
	assert!(!interrupted.exists());
}

#[test]
fn a_mistaken_directory_is_left_alone() {
	let temp = private_store();
	let path = temp.path();
	let existing = path.join(".unrelated.tmp");
	fs::write(&existing, b"unrelated").unwrap();
	let before = fs::metadata(path).unwrap().permissions();
	assert!(Book::open(path.to_owned(), Limits::USUAL).is_err());
	assert_eq!(fs::metadata(path).unwrap().permissions(), before);
	assert_eq!(fs::read(existing).unwrap(), b"unrelated");
	assert!(!path.join("deep-searches.lock").exists());
}

#[test]
fn old_searches_go_away() {
	let temp = private_store();
	let mut book = open(temp.path());
	let (old, recent) = (add(&mut book, 1), add(&mut book, 2));
	for id in [&old, &recent] {
		book.stop(OWNER, id).unwrap();
	}
	let long_ago = Utc::now() - chrono::TimeDelta::days(8);
	book.jobs.get_mut(&old).unwrap().kept.finished_at = Some(long_ago);
	book.save(&old);
	drop(book);
	let mut book = open(temp.path());
	assert_eq!(book.read(OWNER, &old), Err(Refusal::NotFound));
	book.read(OWNER, &recent).unwrap();
	assert_eq!(files(temp.path()), 1);
}

#[cfg(unix)]
#[test]
fn a_shared_directory_keeps_its_permissions() {
	use std::os::unix::fs::PermissionsExt;
	let temp = private_store();
	let path = temp.path();
	fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
	assert!(Book::open(path.to_owned(), Limits::USUAL).is_err());
	assert_eq!(
		fs::metadata(path).unwrap().permissions().mode() & 0o777,
		0o755
	);
	assert!(!path.join("deep-searches.lock").exists());
}

#[cfg(unix)]
#[test]
fn nobody_else_can_read_the_files() {
	use std::os::unix::fs::PermissionsExt;
	let temp = private_store();
	let directory = temp.path().join("deep");
	let mut book = open(&directory);
	let id = add(&mut book, 1);
	let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
	assert_eq!(mode(&directory), 0o700);
	assert_eq!(mode(&directory.join(format!("{id}.json"))), 0o600);
	assert_eq!(mode(&directory.join("deep-searches.lock")), 0o600);
	let shown = format!("{:?}", book.jobs[&id].kept);
	assert!(
		!shown.contains("Secret") && !shown.contains("secret"),
		"{shown}"
	);
}
