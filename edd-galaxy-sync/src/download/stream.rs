//! Reads a complete Spansh dump straight from its server, without a copy on disk.
//!
//! A task downloads, and a thread decompresses and checks the records. The reader
//! gets them one per line. It sees the end of the input only after the whole dump
//! has been verified, so a dump that breaks off cannot look like a complete one.
use super::{Artifact, check_digest, client, request_range};
use crate::{parser, spansh_chain::newest_observation};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use edd_galaxy_model::spansh;
use flate2::bufread::MultiGzDecoder;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::{
	error::Error,
	io::{self, BufRead, BufReader, Read},
	sync::{Arc, mpsc},
	thread,
};
use tokio::{
	sync::{OwnedSemaphorePermit, Semaphore},
	task::{AbortHandle, JoinSet},
};

/// Compressed bytes that may wait for the parser.
const WAITING: usize = 8 << 20;
/// Bytes of records that the parser hands over at once, if none is larger.
const PART: usize = 1 << 20;

/// What a dump turned out to be, once all of it has been read and verified.
#[derive(Debug)]
pub(crate) struct Receipt {
	pub(crate) systems: u64,
	/// Of the compressed bytes.
	pub(crate) sha256: String,
	/// The newest observation that is not after the dump's publication.
	pub(crate) observed_data_cutoff: Option<DateTime<Utc>>,
}

/// The records of a dump, one per line, as [`edd_galaxy_store::load`] takes them.
///
/// Reading blocks, so it must not happen on a thread that drives the runtime.
/// Inside `spawn_blocking` it also works under `Handle::block_on`. Dropping the
/// stream ends the download and the parser.
pub(crate) struct Stream {
	messages: mpsc::Receiver<Message>,
	lines: Vec<u8>,
	at: usize,
	state: State,
	/// Aborts the download when dropped.
	_download: JoinSet<()>,
	canceller: AbortHandle,
}

enum Message {
	Lines(Vec<u8>),
	End(Result<Receipt>),
}

enum State {
	Reading,
	Verified(Receipt),
	Failed(String),
}

/// Requests a dump, and starts to read it.
///
/// # Errors
/// Returns an error if the artifact is not a valid gzip source, if the record
/// bound is out of range, or if the server does not offer exactly this artifact.
pub(crate) async fn open(a: &Artifact, loopback: bool, max_record_bytes: usize) -> Result<Stream> {
	a.validate(loopback)?;
	ensure!(a.encoding == "gzip", "only a gzip dump can be streamed");
	ensure!(
		(1..=256 * 1024 * 1024).contains(&max_record_bytes),
		"invalid record bound"
	);
	let response = request_range(&client(loopback)?, a, 0).await?;
	Stream::start(a, max_record_bytes, response.bytes_stream())
}

impl Stream {
	fn start<B, E>(
		a: &Artifact,
		max_record_bytes: usize,
		body: impl futures_util::Stream<Item = Result<B, E>> + Send + 'static,
	) -> Result<Self>
	where
		B: Into<Vec<u8>> + Send + 'static,
		E: Into<Box<dyn Error + Send + Sync>> + Send + 'static,
	{
		let (chunk_sender, chunks) = mpsc::channel();
		let (sender, messages) = mpsc::sync_channel(1);
		let mut download = JoinSet::new();
		let canceller = download.spawn(feed(body, chunk_sender));
		let input = Compressed {
			chunks,
			chunk: None,
			at: 0,
			digest: Sha256::new(),
			count: 0,
			size: a.bytes,
		};
		let a = a.clone();
		thread::Builder::new()
			.name("galaxy-stream".into())
			.spawn(move || {
				let end = parse(input, &a, max_record_bytes, &sender);
				// Nobody listens after the stream was dropped.
				sender.send(Message::End(end)).ok();
			})?;
		Ok(Self {
			messages,
			lines: Vec::new(),
			at: 0,
			state: State::Reading,
			_download: download,
			canceller,
		})
	}

	/// Ends the download from another thread, also while a read is waiting for it.
	/// Reading then fails after the few records that had already arrived.
	pub(crate) fn canceller(&self) -> AbortHandle {
		self.canceller.clone()
	}

	/// Tells what was read.
	///
	/// # Errors
	/// Returns an error unless the reader reached the end of a verified dump.
	pub(crate) fn finish(self) -> Result<Receipt> {
		match self.state {
			State::Verified(receipt) => Ok(receipt),
			State::Failed(error) => bail!(error),
			State::Reading => bail!("the dump was not read to its end"),
		}
	}
}

impl BufRead for Stream {
	fn fill_buf(&mut self) -> io::Result<&[u8]> {
		while self.at == self.lines.len() {
			match &self.state {
				State::Reading => {}
				State::Verified(_) => return Ok(&[]),
				State::Failed(error) => return Err(io::Error::other(error.clone())),
			}
			match self.messages.recv() {
				Ok(Message::Lines(lines)) => {
					self.lines = lines;
					self.at = 0;
				}
				Ok(Message::End(Ok(receipt))) => self.state = State::Verified(receipt),
				Ok(Message::End(Err(error))) => {
					self.state = State::Failed(format!("{error:#}"));
					return Err(io::Error::other(error));
				}
				Err(mpsc::RecvError) => {
					self.state = State::Failed("the parser of the dump stopped".into());
				}
			}
		}
		Ok(&self.lines[self.at..])
	}

	fn consume(&mut self, count: usize) {
		self.at += count;
	}
}

impl Read for Stream {
	fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
		read_buffered(self, buffer)
	}
}

fn read_buffered(input: &mut impl BufRead, buffer: &mut [u8]) -> io::Result<usize> {
	let count = input.fill_buf()?.read(buffer)?;
	input.consume(count);
	Ok(count)
}

struct Chunk {
	bytes: Vec<u8>,
	/// Makes room for others when dropped.
	_room: OwnedSemaphorePermit,
}

/// Passes on the body until it ends or nobody reads it any more. The channel has
/// no bound of its own, because waiting for one would block the runtime.
async fn feed<B, E>(
	body: impl futures_util::Stream<Item = Result<B, E>>,
	chunks: mpsc::Sender<io::Result<Chunk>>,
) where
	B: Into<Vec<u8>>,
	E: Into<Box<dyn Error + Send + Sync>>,
{
	let room = Arc::new(Semaphore::new(WAITING));
	let mut body = std::pin::pin!(body);
	while let Some(next) = body.next().await {
		let chunk = match next {
			Ok(bytes) => {
				let bytes = bytes.into();
				let size = u32::try_from(bytes.len().min(WAITING)).unwrap_or(u32::MAX);
				let Ok(room) = Arc::clone(&room).acquire_many_owned(size).await else {
					return;
				};
				Ok(Chunk { bytes, _room: room })
			}
			Err(error) => Err(io::Error::other(error)),
		};
		let failed = chunk.is_err();
		if chunks.send(chunk).is_err() || failed {
			return;
		}
	}
}

/// The downloaded bytes. They end only where the artifact does.
struct Compressed {
	chunks: mpsc::Receiver<io::Result<Chunk>>,
	chunk: Option<Chunk>,
	at: usize,
	digest: Sha256,
	count: u64,
	size: u64,
}

impl BufRead for Compressed {
	fn fill_buf(&mut self) -> io::Result<&[u8]> {
		while self
			.chunk
			.as_ref()
			.is_none_or(|chunk| self.at == chunk.bytes.len())
		{
			// The download may be waiting for this room.
			self.chunk = None;
			let Ok(next) = self.chunks.recv() else {
				if self.count == self.size {
					return Ok(&[]);
				}
				return Err(io::Error::new(
					io::ErrorKind::UnexpectedEof,
					format!(
						"the download ended after {} of {} bytes",
						self.count, self.size
					),
				));
			};
			let chunk = next?;
			self.count += chunk.bytes.len() as u64;
			if self.count > self.size {
				return Err(io::Error::other("response exceeds pinned size"));
			}
			self.digest.update(&chunk.bytes);
			self.chunk = Some(chunk);
			self.at = 0;
		}
		Ok(self
			.chunk
			.as_ref()
			.map_or(&[], |chunk| &chunk.bytes[self.at..]))
	}

	fn consume(&mut self, count: usize) {
		self.at += count;
	}
}

impl Read for Compressed {
	fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
		read_buffered(self, buffer)
	}
}

/// Sends the records of a dump, and verifies all of it.
fn parse(
	input: Compressed,
	a: &Artifact,
	max_record_bytes: usize,
	sender: &mpsc::SyncSender<Message>,
) -> Result<Receipt> {
	let mut input = BufReader::with_capacity(1 << 20, MultiGzDecoder::new(input));
	let mut observed_data_cutoff = None;
	let mut lines = Vec::new();
	let send = |lines| {
		sender
			.send(Message::Lines(lines))
			.ok()
			.context("the reader of the dump stopped")
	};
	let systems = parser::scan_array_from(&mut input, max_record_bytes, 0, |n, value, raw| {
		observed_data_cutoff =
			observed_data_cutoff.max(newest_observation(&value, Some(a.coverage_end)));
		drop(value);
		check_loadable(raw).with_context(|| format!("record {n} cannot be loaded"))?;
		let start = lines.len();
		lines.extend_from_slice(raw);
		// JSON has line breaks only between tokens, where a space means the same.
		for byte in &mut lines[start..] {
			if *byte == b'\n' {
				*byte = b' ';
			}
		}
		lines.push(b'\n');
		if lines.len() >= PART {
			send(std::mem::take(&mut lines))?;
		}
		Ok(())
	})
	.context("failed to read the dump")?;
	// The decoder has checked its checksums. Nothing may follow what it read.
	let mut input = input.into_inner().into_inner();
	ensure!(
		input.fill_buf()?.is_empty(),
		"data after the end of the dump"
	);
	let sha256 = format!("{:x}", input.digest.finalize());
	check_digest(a, &sha256)?;
	send(lines)?;
	Ok(Receipt {
		systems,
		sha256,
		observed_data_cutoff,
	})
}

/// Fails for a record that a load would leave out.
fn check_loadable(record: &[u8]) -> Result<()> {
	let report = spansh::read(record)?;
	ensure!(
		report.position.is_some(),
		"system {} has no position",
		report.address
	);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use flate2::{Compression, write::GzEncoder};
	use std::{
		io::Write,
		sync::atomic::{AtomicUsize, Ordering},
		time::Duration,
	};

	const BOUND: usize = 4096;
	/// No test needs this long, unless something waits forever.
	const LIMIT: Duration = Duration::from_secs(60);

	type Body = Vec<io::Result<Vec<u8>>>;

	fn gzip(text: &[u8]) -> Vec<u8> {
		let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
		encoder.write_all(text).unwrap();
		encoder.finish().unwrap()
	}

	fn artifact(bytes: usize) -> Artifact {
		Artifact {
			url: "https://example.invalid/galaxy.json.gz".into(),
			bytes: bytes as u64,
			sha256: None,
			etag: "\"v1\"".into(),
			encoding: "gzip".into(),
			kind: "full".into(),
			coverage_start: DateTime::UNIX_EPOCH,
			coverage_end: "2026-12-12T04:00:00Z".parse().unwrap(),
		}
	}

	fn system(address: u64, date: &str) -> String {
		format!(
			r#"{{"id64":{address},"name":"Test {address}","coords":{{"x":1.5,"y":0,"z":-2}},"date":"{date}"}}"#
		)
	}

	fn body(dump: &[u8], size: usize) -> Body {
		dump.chunks(size).map(|chunk| Ok(chunk.to_vec())).collect()
	}

	/// Reads as the bootstrap does: in a blocking task, and in it under `block_on`.
	async fn read_all(mut stream: Stream) -> (Vec<u8>, io::Result<usize>, Result<Receipt>) {
		let handle = tokio::runtime::Handle::current();
		let task = tokio::task::spawn_blocking(move || {
			handle.block_on(async move {
				let mut text = Vec::new();
				let read = stream.read_to_end(&mut text);
				(text, read, stream.finish())
			})
		});
		tokio::time::timeout(LIMIT, task).await.unwrap().unwrap()
	}

	async fn read(a: &Artifact, body: Body) -> (Vec<u8>, io::Result<usize>, Result<Receipt>) {
		let body = futures_util::stream::iter(body);
		read_all(Stream::start(a, BOUND, body).unwrap()).await
	}

	/// The error of a dump that must not be accepted.
	async fn refusal(a: &Artifact, body: Body) -> String {
		let (_, read, receipt) = read(a, body).await;
		let error = format!("{:#}", anyhow::Error::from(read.unwrap_err()));
		assert_eq!(format!("{:#}", receipt.unwrap_err()), error);
		error
	}

	async fn refused_text(text: &str) -> String {
		let dump = gzip(text.as_bytes());
		refusal(&artifact(dump.len()), body(&dump, 100)).await
	}

	#[tokio::test]
	async fn records_arrive_unchanged_one_per_line() {
		let spread = "{\"date\":\"2026-12-11 21:00:00+00:00\",\r\n\t\"id64\": 2,\n\"coords\":{\"x\":1e0,\"y\":2.50,\"z\":3},\"name\":\"a \\n ] } , \\\" é\"}";
		let records = [
			system(1, "2026-12-10 01:02:03+00:00"),
			spread.into(),
			// A wrong clock, which says nothing about how far the dump goes.
			system(3, "2198-01-01T00:00:00Z"),
		];
		let text = format!(" [\n{} ]\n", records.join(" ,\n"));
		let (first, second) = text.as_bytes().split_at(60);
		let whole = gzip(text.as_bytes());
		let members = [gzip(first), gzip(second)].concat();
		let expected: String = records
			.iter()
			.map(|record| record.replace('\n', " ") + "\n")
			.collect();
		for dump in [whole, members] {
			let mut a = artifact(dump.len());
			let digest = format!("{:x}", Sha256::digest(&dump));
			a.sha256 = Some(digest.to_uppercase());
			for size in [1, 7, dump.len()] {
				let mut body = body(&dump, size);
				body.insert(1, Ok(Vec::new()));
				let (text, read, receipt) = read(&a, body).await;
				assert_eq!(read.unwrap(), expected.len());
				assert_eq!(String::from_utf8(text).unwrap(), expected);
				let receipt = receipt.unwrap();
				assert_eq!(receipt.systems, 3);
				assert_eq!(receipt.sha256, digest);
				assert_eq!(
					receipt.observed_data_cutoff,
					Some("2026-12-11T21:00:00Z".parse().unwrap())
				);
			}
		}
	}

	#[tokio::test]
	async fn many_records_keep_their_order() {
		let records: Vec<_> = (1..=40_000)
			.map(|address| system(address, "2026-12-10T00:00:00Z"))
			.collect();
		let dump = gzip(format!("[{}]", records.join(",\n")).as_bytes());
		let (text, read, receipt) = read(&artifact(dump.len()), body(&dump, 9000)).await;
		read.unwrap();
		assert!(text.len() > 2 * PART);
		assert!(text == (records.join("\n") + "\n").into_bytes());
		assert_eq!(receipt.unwrap().systems, 40_000);
	}

	#[tokio::test]
	async fn an_empty_dump_has_no_systems() {
		let dump = gzip(b"[]");
		let (text, read, receipt) = read(&artifact(dump.len()), body(&dump, 100)).await;
		assert_eq!((text.len(), read.unwrap()), (0, 0));
		let receipt = receipt.unwrap();
		assert_eq!((receipt.systems, receipt.observed_data_cutoff), (0, None));
	}

	#[tokio::test]
	async fn a_truncated_or_damaged_download_never_ends_cleanly() {
		let text = format!("[{}]", system(1, "2026-12-10T00:00:00Z"));
		let dump = gzip(text.as_bytes());
		for length in 0..dump.len() {
			let short = &dump[..length];
			let error = refusal(&artifact(dump.len()), body(short, 50)).await;
			assert!(
				error.contains(&format!("after {length} of {} bytes", dump.len())),
				"{length}: {error}"
			);
			// The server itself may have a file that breaks off.
			if length > 0 {
				refusal(&artifact(length), body(short, 50)).await;
			}
		}
		// The trailer has the checksum and the length.
		for at in dump.len() - 8..dump.len() {
			let mut damaged = dump.clone();
			damaged[at] ^= 1;
			refusal(&artifact(dump.len()), body(&damaged, 50)).await;
		}
	}

	#[tokio::test]
	async fn a_dump_must_have_its_pinned_size_and_hash() {
		let dump = gzip(format!("[{}]", system(1, "2026-12-10T00:00:00Z")).as_bytes());
		let mut a = artifact(dump.len());
		let mut longer = body(&dump, 50);
		longer.push(Ok(vec![0]));
		let error = refusal(&a, longer).await;
		assert!(error.contains("exceeds pinned size"), "{error}");

		let trailing = [dump.as_slice(), b"trailing data"].concat();
		refusal(&artifact(trailing.len()), body(&trailing, 50)).await;

		a.sha256 = Some("0".repeat(64));
		let error = refusal(&a, body(&dump, 50)).await;
		assert!(error.contains("SHA256 mismatch"), "{error}");
	}

	#[tokio::test]
	async fn a_failed_download_says_why() {
		let dump = gzip(b"[]");
		let mut body = body(&dump, 5);
		body.truncate(2);
		body.push(Err(io::Error::other("connection reset")));
		let error = refusal(&artifact(dump.len()), body).await;
		assert!(error.contains("connection reset"), "{error}");
	}

	#[tokio::test]
	async fn only_one_array_of_objects_is_accepted() {
		let good = system(1, "2026-12-10T00:00:00Z");
		for text in [
			String::new(),
			good.clone(),
			format!("[{good}"),
			format!("[{good},"),
			format!("[{good},]"),
			format!("[{good}{good}]"),
			format!("[{good}\n{good}]"),
			format!("[{good}]]"),
			format!("[{good}][]"),
			format!("[{good},[{good}]]"),
			format!("[{good},null]"),
			format!("[{good},{{]}}]"),
			format!("[{good},{{\"id64\":2,\"name\":\"a\nb\"}}]"),
			format!("{{\"systems\":[{good}]}}"),
		] {
			refused_text(&text).await;
		}
	}

	#[tokio::test]
	async fn a_record_that_a_load_would_leave_out_ends_the_stream() {
		let good = system(1, "2026-12-10T00:00:00Z");
		for (bad, reason) in [
			(
				r#"{"id64":2,"date":"2026-12-10T00:00:00Z"}"#,
				"has no position",
			),
			(
				r#"{"id64":2,"date":"2026-12-10T00:00:00Z","coords":{"x":1,"y":2}}"#,
				"has no position",
			),
			(r#"{"id64":2,"coords":{"x":1,"y":2,"z":3}}"#, "has no date"),
			(
				r#"{"date":"2026-12-10T00:00:00Z","coords":{"x":1,"y":2,"z":3}}"#,
				"has no address",
			),
			(
				r#"{"id64":2,"date":"yesterday","coords":{"x":1,"y":2,"z":3}}"#,
				"invalid time",
			),
			(r#"{"id64":2,"id\u00364":3}"#, "DuplicateObjectKey"),
		] {
			let error = refused_text(&format!("[{good},{bad},{good}]")).await;
			assert!(error.contains(reason), "{error}");
			if reason != "DuplicateObjectKey" {
				assert!(error.contains("record 2 cannot be loaded"), "{error}");
			}
		}
	}

	#[tokio::test]
	async fn a_record_may_be_as_large_as_the_bound() {
		let date = "2026-12-10T00:00:00Z";
		let padding = BOUND - system(1, date).len();
		for (extra, accepted) in [(0, true), (1, false)] {
			let record =
				system(1, date).replacen('{', &format!("{{{}", " ".repeat(padding + extra)), 1);
			assert_eq!(record.len(), BOUND + extra);
			let dump = gzip(format!("[{record}]").as_bytes());
			let (_, read, receipt) = read(&artifact(dump.len()), body(&dump, 100)).await;
			assert_eq!((read.is_ok(), receipt.is_ok()), (accepted, accepted));
			if let Err(error) = receipt {
				assert!(format!("{error:#}").contains("byte bound"), "{error:#}");
			}
		}
	}

	#[tokio::test]
	async fn finish_needs_the_end_of_the_input() {
		let dump = gzip(format!("[{}]", system(1, "2026-12-10T00:00:00Z")).as_bytes());
		let a = artifact(dump.len());
		let start =
			|| Stream::start(&a, BOUND, futures_util::stream::iter(body(&dump, 50))).unwrap();
		assert!(start().finish().is_err());
		let mut stream = start();
		let task = tokio::task::spawn_blocking(move || {
			stream.read_until(b'\n', &mut Vec::new()).unwrap();
			stream.finish()
		});
		let error = task.await.unwrap().unwrap_err();
		assert!(error.to_string().contains("not read to its end"));
	}

	/// A body that never ends, and tells when it is dropped.
	fn stalled(
		start: Vec<u8>,
	) -> (
		impl futures_util::Stream<Item = io::Result<Vec<u8>>>,
		tokio::sync::oneshot::Receiver<()>,
	) {
		let (alive, dropped) = tokio::sync::oneshot::channel::<()>();
		let body = futures_util::stream::iter([Ok(start)])
			.chain(futures_util::stream::pending())
			.map(move |chunk| {
				let _ = &alive;
				chunk
			});
		(body, dropped)
	}

	#[tokio::test]
	async fn cancelling_ends_a_read_that_waits_for_the_server() {
		let dump = gzip(format!("[{}]", system(1, "2026-12-10T00:00:00Z")).as_bytes());
		let (body, dropped) = stalled(dump[..20].to_vec());
		let stream = Stream::start(&artifact(dump.len()), BOUND, body).unwrap();
		let canceller = stream.canceller();
		let reading = tokio::spawn(read_all(stream));
		tokio::time::sleep(Duration::from_millis(50)).await;
		assert!(!reading.is_finished());
		canceller.abort();
		let (_, read, receipt) = reading.await.unwrap();
		assert!(read.is_err() && receipt.is_err());
		assert!(tokio::time::timeout(LIMIT, dropped).await.unwrap().is_err());
	}

	#[tokio::test]
	async fn dropping_the_stream_ends_the_download() {
		let (body, dropped) = stalled(gzip(b"["));
		drop(Stream::start(&artifact(1000), BOUND, body).unwrap());
		assert!(tokio::time::timeout(LIMIT, dropped).await.unwrap().is_err());
	}

	#[tokio::test]
	async fn the_download_waits_for_a_slow_reader() {
		const RECORD: usize = 1 << 20;
		const RECORDS: usize = 32;
		let record = system(1, "2026-12-10T00:00:00Z").replacen(
			'{',
			&format!("{{{}", " ".repeat(RECORD)),
			1,
		);
		let mut encoder = GzEncoder::new(Vec::new(), Compression::none());
		encoder
			.write_all(format!("[{}]", vec![record; RECORDS].join(",")).as_bytes())
			.unwrap();
		let dump = encoder.finish().unwrap();
		let a = artifact(dump.len());
		let received = Arc::new(AtomicUsize::new(0));
		let counter = Arc::clone(&received);
		let body = futures_util::stream::iter(body(&dump, 64 << 10)).inspect(move |chunk| {
			counter.fetch_add(chunk.as_ref().map_or(0, Vec::len), Ordering::Relaxed);
		});
		let stream = Stream::start(&a, 2 * RECORD, body).unwrap();
		tokio::time::sleep(Duration::from_millis(500)).await;
		// Some records are in the parser and in the channel behind it.
		let ahead = received.load(Ordering::Relaxed);
		assert!(ahead < WAITING + 6 * RECORD, "{ahead}");
		let (text, read, receipt) = read_all(stream).await;
		read.unwrap();
		assert!(text.len() > RECORDS * RECORD);
		assert_eq!(receipt.unwrap().systems, RECORDS as u64);
		assert_eq!(received.load(Ordering::Relaxed), dump.len());
	}

	#[tokio::test]
	async fn an_unsuitable_source_is_refused_before_any_request() {
		// Nothing listens there, so a request would fail with another error.
		let valid = Artifact {
			url: "http://127.0.0.1:1/galaxy.json.gz".into(),
			..artifact(100)
		};
		let refused = async |a: &Artifact, loopback, bound, reason: &str| {
			let error = open(a, loopback, bound).await.err().unwrap().to_string();
			assert!(error.contains(reason), "{error}");
		};
		for etag in ["", "v1", "W/\"v1\"", "\"v1"] {
			let a = Artifact {
				etag: etag.into(),
				..valid.clone()
			};
			refused(&a, true, BOUND, "strong ETag required").await;
		}
		for encoding in ["raw", "bzip2"] {
			let a = Artifact {
				encoding: encoding.into(),
				..valid.clone()
			};
			refused(&a, true, BOUND, "only a gzip dump").await;
		}
		refused(&valid, false, BOUND, "HTTPS required").await;
		for bound in [0, (256 << 20) + 1] {
			refused(&valid, true, bound, "invalid record bound").await;
		}
	}
}
