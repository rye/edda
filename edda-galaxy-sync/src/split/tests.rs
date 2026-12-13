use super::*;
use flate2::{Compression, write::GzEncoder};
use std::{io::BufRead, net::TcpListener, num::NonZeroU64, sync::Arc, thread, time::Duration};
use tempfile::tempdir;

fn policy(systems: Option<u64>) -> Policy {
	Policy {
		systems: systems.and_then(NonZeroU64::new),
		index_systems: true,
		zstd_level: 3,
	}
}

fn records(padding: usize) -> Vec<String> {
	let mut seed = 92_u32;
	[9, u64::MAX, 2, 72, 14].into_iter().enumerate().map(|(i, id)| {
		let noise: String = (0..padding).map(|_| {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			char::from(b'a' + u8::try_from(seed % 26).expect("alphabet index fits in u8"))
		}).collect();
		format!(r#"{{ "nest": [{{"date":"wrong","id64":0,"s":"brackets ]{{ and quote \" and slash \\"}}], "id64": {id}, "date": "2026-01-0{}T00:00:00Z", "noise":"{noise}" }}"#, i + 1)
	}).collect()
}

fn gzip(records: &[String]) -> Result<Vec<u8>> {
	let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
	gzip.write_all(b" [\n")?;
	gzip.write_all(records.join(",\n ").as_bytes())?;
	gzip.write_all(b"\n]\n")?;
	Ok(gzip.finish()?)
}

fn manifest(dir: &Path) -> Result<Manifest> {
	Ok(serde_json::from_reader(File::open(
		dir.join("manifest.json"),
	)?)?)
}

fn verify_shards(dir: &Path, manifest: &Manifest, expected: &[String]) -> Result<()> {
	let mut ordinal = 0;
	let mut decoded = Vec::new();
	for entry in &manifest.shards {
		let compressed = fs::read(dir.join(&entry.file))?;
		assert_eq!(entry.sha256, format!("{:x}", Sha256::digest(&compressed)));
		assert_eq!(entry.compressed_bytes, compressed.len() as u64);
		let raw = zstd::stream::decode_all(compressed.as_slice())?;
		assert_eq!(entry.raw_bytes, raw.len() as u64);
		let end = ordinal + usize::try_from(entry.system_count)?;
		assert_eq!(entry.first_ordinal, Some(ordinal as u64 + 1));
		assert_eq!(entry.last_ordinal, Some(end as u64));
		assert_eq!(
			raw,
			format!("[{}]", expected[ordinal..end].join(",")).as_bytes()
		);
		let rows: Vec<serde_json::Value> = serde_json::from_slice(&raw)?;
		for (index, row) in rows.into_iter().enumerate() {
			let date = row["date"].as_str().unwrap();
			decoded.push((
				row["id64"].as_u64().unwrap(),
				(ordinal + index + 1) as u64,
				format!("{}.000000000Z", date.strip_suffix('Z').unwrap()),
			));
		}
		ordinal = end;
	}
	assert_eq!(ordinal, expected.len());
	let db = Connection::open(dir.join("index.sqlite"))?;
	let mut query = db.prepare("SELECT id64, ordinal, stamped_at FROM systems WHERE stamped_at >= ?1 AND id64 >= ?2 ORDER BY id64, ordinal")?;
	let threshold = "2026-01-02T00:00:00.000000000Z";
	let rows = query
		.query_map(params![threshold, 9_u64.to_be_bytes()], |row| {
			Ok((
				u64::from_be_bytes(row.get(0)?),
				row.get::<_, u64>(1)?,
				row.get::<_, String>(2)?,
			))
		})?
		.collect::<rusqlite::Result<Vec<_>>>()?;
	decoded.retain(|(id, _, date)| *id >= 9 && date.as_str() >= threshold);
	decoded.sort_unstable();
	assert_eq!(rows, decoded);
	Ok(())
}

#[test]
fn round_trip_and_whole() -> Result<()> {
	let tmp = tempdir()?;
	let source = tmp.path().join("source.gz");
	let records = records(0);
	fs::write(&source, gzip(&records)?)?;
	for (tier, count) in [
		("full", Some(3)),
		("1month", Some(2)),
		("7days", None),
		("1day", None),
	] {
		let out = tmp.path().join(tier);
		let split = split(
			&Input::Local(source.clone()),
			&out,
			tier,
			policy(count),
			1,
			0,
		)?;
		assert!(split.complete);
		let shard_size = count
			.map(usize::try_from)
			.transpose()?
			.unwrap_or(records.len());
		assert_eq!(split.shards.len(), records.len().div_ceil(shard_size));
		verify_shards(&out, &split, &records)?;
	}
	Ok(())
}

#[test]
fn local_resume_matches_uninterrupted_bytes() -> Result<()> {
	let tmp = tempdir()?;
	let source = tmp.path().join("source.gz");
	let records = records(620_000);
	fs::write(&source, gzip(&records)?)?;
	let input = Input::Local(source);
	let interrupted = tmp.path().join("interrupted");
	let fresh = tmp.path().join("fresh");
	let result = run(
		&input,
		&interrupted,
		"full",
		policy(Some(2)),
		1,
		&Client::new(),
		(0, &|_| Ok(u64::MAX), |_| anyhow::bail!("interrupted")),
	);
	assert_eq!(result.unwrap_err().to_string(), "interrupted");
	assert_eq!(manifest(&interrupted)?.shards.len(), 1);
	assert!(checkpoint_offset(&interrupted)? > 0);
	let resumed = split(&input, &interrupted, "full", policy(Some(2)), 1, 0)?;
	let uninterrupted = split(&input, &fresh, "full", policy(Some(2)), 1, 0)?;
	assert_eq!(resumed, uninterrupted);
	assert_eq!(
		fs::read(interrupted.join("manifest.json"))?,
		fs::read(fresh.join("manifest.json"))?
	);
	for shard in &resumed.shards {
		assert_eq!(
			fs::read(interrupted.join(&shard.file))?,
			fs::read(fresh.join(&shard.file))?
		);
	}
	verify_shards(&interrupted, &resumed, &records)
}

fn checkpoint_offset(out: &Path) -> Result<u64> {
	let db = Connection::open(out.join("index.sqlite"))?;
	let bytes: Vec<u8> = db.query_row("SELECT state FROM resume", [], |row| row.get(0))?;
	let resume: Resume = serde_json::from_slice(&bytes)?;
	Ok(resume.point.range_start())
}

#[test]
#[expect(
	clippy::too_many_lines,
	reason = "one HTTPS fixture checks the ordered HEAD and range requests across repeated attempts"
)]
fn https_resume_uses_range_and_changed_etag_aborts() -> Result<()> {
	use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
	let cert = include_bytes!("testdata/localhost.der");
	let key = include_bytes!("testdata/localhost-key.der");
	let config =
		ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
			.with_safe_default_protocol_versions()?
			.with_no_client_auth()
			.with_single_cert(
				vec![cert.to_vec().into()],
				PrivatePkcs8KeyDer::from(key.to_vec()).into(),
			)?;
	let config = Arc::new(config);
	let records = records(620_000);
	let data = gzip(&records)?;
	let tcp = TcpListener::bind(("127.0.0.1", 0))?;
	let url = format!("https://localhost:{}/dump.gz", tcp.local_addr()?.port()).parse()?;
	let server = thread::spawn(move || -> Result<u64> {
		let mut resumed_at = 0;
		for (request_number, expected) in
			["HEAD", "GET", "HEAD", "GET", "HEAD", "GET", "HEAD", "GET"]
				.into_iter()
				.enumerate()
		{
			let (socket, _) = tcp.accept()?;
			socket.set_read_timeout(Some(Duration::from_secs(10)))?;
			socket.set_write_timeout(Some(Duration::from_secs(10)))?;
			let mut tls = BufReader::new(StreamOwned::new(
				ServerConnection::new(Arc::clone(&config))?,
				socket,
			));
			let mut line = String::new();
			tls.read_line(&mut line)?;
			assert!(line.starts_with(expected), "{line}");
			let mut start = 0;
			let mut pinned = false;
			loop {
				line.clear();
				ensure!(
					tls.read_line(&mut line)? != 0,
					"incomplete HTTP fixture request"
				);
				let header = line.trim_end().to_ascii_lowercase();
				if header.is_empty() {
					break;
				}
				pinned |= header == "if-match: \"fixture\"";
				if let Some(range) = header.strip_prefix("range: bytes=") {
					start = range.trim_end_matches('-').parse::<usize>()?;
					resumed_at = start as u64;
				}
			}
			assert!(pinned);
			let stream = tls.get_mut();
			if request_number == 3 {
				write!(
					stream,
					"HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
				)?;
			} else if request_number == 5 {
				assert!(start > 0);
				write!(
					stream,
					"HTTP/1.1 200 OK\r\nETag: \"fixture\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
				)?;
			} else {
				let status = if start == 0 {
					"200 OK"
				} else {
					"206 Partial Content"
				};
				write!(
					stream,
					"HTTP/1.1 {status}\r\nETag: \"fixture\"\r\nLast-Modified: Sat, 01 Jan 2000 00:00:00 GMT\r\nContent-Length: {}\r\nConnection: close\r\n",
					data.len() - start
				)?;
				if start != 0 {
					write!(
						stream,
						"Content-Range: bytes {start}-{}/{}\r\n",
						data.len() - 1,
						data.len()
					)?;
				}
				write!(stream, "\r\n")?;
				if expected == "GET" {
					let end = if start == 0 {
						data.len() * 3 / 5
					} else {
						data.len()
					};
					stream.write_all(&data[start..end])?;
				}
			}
			stream.conn.send_close_notify();
			stream.flush()?;
		}
		Ok(resumed_at)
	});
	let client = Client::builder()
		.no_proxy()
		.timeout(Duration::from_secs(10))
		.add_root_certificate(reqwest::Certificate::from_der(cert)?)
		.build()?;
	let tmp = tempdir()?;
	let input = Input::Https {
		url,
		etag: "\"fixture\"".into(),
	};
	let result = run(
		&input,
		tmp.path(),
		"full",
		policy(Some(2)),
		1,
		&client,
		(0, &|_| Ok(u64::MAX), |_| anyhow::bail!("interrupted")),
	);
	assert!(result.is_err());
	assert_eq!(manifest(tmp.path())?.shards.len(), 1);
	let offset = checkpoint_offset(tmp.path())?;
	assert!(offset > 0);
	let partial = manifest(tmp.path())?;
	let error = run(
		&input,
		tmp.path(),
		"full",
		policy(Some(2)),
		1,
		&client,
		(0, &|_| Ok(u64::MAX), |_| Ok(())),
	)
	.unwrap_err();
	assert!(error.to_string().contains("ETag changed"));
	assert_eq!(manifest(tmp.path())?, partial);
	let error = run(
		&input,
		tmp.path(),
		"full",
		policy(Some(2)),
		1,
		&client,
		(0, &|_| Ok(u64::MAX), |_| Ok(())),
	)
	.unwrap_err();
	assert!(error.to_string().contains("200 OK"));
	assert_eq!(manifest(tmp.path())?, partial);
	let resumed = run(
		&input,
		tmp.path(),
		"full",
		policy(Some(2)),
		1,
		&client,
		(0, &|_| Ok(u64::MAX), |_| Ok(())),
	)?;
	verify_shards(tmp.path(), &resumed, &records)?;
	assert_eq!(server.join().unwrap()?, offset);
	Ok(())
}

#[test]
fn compression_worker_count_preserves_bytes() -> Result<()> {
	let tmp = tempdir()?;
	let source = tmp.path().join("source.gz");
	fs::write(&source, gzip(&records(1_100_000))?)?;
	let input = Input::Local(source);
	let one = tmp.path().join("one");
	let four = tmp.path().join("four");
	let first = split(&input, &one, "1day", policy(None), 1, 0)?;
	let second = split(&input, &four, "1day", policy(None), 4, 0)?;
	assert_eq!(first, second);
	for name in ["manifest.json", "000001.json.zst"] {
		assert_eq!(fs::read(one.join(name))?, fs::read(four.join(name))?);
	}
	Ok(())
}

#[test]
fn validates_framing_without_decoding_payload() -> Result<()> {
	let tmp = tempdir()?;
	let file = tmp.path().join("source.gz");
	let valid_frame = r#"{"id64":42,"payload":unrecognized}"#;
	fs::write(&file, gzip(&[valid_frame.into()])?)?;
	let input = Input::Local(file.clone());
	let out = tmp.path().join("framed");
	let output = split(&input, &out, "full", policy(None), 1, 0)?;
	assert!(output.complete);
	let data = zstd::stream::decode_all(File::open(out.join(&output.shards[0].file))?)?;
	assert_eq!(data, format!("[{valid_frame}]").as_bytes());
	let invalid_frame = r#"{"id64":42,"payload":[}}"#;
	fs::write(file, gzip(&[invalid_frame.into()])?)?;
	let out = tmp.path().join("unframed");
	let error = split(&input, &out, "full", policy(None), 1, 0).unwrap_err();
	assert!(format!("{error:#}").contains("mismatched record delimiter"));
	assert_eq!(manifest(&out)?.shards, [] as [Shard; 0]);
	Ok(())
}

#[test]
fn reserve_cleans_up_unpublished_shard_and_retry_discards_crash_debris() -> Result<()> {
	let tmp = tempdir()?;
	let source = tmp.path().join("source.gz");
	fs::write(&source, gzip(&records(0))?)?;
	let input = Input::Local(source);
	let output = tmp.path().join("queue");
	let client = Client::new();
	let invoke = |available: &dyn Fn(&Path) -> io::Result<u64>| {
		run(
			&input,
			&output,
			"full",
			policy(Some(2)),
			1,
			&client,
			(100, available, |_| Ok(())),
		)
	};
	let error = invoke(&|_| Ok(99)).unwrap_err();
	assert!(error.to_string().contains("before shard"));
	let calls = std::cell::Cell::new(0);
	let error = invoke(&|_| {
		let call = calls.get();
		calls.set(call + 1);
		Ok(if call == 0 { u64::MAX } else { 99 })
	})
	.unwrap_err();
	assert!(format!("{error:#}").contains("while writing shard"));
	assert!(!output.join("shard.part").exists());
	assert_eq!(manifest(&output)?.shards, [] as [Shard; 0]);
	fs::write(output.join("shard.part"), b"unfinished compressed bytes")?;
	let result = invoke(&|_| Ok(u64::MAX))?;
	verify_shards(&output, &result, &records(0))
}

#[test]
fn whole_empty_array_has_null_bounds_and_private_source_path() -> Result<()> {
	let tmp = tempdir()?;
	let source = tmp.path().join("private-name.gz");
	fs::write(&source, gzip(&[])?)?;
	let output = tmp.path().join("queue");
	let result = split(&Input::Local(source), &output, "1day", policy(None), 1, 0)?;
	assert!(result.complete);
	let [shard] = result.shards.as_slice() else {
		anyhow::bail!("expected one shard")
	};
	assert_eq!(
		(
			shard.first_ordinal,
			shard.last_ordinal,
			shard.first_id64,
			shard.last_id64
		),
		(None, None, None, None)
	);
	assert_eq!(
		zstd::stream::decode_all(File::open(output.join(&shard.file))?)?,
		b"[]"
	);
	assert!(!fs::read_to_string(output.join("manifest.json"))?.contains("private-name"));
	Ok(())
}

#[test]
fn process_death_before_publish_resumes_cleanly() -> Result<()> {
	const CHILD: &str = "EDDA_SPLIT_CRASH_FIXTURE";
	fn invoke(root: &Path, available: &dyn Fn(&Path) -> io::Result<u64>) -> Result<Manifest> {
		run(
			&Input::Local(root.join("source.gz")),
			&root.join("queue"),
			"full",
			policy(Some(2)),
			1,
			&Client::new(),
			(0, available, |_| Ok(())),
		)
	}
	if let Some(root) = std::env::var_os(CHILD).map(std::path::PathBuf::from) {
		invoke(&root, &|output| {
			if output.join("shard.part").exists() {
				fs::write(root.join("mid-shard"), b"ready")?;
				loop {
					thread::park();
				}
			}
			Ok(u64::MAX)
		})?;
		anyhow::bail!("crash fixture completed unexpectedly");
	}
	let tmp = tempdir()?;
	let records = records(0);
	fs::write(tmp.path().join("source.gz"), gzip(&records)?)?;
	let mut child = std::process::Command::new(std::env::current_exe()?)
		.args([
			"--exact",
			"split::tests::process_death_before_publish_resumes_cleanly",
		])
		.env(CHILD, tmp.path())
		.spawn()?;
	let deadline = std::time::Instant::now() + Duration::from_secs(15);
	let ready = loop {
		if tmp.path().join("mid-shard").exists() {
			break true;
		}
		if child.try_wait()?.is_some() || std::time::Instant::now() >= deadline {
			break false;
		}
		thread::sleep(Duration::from_millis(20));
	};
	let _ = child.kill();
	child.wait()?;
	ensure!(ready, "crash fixture did not reach its write boundary");
	let output = tmp.path().join("queue");
	assert!(output.join("shard.part").exists());
	assert_eq!(manifest(&output)?.shards, [] as [Shard; 0]);
	let result = invoke(tmp.path(), &|_| Ok(u64::MAX))?;
	assert!(!output.join("shard.part").exists());
	verify_shards(&output, &result, &records)
}

#[test]
fn stop_check_interrupts_between_reads_and_writes_and_resumes() -> Result<()> {
	#[derive(Debug)]
	struct Stop;
	impl std::fmt::Display for Stop {
		fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			f.write_str("stop requested")
		}
	}
	impl std::error::Error for Stop {}

	let tmp = tempdir()?;
	let source = tmp.path().join("source.gz");
	let records = records(620_000);
	fs::write(&source, gzip(&records)?)?;
	let input = Input::Local(source);
	let fresh = split(
		&input,
		&tmp.path().join("fresh"),
		"full",
		policy(Some(2)),
		1,
		0,
	)?;
	let mut interrupted_runs = 0;
	// Sample stop points across startup, source reads, shard writes and commits.
	for stop_at in (0..32).map(|step| 1_u64 << step) {
		let out = tmp.path().join(format!("stop-{stop_at}"));
		let checks = std::cell::Cell::new(0_u64);
		let check = || {
			checks.set(checks.get() + 1);
			if checks.get() == stop_at {
				return Err(io::Error::other(Stop));
			}
			Ok(())
		};
		let result = run_with_check(
			&input,
			&out,
			"full",
			policy(Some(2)),
			1,
			&Client::new(),
			(0, &|_| Ok(u64::MAX), |_| Ok(()), &check),
		);
		let Err(error) = result else {
			break;
		};
		interrupted_runs += 1;
		// The binary maps this marker to exit 130, so it must survive the
		// inflate and zstd wrappers unchanged.
		assert!(
			error
				.chain()
				.filter_map(|cause| cause.downcast_ref::<io::Error>())
				.filter_map(io::Error::get_ref)
				.any(<dyn std::error::Error + Send + Sync>::is::<Stop>),
			"stop {stop_at}: {error:#}"
		);
		assert!(!out.join("shard.part").exists(), "stop {stop_at}");
		if out.join("manifest.json").exists() {
			assert!(!manifest(&out)?.complete, "stop {stop_at}");
		}
		let resumed = split(&input, &out, "full", policy(Some(2)), 1, 0)?;
		assert_eq!(resumed, fresh, "stop {stop_at}");
	}
	assert!(interrupted_runs > 3, "{interrupted_runs} interrupted runs");
	Ok(())
}
