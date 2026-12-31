//! Reads a complete Spansh dump straight from its server, without a copy on disk.
//!
//! A task downloads, and a thread decompresses and checks the records. The reader
//! gets them one per line. It sees the end of the input only after the whole dump
//! has been verified, so a dump that breaks off cannot look like a complete one.
//!
//! A connection that breaks off is replaced by one that continues at the next byte.
//! The parser does not notice, and what it verifies is still the whole dump.
use super::{Artifact, Unavailable, check_digest, client, request_range};
use crate::{encoding::Encoding, parser, spansh_chain::newest_observation};
use anyhow::{Context, Result, anyhow, bail, ensure};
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
	time::Duration,
};
use tokio::{
	sync::{OwnedSemaphorePermit, Semaphore},
	task::{AbortHandle, JoinSet},
};

/// Compressed bytes that may wait for the parser.
const WAITING: usize = 8 << 20;
/// Bytes of records that the parser hands over at once, if none is larger.
const PART: usize = 1 << 20;
/// Reconnects in a row before a download is given up, which takes about ten
/// minutes if each of them fails at once.
const RECONNECTS: u32 = 16;
/// Compressed bytes after which an earlier interruption no longer counts. A server
/// that sends a little each time must not keep a download alive forever.
const PROGRESS: u64 = 1 << 20;
/// The longest wait that is chosen here, and the longest that a server may ask for.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const LONGEST_REQUESTED_WAIT: Duration = Duration::from_secs(300);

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

/// Requests a dump, and starts to read it. The first request is not repeated, but
/// a download that has started reconnects after a temporary failure.
///
/// # Errors
/// Returns an error if the artifact is not a valid gzip source, if the record bound is out
/// of range, if the first request fails, or if the server does not offer exactly this
/// artifact.
pub(crate) async fn open(a: &Artifact, loopback: bool, max_record_bytes: usize) -> Result<Stream> {
	a.validate(loopback)?;
	ensure!(
		a.encoding == Encoding::Gzip,
		"only a gzip dump can be streamed"
	);
	parser::check_record_bound(max_record_bytes)?;
	let client = client(loopback)?;
	let body = request_range(&client, a, 0).await?.bytes_stream();
	let source = a.clone();
	Stream::resumable(a, max_record_bytes, body, move |offset| {
		let (client, a) = (client.clone(), source.clone());
		async move { Ok(request_range(&client, &a, offset).await?.bytes_stream()) }
	})
}

impl Stream {
	/// Reads a body that cannot be requested again.
	#[cfg(test)]
	fn start<B, E>(
		a: &Artifact,
		max_record_bytes: usize,
		body: impl futures_util::Stream<Item = Result<B, E>> + Send + 'static,
	) -> Result<Self>
	where
		B: Into<Vec<u8>> + Send + 'static,
		E: Into<Box<dyn Error + Send + Sync>> + Send + 'static,
	{
		Self::resumable(a, max_record_bytes, body, |_| {
			std::future::ready(Err(anyhow!("there is only one body")))
		})
	}

	/// Reads `body`, and after an interruption the body that `resume` returns for
	/// the offset of the next byte.
	fn resumable<B, E, S, F>(
		a: &Artifact,
		max_record_bytes: usize,
		body: S,
		resume: impl FnMut(u64) -> F + Send + 'static,
	) -> Result<Self>
	where
		B: Into<Vec<u8>> + Send + 'static,
		E: Into<Box<dyn Error + Send + Sync>> + Send + 'static,
		S: futures_util::Stream<Item = Result<B, E>> + Send + 'static,
		F: Future<Output = Result<S>> + Send + 'static,
	{
		let (chunk_sender, chunks) = mpsc::channel();
		let (sender, messages) = mpsc::sync_channel(1);
		let mut download = JoinSet::new();
		let canceller = download.spawn(feed(a.bytes, body, resume, chunk_sender));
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
				let _ = sender.send(Message::End(end));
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

	fn consume(&mut self, amount: usize) {
		self.at += amount;
	}
}

impl Read for Stream {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		read_buffered(self, buf)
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

/// Passes on the `size` bytes of the artifact until nobody reads them any more. The
/// channel has no bound of its own, because waiting for one would block the runtime.
async fn feed<B, E, S, F>(
	size: u64,
	mut body: S,
	mut resume: impl FnMut(u64) -> F,
	chunks: mpsc::Sender<io::Result<Chunk>>,
) where
	B: Into<Vec<u8>>,
	E: Into<Box<dyn Error + Send + Sync>>,
	S: futures_util::Stream<Item = Result<B, E>>,
	F: Future<Output = Result<S>>,
{
	let room = Arc::new(Semaphore::new(WAITING));
	let mut received = 0;
	let mut reconnects = Reconnects::default();
	loop {
		let interruption = {
			// This block drops the broken connection before the next one is made.
			let mut body = std::pin::pin!(body);
			loop {
				match body.next().await {
					Some(Ok(bytes)) => {
						let bytes = bytes.into();
						let count = bytes.len();
						let weight = u32::try_from(count.min(WAITING)).unwrap_or(u32::MAX);
						let Ok(room) = Arc::clone(&room).acquire_many_owned(weight).await else {
							return;
						};
						if chunks.send(Ok(Chunk { bytes, _room: room })).is_err() {
							return;
						}
						received += count as u64;
					}
					// Nothing is missing, whatever happened to the connection.
					_ if received >= size => return,
					Some(Err(error)) => break io::Error::other(error).into(),
					None => break anyhow!("the server closed the connection"),
				}
			}
		};
		body = match reconnects
			.next(&interruption, received, size, &mut resume)
			.await
		{
			Ok(body) => body,
			Err(error) => {
				let _ = chunks.send(Err(io::Error::other(error)));
				return;
			}
		};
	}
}

/// Limits how often and how fast a download reconnects.
#[derive(Default)]
struct Reconnects {
	/// Since the download was at `since`.
	count: u32,
	since: u64,
}

impl Reconnects {
	/// Asks for the rest of the artifact until the server sends it, refuses it for
	/// good, or was asked too often.
	async fn next<S, F: Future<Output = Result<S>>>(
		&mut self,
		interruption: &anyhow::Error,
		received: u64,
		size: u64,
		resume: &mut impl FnMut(u64) -> F,
	) -> Result<S> {
		if received - self.since >= PROGRESS {
			*self = Self {
				count: 0,
				since: received,
			};
		}
		eprintln!(
			"warning: the download was interrupted after {received} of {size} bytes; trying to resume it: {interruption:#}"
		);
		let mut reason = anyhow!("too many interruptions");
		while self.count < RECONNECTS {
			let wait = wait(self.count, &reason);
			self.count += 1;
			tokio::time::sleep(wait).await;
			match resume(received).await {
				Ok(body) => {
					eprintln!("Download resumed at byte {received}");
					return Ok(body);
				}
				Err(error) => {
					let again = is_temporary(&error);
					reason = error;
					if !again {
						break;
					}
				}
			}
		}
		Err(reason.context(format!(
			"{interruption:#}; cannot resume the download after {received} of {size} bytes"
		)))
	}
}

/// How long to wait before the next request, after `count` others and the last error.
fn wait(count: u32, error: &anyhow::Error) -> Duration {
	let chosen = match count {
		// Most often only the connection was lost, for example while the reader was busy.
		0 => Duration::ZERO,
		_ => Duration::from_secs(1 << (count - 1).min(6)).min(LONGEST_WAIT),
	};
	let requested = error
		.downcast_ref::<Unavailable>()
		.and_then(|error| error.retry_after)
		.unwrap_or_default();
	chosen.max(requested.min(LONGEST_REQUESTED_WAIT))
}

/// Tells failures of the connection or the server from answers that refuse the
/// artifact, which would be the same next time.
fn is_temporary(error: &anyhow::Error) -> bool {
	error.is::<Unavailable>()
		|| error
			.downcast_ref::<reqwest::Error>()
			.is_some_and(|error| !error.is_builder())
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

	fn consume(&mut self, amount: usize) {
		self.at += amount;
	}
}

impl Read for Compressed {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		read_buffered(self, buf)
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
	use crate::artifact_kind::ArtifactKind;
	use flate2::{Compression, write::GzEncoder};
	use reqwest::{
		StatusCode,
		header::{HeaderMap, HeaderName},
	};
	use std::{
		io::Write,
		net::TcpListener,
		sync::{
			Mutex,
			atomic::{AtomicUsize, Ordering},
		},
	};
	use tokio::time::Instant;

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
			encoding: Encoding::Gzip,
			kind: ArtifactKind::Full,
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
		start().finish().unwrap_err();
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
		for encoding in [Encoding::Raw, Encoding::Bzip2] {
			let a = Artifact {
				encoding,
				..valid.clone()
			};
			refused(&a, true, BOUND, "only a gzip dump").await;
		}
		refused(&valid, false, BOUND, "HTTPS required").await;
		for bound in [0, (256 << 20) + 1] {
			refused(&valid, true, bound, "invalid record bound").await;
		}
	}

	fn unavailable(retry_after: Option<u64>) -> anyhow::Error {
		Unavailable {
			status: StatusCode::SERVICE_UNAVAILABLE,
			retry_after: retry_after.map(Duration::from_secs),
		}
		.into()
	}

	fn chunks(body: Body) -> futures_util::stream::Iter<std::vec::IntoIter<io::Result<Vec<u8>>>> {
		futures_util::stream::iter(body)
	}

	/// What [`feed`] passes on, without a parser, so that a paused clock can be used.
	async fn fed<F: Future<Output = Result<Body>>>(
		size: usize,
		body: Body,
		mut resume: impl FnMut(u64) -> F,
	) -> (Vec<u8>, Option<String>) {
		let (sender, receiver) = mpsc::channel();
		let resume = |offset| {
			let body = resume(offset);
			async move { Ok(chunks(body.await?)) }
		};
		feed(size as u64, chunks(body), resume, sender).await;
		let (mut bytes, mut failure) = (Vec::new(), None);
		for chunk in receiver {
			assert!(failure.is_none(), "nothing may follow a failure");
			match chunk {
				Ok(chunk) => bytes.extend(chunk.bytes),
				Err(error) => failure = Some(format!("{:#}", anyhow::Error::from(error))),
			}
		}
		(bytes, failure)
	}

	#[tokio::test]
	async fn an_interrupted_download_continues_at_the_next_byte() {
		let records = [1, 2, 3].map(|address| system(address, "2026-12-10T00:00:00Z"));
		let text = format!("[{}]", records.join(","));
		let (first, second) = text.as_bytes().split_at(70);
		let dump = [gzip(first), gzip(second)].concat();
		let digest = format!("{:x}", Sha256::digest(&dump));
		let mut a = artifact(dump.len());
		a.sha256 = Some(digest.clone());
		for cut in 0..dump.len() {
			// The connection may end with an error, or as if the body were complete.
			for broken in [true, false] {
				let offsets = Arc::new(Mutex::new(Vec::new()));
				let asked = Arc::clone(&offsets);
				let whole = dump.clone();
				let resume = move |offset: u64| {
					asked.lock().unwrap().push(offset);
					let from = usize::try_from(offset).unwrap();
					std::future::ready(Ok(chunks(body(&whole[from..], 11))))
				};
				let mut start = body(&dump[..cut], 7);
				if broken {
					start.push(Err(io::Error::other("connection reset")));
				}
				let stream = Stream::resumable(&a, BOUND, chunks(start), resume).unwrap();
				let (text, read, receipt) = read_all(stream).await;
				read.unwrap();
				assert_eq!(String::from_utf8(text).unwrap(), records.join("\n") + "\n");
				let receipt = receipt.unwrap();
				assert_eq!((receipt.systems, &receipt.sha256), (3, &digest));
				assert_eq!(*offsets.lock().unwrap(), [cut as u64]);
			}
		}
	}

	#[tokio::test]
	async fn wrong_bytes_after_a_reconnect_are_refused() {
		let dump = gzip(format!("[{}]", system(1, "2026-12-10T00:00:00Z")).as_bytes());
		let a = artifact(dump.len());
		let start = chunks(body(&dump[..30], 7));
		let resume = move |_| std::future::ready(Ok(chunks(body(&dump[29..], 7))));
		let stream = Stream::resumable(&a, BOUND, start, resume).unwrap();
		let (_, read, receipt) = read_all(stream).await;
		assert!(read.is_err() && receipt.is_err());
	}

	#[tokio::test(start_paused = true)]
	async fn temporary_failures_are_retried_with_growing_waits() {
		let begin = Instant::now();
		let mut waits = Vec::new();
		let (bytes, failure) = fed(6, vec![Ok(b"abc".to_vec())], |offset| {
			assert_eq!(offset, 3);
			waits.push(begin.elapsed().as_secs());
			std::future::ready(match waits.len() {
				// The server asks for more, for less, and for too much.
				2 => Err(unavailable(Some(30))),
				3 => Err(unavailable(Some(1))),
				4 => Err(unavailable(Some(86_400))),
				5 => Ok(vec![Ok(b"def".to_vec())]),
				_ => Err(unavailable(None)),
			})
		})
		.await;
		assert_eq!((bytes.as_slice(), failure), (b"abcdef".as_slice(), None));
		assert_eq!(waits, [0, 1, 31, 35, 335]);
	}

	#[tokio::test(start_paused = true)]
	async fn reconnects_are_limited() {
		let begin = Instant::now();
		let mut count = 0;
		let (bytes, failure) = fed(6, vec![Ok(b"abc".to_vec())], |_| {
			count += 1;
			std::future::ready(Err(unavailable(None)))
		})
		.await;
		let failure = failure.unwrap();
		assert_eq!((bytes.as_slice(), count), (b"abc".as_slice(), RECONNECTS));
		assert_eq!(begin.elapsed().as_secs(), 63 + 9 * 60);
		for part in [
			"the server closed the connection",
			"after 3 of 6 bytes",
			"503",
		] {
			assert!(failure.contains(part), "{failure}");
		}
	}

	#[tokio::test(start_paused = true)]
	async fn only_real_progress_allows_more_reconnects() {
		// Each connection gives one byte and breaks off.
		let mut offsets = Vec::new();
		let (bytes, failure) = fed(1000, Vec::new(), |offset| {
			offsets.push(offset);
			std::future::ready(Ok(vec![Ok(vec![u8::try_from(offset).unwrap()])]))
		})
		.await;
		assert!(offsets.iter().copied().eq(0..u64::from(RECONNECTS)));
		assert!(bytes.into_iter().map(u64::from).eq(offsets));
		assert!(failure.unwrap().contains("too many interruptions"));

		let part = usize::try_from(PROGRESS).unwrap();
		let parts = 3 * RECONNECTS as usize;
		let begin = Instant::now();
		// No more than this may wait for a reader, and nobody reads before the end.
		assert!(WAITING / part < parts);
		let (sender, receiver) = mpsc::channel();
		let reader = thread::spawn(move || {
			receiver
				.into_iter()
				.map(|chunk: io::Result<Chunk>| chunk.unwrap().bytes.len())
				.sum::<usize>()
		});
		let body = move || chunks(vec![Ok(vec![0; part])]);
		feed(
			(parts * part) as u64,
			body(),
			|_| std::future::ready(Ok(body())),
			sender,
		)
		.await;
		assert_eq!(reader.join().unwrap(), parts * part);
		assert_eq!(begin.elapsed(), Duration::ZERO);
	}

	#[tokio::test]
	async fn a_refusal_is_final() {
		let mut count = 0;
		let start = vec![
			Ok(b"abc".to_vec()),
			Err(io::Error::other("connection reset")),
		];
		let (bytes, failure) = fed(6, start, |_| {
			count += 1;
			std::future::ready(Err(anyhow!("validator changed")))
		})
		.await;
		let failure = failure.unwrap();
		assert_eq!((bytes.as_slice(), count), (b"abc".as_slice(), 1));
		for part in [
			"connection reset",
			"after 3 of 6 bytes",
			"validator changed",
		] {
			assert!(failure.contains(part), "{failure}");
		}
	}

	#[tokio::test]
	async fn an_error_after_the_last_byte_needs_no_reconnect() {
		let start = vec![
			Ok(b"abcdef".to_vec()),
			Err(io::Error::other("connection reset")),
		];
		let (bytes, failure) = fed(6, start, |_| {
			std::future::ready(Err(anyhow!("nothing is missing")))
		})
		.await;
		assert_eq!((bytes.as_slice(), failure), (b"abcdef".as_slice(), None));
	}

	#[tokio::test]
	async fn cancelling_ends_a_wait_for_the_next_request() {
		let dump = gzip(format!("[{}]", system(1, "2026-12-10T00:00:00Z")).as_bytes());
		let start = chunks(body(&dump[..20], 20));
		let resume = |_| std::future::ready(Err(unavailable(Some(300))));
		let stream = Stream::resumable(&artifact(dump.len()), BOUND, start, resume).unwrap();
		let canceller = stream.canceller();
		let reading = tokio::spawn(read_all(stream));
		tokio::time::sleep(Duration::from_millis(50)).await;
		assert!(!reading.is_finished());
		canceller.abort();
		let (_, read, receipt) = reading.await.unwrap();
		assert!(read.is_err() && receipt.is_err());
	}

	#[test]
	fn only_answers_that_do_not_concern_the_artifact_are_temporary() {
		let a = artifact(6);
		let check = |status: u16, offset, length, headers: &[(HeaderName, &str)]| {
			let headers: HeaderMap = headers
				.iter()
				.map(|(name, value)| (name.clone(), value.parse().unwrap()))
				.collect();
			let status = StatusCode::from_u16(status).unwrap();
			super::super::check_range(status, &headers, length, &a, offset)
		};
		let etag = |value| (reqwest::header::ETAG, value);
		let range = |value| (reqwest::header::CONTENT_RANGE, value);
		let good = [etag("\"v1\""), range("bytes 3-5/6")];
		check(200, 0, Some(6), &good[..1]).unwrap();
		check(206, 3, Some(3), &good).unwrap();
		check(206, 3, None, &good).unwrap();

		for status in [408, 429, 500, 502, 503, 504, 520] {
			// With and without the validator, and with one of an error page.
			for headers in [&good[..1], &[], &[etag("\"error\"")]] {
				for offset in [0, 3] {
					let error = check(status, offset, Some(9), headers).unwrap_err();
					assert!(is_temporary(&error), "{status}: {error}");
					assert!(error.to_string().contains(&status.to_string()), "{error}");
				}
			}
		}
		for (value, wait) in [("7", Some(7)), ("Fri, 25 Dec 2026 00:00:00 GMT", None)] {
			let headers = [(reqwest::header::RETRY_AFTER, value)];
			let error = check(429, 3, None, &headers).unwrap_err();
			let error = error.downcast_ref::<Unavailable>().unwrap();
			assert_eq!(error.retry_after, wait.map(Duration::from_secs));
		}

		let encoded = (reqwest::header::CONTENT_ENCODING, "gzip");
		for (status, length, headers) in [
			(206, 3, &[etag("\"v2\""), range("bytes 3-5/6")][..]),
			(206, 3, &[etag("W/\"v1\""), range("bytes 3-5/6")]),
			(206, 3, &[range("bytes 3-5/6")]),
			(206, 3, &[etag("\"v1\"")]),
			(206, 3, &[etag("\"v1\""), range("bytes 2-5/6")]),
			(206, 3, &[etag("\"v1\""), range("bytes 3-5/7")]),
			(206, 3, &[etag("\"v1\""), range("bytes 3-5/*")]),
			(206, 2, &good),
			(
				206,
				3,
				&[etag("\"v1\""), range("bytes 3-5/6"), encoded.clone()],
			),
			(200, 6, &good[..1]),
			(301, 0, &good[..1]),
			(403, 0, &good[..1]),
			(404, 0, &good[..1]),
			(412, 0, &good[..1]),
			(412, 0, &[]),
			(416, 0, &good[..1]),
		] {
			let error = check(status, 3, Some(length), headers).unwrap_err();
			assert!(!is_temporary(&error), "{status}: {error}");
		}
		let invalid = reqwest::Client::new().get("no url").build().unwrap_err();
		assert!(!is_temporary(&invalid.into()));
	}

	/// Gives one connection each of `answers`, and returns the requests it got.
	fn serve(answers: Vec<Vec<u8>>) -> (String, thread::JoinHandle<Vec<String>>) {
		let listener = TcpListener::bind("127.0.0.1:0").unwrap();
		let url = format!("http://{}/galaxy.json.gz", listener.local_addr().unwrap());
		let server = thread::spawn(move || {
			let answer = |answer: Vec<u8>| {
				let (mut connection, _) = listener.accept().unwrap();
				connection
					.set_read_timeout(Some(Duration::from_secs(5)))
					.unwrap();
				let mut request = Vec::new();
				while !request.ends_with(b"\r\n\r\n") {
					let mut byte = [0];
					connection.read_exact(&mut byte).unwrap();
					request.extend(byte);
				}
				connection.write_all(&answer).unwrap();
				String::from_utf8(request).unwrap().to_lowercase()
			};
			answers.into_iter().map(answer).collect()
		});
		(url, server)
	}

	#[tokio::test]
	#[ignore = "explicit loopback HTTP fixture"]
	async fn a_loopback_download_reconnects_to_the_same_artifact_only() {
		const CUT: usize = 40;
		let record = system(1, "2026-12-10T00:00:00Z");
		let dump = gzip(format!("[{record}]").as_bytes());
		let size = dump.len();
		let answer = |head: String, body: &[u8]| {
			[
				format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").as_bytes(),
				body,
			]
			.concat()
		};
		// It promises the whole dump, and closes the connection early.
		let cut = answer(
			format!("200 OK\r\nETag: \"v1\"\r\nContent-Length: {size}"),
			&dump[..CUT],
		);
		let rest = |etag: &str| {
			answer(
				format!(
					"206 Partial Content\r\nETag: {etag}\r\nContent-Length: {}\r\nContent-Range: bytes {CUT}-{}/{size}",
					size - CUT,
					size - 1
				),
				&dump[CUT..],
			)
		};
		let busy = answer("503 Service Unavailable\r\nContent-Length: 0".into(), b"");
		let gone = answer("412 Precondition Failed\r\nContent-Length: 0".into(), b"");
		for (answers, refusal) in [
			// One connection closes without any answer.
			(vec![cut.clone(), Vec::new(), busy, rest("\"v1\"")], None),
			(vec![cut.clone(), rest("\"v2\"")], Some("validator changed")),
			(vec![cut, gone], Some("validator changed")),
		] {
			let count = answers.len();
			let (url, server) = serve(answers);
			let mut a = artifact(size);
			a.url = url;
			a.sha256 = Some(format!("{:x}", Sha256::digest(&dump)));
			let stream = open(&a, true, BOUND).await.unwrap();
			let (text, read, receipt) = read_all(stream).await;
			if let Some(refusal) = refusal {
				let error = format!("{:#}", receipt.unwrap_err());
				assert!(read.is_err() && error.contains(refusal), "{error}");
			} else {
				read.unwrap();
				assert_eq!(text, format!("{record}\n").as_bytes());
				assert_eq!(receipt.unwrap().systems, 1);
			}
			let requests = server.join().unwrap();
			assert_eq!(requests.len(), count);
			assert!(!requests[0].contains("range:"), "{}", requests[0]);
			for request in &requests[1..] {
				for header in [
					&format!("range: bytes={CUT}-\r\n"),
					"if-range: \"v1\"\r\n",
					"if-match: \"v1\"\r\n",
				] {
					assert!(request.contains(header), "{request}");
				}
			}
		}
	}
}
