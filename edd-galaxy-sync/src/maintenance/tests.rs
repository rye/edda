//! Archive recovery as the shared maintenance loop schedules it.
use super::*;
use crate::encoding::Encoding;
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
	scope::configure_scope(root)?;
	for (kind, at) in [
		(
			spool::CaptureEventKind::CaptureReceipt,
			"2024-05-01T02:00:00Z",
		),
		(spool::CaptureEventKind::CaptureStop, "2024-05-01T03:00:00Z"),
		(
			spool::CaptureEventKind::CaptureReceipt,
			"2024-05-01T09:00:00Z",
		),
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

	let lost = std::future::ready(Err(std::io::Error::other(Lost)));
	let (_, result, signal) = pass(lost).await;
	assert!(result.is_err());
	assert!(signal.unwrap().unwrap_err().to_string().contains("lease"));
	Ok(())
}

/// Neither pass gets as far as the network. The default URLs of a test end at this computer.
#[tokio::test]
async fn a_failure_beside_a_requested_pass_stays_a_failure_of_maintenance() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let root = directory.path();
	crate::init(root)?;
	scope::configure_scope(root)?;
	let settings = Settings {
		root: root.into(),
		..Settings::default()
	};
	let guard = Config::new(settings.clone(), String::new()).guard;
	let pass = async |shutdown: std::pin::Pin<Box<dyn Future<Output = std::io::Result<()>>>>| {
		let mut retirements = Vec::new();
		let (cycle, ended) = check_dumps(
			&settings,
			Some("not a database"),
			&guard,
			Invocation::Hosted,
			Some(ArtifactKind::Day),
			&mut retirements,
			shutdown,
		)
		.await;
		(
			requests::failed_pass(true, ended, cycle.unwrap_err()),
			ended,
		)
	};
	for beside in ["live messages are not merged", "lease renewal failed"] {
		let failed = std::future::ready(Err(std::io::Error::other(beside)));
		let (error, ended) = pass(Box::pin(failed)).await;
		assert_eq!(ended, Some(Ended::Failed));
		assert!(!error.is::<requests::ManualPass>());
		assert_eq!(error.to_string(), beside);
	}
	// This root has no coverage that a day could extend.
	let (error, ended) = pass(Box::pin(std::future::pending())).await;
	assert_eq!(ended, None);
	assert!(error.is::<requests::ManualPass>());
	Ok(())
}

/// The whole loop with synthetic capture events, a clock that the test sets, and
/// a server of fixture dumps and archives. Hosted CI runs it.
#[cfg(unix)]
mod postgres {
	use super::*;
	use crate::{
		download::Artifact,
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
		/// Archives and dumps whose download fails, or an archive that stops halfway and never ends.
		failing: HashSet<&'static str>,
		stalled: HashSet<&'static str>,
		requests: Vec<String>,
		dump_checks: usize,
		/// Dumps that replace the common one, with their publication time.
		published: HashMap<&'static str, (Vec<u8>, &'static str)>,
		/// Dumps whose answer waits, or is an error.
		held: HashSet<&'static str>,
		refused: HashSet<&'static str>,
		/// Dumps whose download waits in the middle.
		halfway: HashSet<&'static str>,
		dump_downloads: Vec<String>,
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

	fn dump(at: &str, population: i64) -> Result<Vec<u8>> {
		let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
		serde_json::to_writer(&mut encoder, &[record(9, at, population)])?;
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
		let mut modified = "Fri, 11 Dec 2026 04:39:29 GMT";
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
			while site.lock().unwrap().held.contains(path) {
				std::thread::sleep(Duration::from_millis(20));
			}
			let mut site = site.lock().unwrap();
			if site.refused.contains(path) || (method == "GET" && site.failing.contains(path)) {
				write!(
					socket,
					"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
				)?;
				return Ok(());
			}
			if method == "GET" {
				site.dump_downloads.push(path.to_owned());
			}
			if let Some((dump, at)) = site.published.get(path) {
				body.clone_from(dump);
				modified = at;
			}
		}
		write!(
			socket,
			"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\nETag: \"{path} {modified}\"\r\nLast-Modified: {modified}\r\n\r\n",
			body.len()
		)?;
		if method == "GET" && stalled {
			socket.write_all(&body[..body.len() / 2])?;
			// The client has to give up, which closes its side.
			let _ = std::io::Read::read(&mut socket, &mut [0])?;
		} else if method == "GET" && site.lock().unwrap().halfway.contains(path) {
			let (first, second) = body.split_at(body.len() / 2);
			socket.write_all(first)?;
			while site.lock().unwrap().halfway.contains(path) {
				std::thread::sleep(Duration::from_millis(20));
			}
			socket.write_all(second)?;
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

	/// A lease that nothing has to renew.
	async fn long_lease(db: &mut Connection) -> Result<Fence> {
		let fence = Fence::acquire(db, "fixture").await?.context("lease")?;
		sqlx::query(
			"UPDATE edda_galaxy.maintenance_lease \
			SET expires_at = now() + interval '1 hour'",
		)
		.execute(db)
		.await?;
		Ok(fence)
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
			(
				spool::CaptureEventKind::CaptureReceipt,
				"2026-12-08T02:00:00Z",
			),
			(spool::CaptureEventKind::CaptureStop, "2026-12-08T03:00:00Z"),
			(
				spool::CaptureEventKind::CaptureReceipt,
				"2026-12-09T09:00:00Z",
			),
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
		let address = serve(dump("2026-12-10T21:59:00Z", 1_100)?, &site)?;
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
		let fence = long_lease(&mut fixture.db).await?;
		let owner = ResourceGuard {
			fence: Some(fence.clone()),
			..guard.clone()
		};
		let mut status_db = database::connect(Some(&url)).await?;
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

	async fn queue(db: &mut Connection, tier: &str) -> Result<()> {
		let queued: bool = sqlx::query_scalar(
			"UPDATE edda_galaxy.spansh_request SET requested_at = clock_timestamp() WHERE tier = $1
			RETURNING outcome IS DISTINCT FROM 'running'
				AND (started_at IS NULL OR requested_at > started_at)",
		)
		.bind(tier)
		.fetch_one(&mut *db)
		.await?;
		assert!(queued, "{tier}");
		Ok(())
	}

	/// Asks for a dump whose answer waits, and returns once the worker has claimed it.
	async fn ask(db: &mut Connection, site: &Shared, path: &'static str) -> Result<()> {
		let tier = &path[1..];
		site.lock().unwrap().held.insert(path);
		queue(db, tier).await?;
		let running = format!(
			"SELECT r.outcome = 'running' AND r.started_at > r.requested_at AND s.phase = 'polling'
			FROM edda_galaxy.spansh_request r, edda_galaxy.maintenance_status s
			WHERE r.tier = '{tier}'"
		);
		until(db, &running).await
	}

	async fn outcome(db: &mut Connection, tier: &str) -> Result<Option<String>> {
		Ok(
			sqlx::query_scalar("SELECT outcome FROM edda_galaxy.spansh_request WHERE tier = $1")
				.bind(tier)
				.fetch_one(db)
				.await?,
		)
	}

	/// The phase, the next scheduled pass and the last error.
	async fn schedule(
		db: &mut Connection,
	) -> Result<(String, Option<DateTime<Utc>>, Option<String>)> {
		Ok(sqlx::query_as(
			"SELECT phase, next_poll, last_error FROM edda_galaxy.maintenance_status",
		)
		.fetch_one(db)
		.await?)
	}

	#[test]
	#[ignore = "explicit loopback HTTP and isolated PostgreSQL fixture"]
	fn requests_end_in_every_state_beside_an_unchanged_schedule() -> Result<()> {
		let runtime = tokio::runtime::Runtime::new()?;
		let result = runtime.block_on(answers_requests());
		runtime.shutdown_timeout(WAIT);
		result
	}

	#[expect(
		clippy::too_many_lines,
		reason = "one worker goes through every state of a request in order"
	)]
	async fn answers_requests() -> Result<()> {
		let mut pg = IsolatedPostgres::start().await?;
		let mut fixture = Fixture::start(&pg).await?;
		let root = fixture.root().to_owned();
		// A worker died in the middle of the week. The dashboard adds the month.
		sqlx::raw_sql(
			"INSERT INTO edda_galaxy.spansh_request (tier) VALUES ('month');
			UPDATE edda_galaxy.spansh_request SET outcome = 'running', attempts = 1,
				requested_at = now() - interval '2 minutes', started_at = now() - interval '1 minute'
			WHERE tier = 'week'",
		)
		.execute(&mut fixture.db)
		.await?;
		let site = Shared::default();
		site.lock().unwrap().held.insert("/month");
		let address = serve(dump("2026-12-10T21:59:00Z", 1_100)?, &site)?;
		let settings = Settings {
			root: root.clone(),
			day_url: format!("{address}/day"),
			week_url: format!("{address}/week"),
			month_url: format!("{address}/month"),
			reserve_bytes: 1,
			bootstrap_month: true,
			allow_loopback_http: true,
			..Settings::default()
		};
		let url = fixture.url.clone();
		let fence = long_lease(&mut fixture.db).await?;
		let guard = ResourceGuard {
			fence: Some(fence.clone()),
			database_volume: None,
			..fixture.guard.clone()
		};
		let archives = gaps::Source {
			base: format!("{address}/EDDN"),
			loopback: true,
			now: Utc::now,
		};
		let mut status_db = database::connect(Some(&url)).await?;
		let (fail, mut failing) = tokio::sync::watch::channel(false);
		let running = run_with_messages(
			&settings,
			Some(&url),
			&guard,
			Invocation::Hosted,
			&archives,
			&mut status_db,
			async move {
				let _ = failing.wait_for(|failing| *failing).await;
				Err(std::io::Error::other("synthetic failure beside the pass"))
			},
		);
		let checks = async {
			// The first pass still waits for its answer, and the request keeps its place.
			let waiting = "SELECT s.phase = 'polling' AND r.outcome IS NULL
					AND r.started_at IS NULL AND r.attempts = 1
				FROM edda_galaxy.maintenance_status s, edda_galaxy.spansh_request r
				WHERE r.tier = 'week'";
			until(&mut fixture.db, waiting).await?;
			site.lock().unwrap().held.clear();
			// The month covers all dates of this week.
			let idle = "SELECT s.phase = 'idle' AND s.next_poll IS NOT NULL
					AND r.outcome = 'completed' AND r.attempts = 2
				FROM edda_galaxy.maintenance_status s, edda_galaxy.spansh_request r
				WHERE r.tier = 'week'";
			until(&mut fixture.db, idle).await?;
			assert_eq!(fixture.population(9).await?, 1_100);
			// Requests for map tiles are answered beside the passes. This host can't build.
			sqlx::query(
				"UPDATE edda_galaxy.tile_job \
				SET command = 'build', commanded_at = clock_timestamp()",
			)
			.execute(&mut fixture.db)
			.await?;
			let refused = "SELECT refusal = 'no_volume' AND status->>'holder' = lease.holder::text
				FROM edda_galaxy.tile_job, edda_galaxy.maintenance_lease lease";
			until(&mut fixture.db, refused).await?;
			let scheduled = schedule(&mut fixture.db).await?;
			assert_eq!(scheduled.2, None);

			let next = dump("2026-12-11T21:59:00Z", 1_200)?;
			let at = "Sat, 12 Dec 2026 04:39:29 GMT";
			let after_a_gap = "Tue, 15 Dec 2026 04:39:29 GMT";
			let pin = root.join(crate::month_pin::BOOTSTRAP_PIN);
			let month = Artifact {
				url: settings.month_url.clone(),
				bytes: 1,
				sha256: None,
				etag: "\"pinned\"".into(),
				encoding: Encoding::Gzip,
				kind: ArtifactKind::Month,
				coverage_start: DateTime::UNIX_EPOCH,
				coverage_end: "2026-12-12T04:39:29Z".parse()?,
			};
			for (path, expected, reason) in [
				("/week", "unchanged", None),
				("/month", "unchanged", None),
				("/day", "completed", None),
				("/day", "unchanged", None),
				("/week", "failed", Some("check_failed")),
				("/week", "failed", Some("download_failed")),
				("/day", "failed", Some("gap")),
				("/month", "failed", Some("month_pending")),
			] {
				let tier = &path[1..];
				if reason == Some("month_pending") {
					// It ends before the site is asked for anything.
					atomic(&pin, &month)?;
					queue(&mut fixture.db, tier).await?;
				} else {
					ask(&mut fixture.db, &site, path).await?;
				}
				{
					let mut site = site.lock().unwrap();
					site.refused.clear();
					match reason {
						None if expected == "completed" => {
							site.published.insert(path, (next.clone(), at));
							site.halfway.insert(path);
						}
						Some("check_failed") => {
							site.refused.insert(path);
						}
						Some("download_failed") => {
							site.published.insert(path, (next.clone(), at));
							site.failing.insert(path);
						}
						Some("gap") => {
							site.published.insert(path, (next.clone(), after_a_gap));
						}
						_ => {}
					}
					site.held.clear();
				}
				if expected == "completed" {
					let half = format!(
						"SELECT phase = 'downloading' AND bytes = {}
							AND chain_state->'bytes_received' = to_jsonb({})
						FROM edda_galaxy.maintenance_status",
						next.len(),
						next.len() / 2
					);
					until(&mut fixture.db, &half).await?;
					site.lock().unwrap().halfway.clear();
				}
				let ended = format!(
					"SELECT outcome <> 'running' AND finished_at > requested_at
					FROM edda_galaxy.spansh_request WHERE tier = '{tier}'"
				);
				until(&mut fixture.db, &ended).await?;
				let ended: (String, Option<String>, bool) = sqlx::query_as(
					"SELECT outcome, reason, finished_at >= started_at
					FROM edda_galaxy.spansh_request WHERE tier = $1",
				)
				.bind(tier)
				.fetch_one(&mut fixture.db)
				.await?;
				assert_eq!(
					ended,
					(expected.into(), reason.map(str::to_owned), true),
					"{path}"
				);
				assert_eq!(schedule(&mut fixture.db).await?, scheduled, "{path}");
				let manual = state(&root)?["manual_request"].clone();
				assert_eq!(manual["tier"], tier);
				assert_eq!(manual["outcome"], expected);
				assert_eq!(manual["reason"], json!(reason));
			}
			std::fs::remove_file(&pin)?;
			assert_eq!(fixture.population(9).await?, 1_200);
			// Nothing that was already imported is read again.
			assert_eq!(
				site.lock().unwrap().dump_downloads,
				["/month", "/week", "/day"]
			);

			// All at once: the day has not changed, and covers the dates of the others.
			{
				let mut site = site.lock().unwrap();
				site.failing.clear();
				for path in ["/day", "/week", "/month"] {
					site.published.insert(path, (next.clone(), at));
				}
			}
			sqlx::query(
				"UPDATE edda_galaxy.spansh_request SET requested_at = clock_timestamp()
					+ CASE tier WHEN 'month' THEN interval '0' WHEN 'day' THEN interval '1 ms'
						ELSE interval '2 ms' END",
			)
			.execute(&mut fixture.db)
			.await?;
			let done = "SELECT bool_and(outcome NOT IN ('running') AND finished_at > requested_at)
				FROM edda_galaxy.spansh_request";
			until(&mut fixture.db, done).await?;
			let order: Vec<(String, String, Option<String>)> = sqlx::query_as(
				"SELECT tier, outcome, reason \
				FROM edda_galaxy.spansh_request ORDER BY started_at",
			)
			.fetch_all(&mut fixture.db)
			.await?;
			let expected = [
				("month", "completed"),
				("day", "unchanged"),
				("week", "completed"),
			];
			let expected = expected.map(|(tier, end)| (tier.to_owned(), end.to_owned(), None));
			assert_eq!(order, expected);
			assert_eq!(schedule(&mut fixture.db).await?, scheduled);
			assert_eq!(
				site.lock().unwrap().dump_downloads[3..],
				["/month", "/week"]
			);
			let chain: Value =
				sqlx::query_scalar("SELECT chain_state FROM edda_galaxy.maintenance_status")
					.fetch_one(&mut fixture.db)
					.await?;
			assert_eq!(chain["queues_requests"], true);
			assert_eq!(chain["bytes_received"], Value::Null);
			for tier in ["day", "week", "month"] {
				let latest = &chain["dumps"][tier];
				assert_eq!(latest["published_at"], "2026-12-12T04:39:29Z", "{tier}");
				assert_eq!(latest["window_end"], "2026-12-11T22:00:00Z", "{tier}");
				assert_eq!(latest["bytes"], next.len(), "{tier}");
				assert_eq!(latest["imported"], true, "{tier}");
				assert!(latest["imported_at"].is_string(), "{tier}");
			}

			// Something else fails while a request runs.
			ask(&mut fixture.db, &site, "/day").await
		};
		let watching = async {
			let checked = checks.await;
			fail.send_replace(true);
			checked
		};
		let ending = tokio::time::timeout(3 * WAIT, Box::pin(running));
		let (ended, checked) = tokio::join!(ending, watching);
		site.lock().unwrap().held.clear();
		checked.with_context(|| format!("maintenance ended with {ended:?}"))?;
		let error = ended?.unwrap_err();
		assert!(!error.is::<requests::ManualPass>());
		assert!(error.to_string().contains("synthetic failure"));
		stored::record_failure(&mut fixture.db, &fence, &error).await?;
		let (phase, _, last_error) = schedule(&mut fixture.db).await?;
		assert_eq!(phase, "error");
		assert_eq!(last_error, Some(format!("{error:#}")));

		// The next holder goes on with what this one left.
		let left = outcome(&mut fixture.db, "day").await?;
		assert_eq!(left.as_deref(), Some("running"));
		fence.release(&mut fixture.db).await?;
		let next = long_lease(&mut fixture.db).await?;
		let table = requests::Stored::new(Some(&url), &next);
		Requests::new(table).start().await?;
		let left = outcome(&mut fixture.db, "day").await?;
		assert_eq!(left, None);
		drop(fixture);
		pg.stop().await?;
		Ok(())
	}
}
