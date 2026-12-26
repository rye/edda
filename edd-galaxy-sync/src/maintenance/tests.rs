//! Archive recovery as the shared maintenance loop schedules it.
use super::*;
use serde_json::json;

#[test]
fn the_status_names_the_errors_of_both_parts() {
	let dump = json!({"error":"no dump"});
	let neither = json!({"archive_recovery":{"error":null}});
	let archive = json!({"archive_recovery":{"error":"no archive"}});
	let earlier = json!({"archive_recovery":{"error":null,
		"failed_days":[{"day":"2024-05-01","error":"no archive"}]}});
	let both = json!({"error":"no dump","archive_recovery":{"error":"no archive"}});
	assert_eq!(cycle_error(&json!({})), None);
	assert_eq!(cycle_error(&neither), None);
	assert_eq!(cycle_error(&dump).unwrap(), "no dump");
	assert_eq!(
		cycle_error(&archive).unwrap(),
		"archive recovery: no archive"
	);
	assert_eq!(cycle_error(&earlier), cycle_error(&archive));
	assert_eq!(
		cycle_error(&both).unwrap(),
		"no dump; archive recovery: no archive"
	);
}

#[test]
fn the_record_bound_is_checked_before_any_work() {
	let validate = |max_record_bytes| {
		let settings = Settings {
			root: "sync".into(),
			max_record_bytes,
			..Settings::default()
		};
		settings.validate()
	};
	for allowed in [1, 256 * 1024 * 1024] {
		assert!(validate(allowed).is_ok(), "{allowed}");
	}
	for refused in [0, 256 * 1024 * 1024 + 1] {
		let error = format!("{:#}", validate(refused).unwrap_err());
		assert_eq!(error, "max_record_bytes: invalid record bound", "{refused}");
	}
}

#[tokio::test]
async fn a_signal_and_a_lost_lease_end_a_pass() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let root = directory.path();
	crate::init(root)?;
	crate::scope::configure_scope(root)?;
	for (kind, at) in [
		("capture_receipt", "2024-05-01T02:00:00Z"),
		("capture_stop", "2024-05-01T03:00:00Z"),
		("capture_receipt", "2024-05-01T09:00:00Z"),
	] {
		spool::CaptureLock::acquire(root)?.record_event(kind, "fixture", at.parse()?, None)?;
	}
	let settings = Settings {
		root: root.into(),
		reserve_bytes: 0,
		..Settings::default()
	};
	let guard = Config::new(settings.clone(), String::new()).guard;
	let archives = gaps::Source {
		base: "not a URL".into(),
		loopback: false,
		now: || "2024-05-02T03:00:00Z".parse().unwrap(),
	};
	let pass = async |shutdown| {
		let url = Some("not a database");
		let mut turn = gaps::Turn::default();
		let outcome = recover_gaps(&settings, url, &guard, &archives, &mut turn, shutdown).await;
		assert_eq!(turn, gaps::Turn::default());
		outcome
	};
	let (report, result, signal) = pass(std::future::ready(Ok(()))).await;
	assert!(matches!(signal, Some(Ok(()))));
	assert!(crate::interrupt::import_interrupted(&result.unwrap_err()));
	assert_eq!(report["pending_days"][0]["day"], "2024-05-01");
	assert_eq!(report["probed_archives"], 0);

	let lost = std::future::ready(Err(std::io::Error::other(crate::database::Lost)));
	let (_, result, signal) = pass(lost).await;
	assert!(result.is_err());
	assert!(signal.unwrap().unwrap_err().to_string().contains("lease"));
	Ok(())
}

/// The whole loop with synthetic capture events, a clock that the test sets, and
/// a server of fixture dumps and archives. Hosted CI runs it.
#[cfg(unix)]
mod postgres {
	use super::*;
	use crate::{
		interrupt::import_interrupted,
		typed_tests::{Fixture, jump, record, until},
	};
	use bzip2::write::BzEncoder;
	use edd_eddn::storage;
	use edd_test_support::IsolatedPostgres;
	use std::{
		collections::{HashMap, HashSet},
		io::{BufRead, BufReader, Write},
		net::{TcpListener, TcpStream},
		sync::{
			Arc, Mutex,
			atomic::{AtomicI64, Ordering},
		},
	};

	const JUMPS: &str = "Journal.FSDJump-2026-12-08.jsonl.bz2";
	const PLACES: &str = "Journal.Location-2026-12-08.jsonl.bz2";
	const WAIT: Duration = Duration::from_secs(60);

	static CLOCK: AtomicI64 = AtomicI64::new(0);

	fn now() -> DateTime<Utc> {
		DateTime::from_timestamp(CLOCK.load(Ordering::SeqCst), 0).unwrap()
	}

	fn set_clock(at: &str) -> Result<()> {
		CLOCK.store(at.parse::<DateTime<Utc>>()?.timestamp(), Ordering::SeqCst);
		Ok(())
	}

	#[derive(Default)]
	struct Site {
		/// Archives with records. Any other is empty.
		archives: HashMap<&'static str, Vec<u8>>,
		missing: HashSet<&'static str>,
		/// Archives whose download fails, or stops halfway and never ends.
		failing: HashSet<&'static str>,
		stalled: HashSet<&'static str>,
		requests: Vec<String>,
		dump_checks: usize,
	}

	type Shared = Arc<Mutex<Site>>;

	fn count(site: &Shared, request: &str) -> usize {
		let site = site.lock().unwrap();
		site.requests.iter().filter(|seen| *seen == request).count()
	}

	fn archive(records: &[Value]) -> Result<Vec<u8>> {
		let mut encoder = BzEncoder::new(Vec::new(), bzip2::Compression::fast());
		for record in records {
			writeln!(encoder, "{record}")?;
		}
		Ok(encoder.finish()?)
	}

	fn answer(socket: TcpStream, dump: &[u8], site: &Shared) -> Result<()> {
		let mut socket = BufReader::new(socket);
		let mut request = String::new();
		socket.read_line(&mut request)?;
		let mut line = String::new();
		while socket.read_line(&mut line)? > 2 {
			line.clear();
		}
		let mut socket = socket.into_inner();
		let mut fields = request.split_whitespace();
		let method = fields.next().context("method")?;
		let path = fields.next().context("path")?;
		let mut body = dump.to_vec();
		let mut stalled = false;
		if path.starts_with("/EDDN/") {
			let file = path.rsplit('/').next().context("file")?;
			let mut site = site.lock().unwrap();
			site.requests.push(format!("{method} {file}"));
			let status = if site.missing.contains(file) {
				Some("404 Not Found")
			} else if method == "GET" && site.failing.contains(file) {
				Some("503 Service Unavailable")
			} else {
				None
			};
			if let Some(status) = status {
				write!(
					socket,
					"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
				)?;
				return Ok(());
			}
			stalled = site.stalled.contains(file);
			body = match site.archives.get(file) {
				Some(body) => body.clone(),
				None => archive(&[])?,
			};
		} else {
			site.lock().unwrap().dump_checks += 1;
		}
		write!(
			socket,
			"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\nETag: \"{path}\"\r\nLast-Modified: Fri, 11 Dec 2026 04:39:29 GMT\r\n\r\n",
			body.len()
		)?;
		if method == "GET" && stalled {
			socket.write_all(&body[..body.len() / 2])?;
			// The client has to give up, which closes its side.
			let _ = std::io::Read::read(&mut socket, &mut [0])?;
		} else if method == "GET" {
			socket.write_all(&body)?;
		}
		Ok(())
	}

	fn serve(dump: Vec<u8>, site: &Shared) -> Result<String> {
		let listener = TcpListener::bind("127.0.0.1:0")?;
		let address = format!("http://{}", listener.local_addr()?);
		let site = Arc::clone(site);
		let dump = Arc::new(dump);
		std::thread::spawn(move || {
			for socket in listener.incoming().flatten() {
				let (dump, site) = (Arc::clone(&dump), Arc::clone(&site));
				std::thread::spawn(move || answer(socket, &dump, &site));
			}
		});
		Ok(address)
	}

	fn state(root: &Path) -> Result<Value> {
		storage::load(&root.join("maintenance.json"))
	}

	async fn reached(what: &str, mut condition: impl FnMut() -> bool) -> Result<()> {
		tokio::time::timeout(WAIT, async {
			while !condition() {
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
		})
		.await
		.with_context(|| format!("not reached: {what}"))
	}

	#[test]
	#[ignore = "explicit loopback HTTP and isolated PostgreSQL fixture"]
	fn a_gap_is_recovered_once_despite_failures_and_a_restart() -> Result<()> {
		let runtime = tokio::runtime::Runtime::new()?;
		let result = runtime.block_on(recovers_a_gap());
		// A pass that ignores its signal must not keep a failed test from ending.
		runtime.shutdown_timeout(WAIT);
		result
	}

	#[expect(
		clippy::too_many_lines,
		reason = "one gap goes through every state of its recovery in order"
	)]
	async fn recovers_a_gap() -> Result<()> {
		let mut pg = IsolatedPostgres::start().await?;
		let mut fixture = Fixture::start(&pg).await?;
		let root = fixture.root().to_owned();
		for (kind, at) in [
			("capture_receipt", "2026-12-08T02:00:00Z"),
			("capture_stop", "2026-12-08T03:00:00Z"),
			("capture_receipt", "2026-12-09T09:00:00Z"),
		] {
			spool::CaptureLock::acquire(&root)?.record_event(kind, "fixture", at.parse()?, None)?;
		}
		let site = Shared::default();
		{
			let mut site = site.lock().unwrap();
			let jumps = archive(&[jump(20, "2026-12-08T06:00:00Z", 600)])?;
			site.archives.insert(JUMPS, jumps);
			site.missing.insert(PLACES);
			site.failing.insert(JUMPS);
		}
		let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
		serde_json::to_writer(&mut encoder, &[record(9, "2026-12-10T21:59:00Z", 1_100)])?;
		let address = serve(encoder.finish()?, &site)?;
		let mut settings = Settings {
			root: root.clone(),
			day_url: format!("{address}/day"),
			week_url: format!("{address}/week"),
			month_url: format!("{address}/month"),
			reserve_bytes: 1,
			bootstrap_month: true,
			allow_loopback_http: true,
			..Settings::default()
		};
		let archives = gaps::Source {
			base: format!("{address}/EDDN"),
			loopback: true,
			now,
		};
		let (url, guard) = (fixture.url.clone(), fixture.guard.clone());
		let once = async |settings: &Settings| -> Result<Value> {
			let mut config = Config::cli(
				settings.clone(),
				Some(url.clone()),
				guard.clone(),
				true,
				false,
			);
			config.archives = archives.clone();
			tokio::time::timeout(WAIT, Box::pin(run(config, std::future::pending()))).await??;
			state(&root)
		};
		let requests = || site.lock().unwrap().requests.len();

		// Nobody asked for recovery, although the day is over.
		set_clock("2026-12-09T03:00:00Z")?;
		assert_eq!(once(&settings).await?["archive_recovery"], Value::Null);
		// The site can still change the files of the day.
		settings.fill_gaps = true;
		set_clock("2026-12-09T01:59:59Z")?;
		let report = once(&settings).await?["archive_recovery"].clone();
		assert_eq!(report["pending_days"][0]["day"], "2026-12-08");
		assert_eq!(requests(), 0);

		// A download of the first day fails whenever the day has its turn, beside
		// the next day, dumps and messages.
		set_clock("2026-12-10T02:00:00Z")?;
		let loop_settings = Settings {
			interval_seconds: 1,
			..settings.clone()
		};
		let fence = Fence::acquire(&mut fixture.db, "fixture")
			.await?
			.context("lease")?;
		sqlx::query(
			"UPDATE edda_galaxy.maintenance_lease SET expires_at = now() + interval '1 hour'",
		)
		.execute(&mut fixture.db)
		.await?;
		let owner = ResourceGuard {
			fence: Some(fence.clone()),
			..guard.clone()
		};
		let mut status_db = crate::database::connect(Some(&url)).await?;
		let (stop, mut stopping) = tokio::sync::watch::channel(false);
		let mut stopped = stop.subscribe();
		let running = run_with_messages(
			&loop_settings,
			Some(&url),
			&owner,
			Invocation::Cli {
				once: false,
				rebootstrap: false,
			},
			&archives,
			&mut status_db,
			async move {
				let _ = stopping.wait_for(|stopping| *stopping).await;
				Ok(())
			},
		);
		// A failed check also ends maintenance, and never waits long for it.
		let ending = async {
			tokio::select! {
				result = Box::pin(running) => Ok(result),
				() = async {
					let _ = stopped.wait_for(|stopped| *stopped).await;
					tokio::time::sleep(WAIT).await;
				} => Err(anyhow::anyhow!("maintenance did not stop")),
			}
		};
		let families = edd_galaxy::projected_archive_families().count();
		let download = format!("GET {JUMPS}");
		let checks = async {
			let failed = "SELECT phase = 'error' AND next_poll IS NOT NULL
				AND last_error LIKE 'archive recovery: download 2026-12-08 Journal.FSDJump%'
				FROM edda_galaxy.maintenance_status";
			until(&mut fixture.db, failed).await?;
			let next = format!(
				"SELECT count(*) = {families} FROM edda_galaxy.archive_receipt
				WHERE day = '2026-12-09'"
			);
			until(&mut fixture.db, &next).await?;
			let checks = site.lock().unwrap().dump_checks;
			let tries = count(&site, &download);
			fixture.push(&jump(21, "2026-12-10T12:00:00Z", 2_100))?;
			reached("another turn, after another dump cycle", || {
				count(&site, &download) > tries && site.lock().unwrap().dump_checks > checks
			})
			.await?;
			let merged = "SELECT ack = 1 FROM edda_galaxy.eddn_worker_status";
			until(&mut fixture.db, merged).await?;
			until(&mut fixture.db, failed).await?;

			// Shutdown comes in the middle of the next download.
			let tries = {
				let mut site = site.lock().unwrap();
				site.failing.clear();
				site.stalled.insert(JUMPS);
				let seen = site.requests.iter();
				seen.filter(|request| **request == download).count()
			};
			reached("a stalled download", || count(&site, &download) > tries).await
		};
		let watching = async {
			let checked = checks.await;
			stop.send_replace(true);
			checked
		};
		let (ended, checked) = tokio::join!(ending, watching);
		checked.with_context(|| format!("maintenance ended with {ended:?}"))?;
		assert!(import_interrupted(&ended?.unwrap_err()));
		fence.release(&mut fixture.db).await?;
		assert_eq!(fixture.population(21).await?, 2_100);
		let received = "SELECT count(*) FROM edda_galaxy.archive_receipt";
		let before = fixture.count(received).await?;
		let next_day = i64::try_from(families)?;
		assert!(
			before > next_day,
			"archives before the failing one are done"
		);

		// A new process goes on, and only a file that is not there stays pending.
		site.lock().unwrap().stalled.clear();
		let report = once(&settings).await?["archive_recovery"].clone();
		assert_eq!(report["error"], Value::Null);
		assert_eq!(fixture.population(20).await?, 600);
		let completed = report["completed_artifacts"].as_i64().context("count")?;
		assert_eq!(fixture.count(received).await?, before + completed);
		let pending = report["pending_archives"].as_array().context("pending")?;
		assert_eq!(
			pending[0],
			json!({"day":"2026-12-08","family":"Journal.Location","state":"gap pending archive"})
		);
		assert!(
			pending[1..]
				.iter()
				.all(|row| row["state"] == "gap pending location archive")
		);

		// It appears later. Every other archive was read once.
		site.lock().unwrap().missing.clear();
		let report = once(&settings).await?["archive_recovery"].clone();
		assert_eq!(report["pending_days"], json!([]));
		assert_eq!(fixture.count(received).await?, 2 * next_day);
		{
			let site = site.lock().unwrap();
			let mut read = HashSet::new();
			for request in &site.requests {
				if request.starts_with("GET ") && *request != download {
					assert!(read.insert(request), "{request} twice");
				}
			}
			assert_eq!(read.len(), 2 * families - 1);
		}

		let done = requests();
		let report = once(&settings).await?["archive_recovery"].clone();
		assert_eq!(report["completed_artifacts"], 0);
		assert_eq!(report["probed_archives"], 0);
		assert_eq!(requests(), done);
		drop(fixture);
		pg.stop().await?;
		Ok(())
	}
}
