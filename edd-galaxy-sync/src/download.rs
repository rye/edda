use anyhow::{Context, Result, bail, ensure};
use edd_eddn::storage::{atomic, load, lock, sync_dir};
use reqwest::{Client, StatusCode, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
	fmt,
	fs::{self, File, Metadata, OpenOptions},
	io::{self, Read, Seek, Write},
	path::{Path, PathBuf},
	sync::atomic::AtomicBool,
	time::{Duration, SystemTime},
};

pub(crate) mod stream;

/// The disk has no room for more of a download.
#[derive(Debug)]
pub(crate) struct NoRoom(pub(crate) &'static str);

impl fmt::Display for NoRoom {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.0)
	}
}

impl std::error::Error for NoRoom {}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Artifact {
	pub url: String,
	pub bytes: u64,
	pub sha256: Option<String>,
	pub etag: String,
	#[serde(default = "gzip")]
	pub encoding: String,
	/// spansh full/day/week/month or archive
	pub kind: String,
	pub coverage_start: chrono::DateTime<chrono::Utc>,
	pub coverage_end: chrono::DateTime<chrono::Utc>,
}
fn gzip() -> String {
	"gzip".into()
}
impl Artifact {
	pub(crate) fn id(&self) -> String {
		format!(
			"{:x}",
			Sha256::digest(serde_json::to_vec(self).expect("plain data always serializes"))
		)
	}
	pub(crate) fn validate(&self, loopback: bool) -> Result<()> {
		ensure!(
			matches!(self.encoding.as_str(), "gzip" | "raw" | "bzip2"),
			"encoding must be gzip, bzip2 or raw"
		);
		let u = reqwest::Url::parse(&self.url)?;
		ensure!(
			u.scheme() == "https"
				|| (loopback
					&& u.scheme() == "http"
					&& matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))),
			"HTTPS required"
		);
		ensure!(
			self.bytes > 0 && self.coverage_start <= self.coverage_end,
			"invalid artifact bounds"
		);
		ensure!(
			self.etag.starts_with('"') && self.etag.ends_with('"') && !self.etag.starts_with("W/"),
			"strong ETag required"
		);
		if let Some(h) = &self.sha256 {
			ensure!(
				h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()),
				"invalid SHA256"
			);
		}
		Ok(())
	}
}
fn client(loopback: bool) -> Result<Client> {
	let builder = Client::builder()
		.redirect(reqwest::redirect::Policy::none())
		.connect_timeout(Duration::from_secs(20))
		.read_timeout(Duration::from_secs(120));
	let builder = if loopback {
		builder.no_proxy()
	} else {
		builder
	};
	Ok(builder.build()?)
}
const SYNC_BYTES: u64 = 64 * 1024 * 1024;

/// How much of an artifact is on disk, finished or not.
pub(crate) fn received(root: &Path, a: &Artifact) -> u64 {
	let path = root.join("artifacts").join(format!("{}.part", a.id()));
	let length = |path: &Path| fs::metadata(path).map(|metadata| metadata.len()).ok();
	length(&path)
		.or_else(|| length(&path.with_extension("artifact")))
		.unwrap_or(0)
}

pub(crate) async fn fetch(
	root: &Path,
	a: &Artifact,
	reserve: u64,
	loopback: bool,
	shutdown: impl Future<Output = io::Result<()>>,
) -> Result<PathBuf> {
	fetch_with_policy(root, a, reserve, (loopback, false), shutdown).await
}

pub(crate) async fn fetch_with_policy(
	root: &Path,
	a: &Artifact,
	reserve: u64,
	policy: (bool, bool),
	shutdown: impl Future<Output = io::Result<()>>,
) -> Result<PathBuf> {
	fetch_with_sync(
		root,
		a,
		reserve,
		policy,
		shutdown,
		(SYNC_BYTES, File::sync_all),
	)
	.await
}

async fn fetch_with_sync(
	root: &Path,
	a: &Artifact,
	reserve: u64,
	(loopback, hosted): (bool, bool),
	shutdown: impl Future<Output = io::Result<()>>,
	sync: (u64, impl FnMut(&File) -> io::Result<()>),
) -> Result<PathBuf> {
	a.validate(loopback)?;
	let guard = crate::work_lock::take(root, "download.lock")?;
	let dir = root.join("artifacts");
	let final_path = dir.join(format!("{}.artifact", a.id()));
	let part = final_path.with_extension("part");
	let synced = part.with_extension("part.synced");
	tokio::pin!(shutdown);
	if !final_path.with_extension("complete.json").exists() && !final_path.exists() {
		let pin = final_path.with_extension("manifest.json");
		if !pin.exists() {
			atomic(&pin, a)?;
		}
		tokio::select! {
			biased;
			signal = &mut shutdown => {
				signal?;
				return Err(crate::interrupt::ImportInterrupted.into());
			}
			result = download_part(&dir, &part, &synced, a, reserve, loopback, sync) => result?,
		}
	}
	let a = a.clone();
	crate::interrupt::interruptible_artifact(
		shutdown,
		move |stop| {
			let _guard = guard;
			finish_download(&a, &dir, &final_path, &part, &synced, || {
				crate::interrupt::check_import_interrupt(stop)
			})?;
			Ok(final_path)
		},
		hosted,
	)
	.await
}

async fn download_part(
	dir: &Path,
	part: &Path,
	synced: &Path,
	a: &Artifact,
	reserve: u64,
	loopback: bool,
	(sync_bytes, mut sync): (u64, impl FnMut(&File) -> io::Result<()>),
) -> Result<()> {
	let mut offset = partial_offset(dir, part, synced, a.bytes)?;
	ensure!(
		fs2::available_space(dir)? >= (a.bytes - offset).saturating_add(reserve),
		NoRoom("insufficient measured free space for artifact + reserve")
	);
	if offset == a.bytes {
		return Ok(());
	}
	let c = client(loopback)?;
	while offset < a.bytes {
		let mut response = request_range(&c, a, offset).await?;
		let mut f = OpenOptions::new().create(true).append(true).open(part)?;
		let mut durable = offset;
		while let Some(chunk) = response
			.chunk()
			.await
			.context("download interrupted; rerun to resume")?
		{
			ensure!(
				offset + chunk.len() as u64 <= a.bytes,
				"response exceeds pinned size"
			);
			ensure!(
				fs2::available_space(dir)? >= reserve.saturating_add(chunk.len() as u64),
				NoRoom("disk reserve reached")
			);
			f.write_all(&chunk)?;
			offset += chunk.len() as u64;
			if offset - durable >= sync_bytes {
				sync(&f)?;
				atomic(synced, &offset)?;
				durable = offset;
			}
		}
		ensure!(offset == a.bytes, "truncated response; rerun to resume");
		if offset != durable {
			sync(&f)?;
			atomic(synced, &offset)?;
		}
	}
	Ok(())
}

fn hash_download(
	file: &mut File,
	size: u64,
	check: impl Fn() -> Result<()>,
) -> Result<(String, FileStamp)> {
	eprintln!("Verifying downloaded artifact SHA256");
	hash_file(file, size, check)
}

/// Verify a downloaded artifact and publish its receipt. `check` runs between
/// 64 KiB reads, so a stop leaves the `.part` or artifact for a later full rehash.
fn finish_download(
	a: &Artifact,
	dir: &Path,
	final_path: &Path,
	part: &Path,
	synced: &Path,
	check: impl Fn() -> Result<()>,
) -> Result<()> {
	check()?;
	if final_path.with_extension("complete.json").exists() {
		check_receipt(final_path, a, false, &check)?;
		return Ok(());
	}
	if final_path.exists() {
		let (digest, stamp) = hash_download(&mut open_artifact(final_path)?, a.bytes, &check)?;
		check()?;
		check_digest(a, &digest)?;
		publish_receipt(final_path, digest, stamp)?;
		return Ok(());
	}
	let mut file = open_artifact(part)?;
	let (digest, stamp) = hash_download(&mut file, a.bytes, &check)?;
	check()?;
	check_digest(a, &digest)?;
	// Crash between publication and receipt is recoverable by validating the published file.
	fs::rename(part, final_path)?;
	fs::remove_file(synced)?;
	sync_dir(dir)?;
	let published = FileStamp::read(&file.metadata()?, a.bytes)?;
	ensure!(
		stamp.same_after_link(&published),
		"artifact changed during publication"
	);
	publish_receipt(final_path, digest, published)?;
	Ok(())
}

fn partial_offset(dir: &Path, part: &Path, synced: &Path, size: u64) -> Result<u64> {
	match fs::metadata(part) {
		Ok(metadata) => {
			let length = metadata.len();
			ensure!(length <= size, "oversized partial artifact");
			let durable: u64 = if synced.try_exists()? {
				load(synced)?
			} else {
				0
			};
			ensure!(
				durable <= length,
				"partial artifact is shorter than its durable checkpoint"
			);
			if length != durable {
				OpenOptions::new()
					.write(true)
					.open(part)?
					.set_len(durable)?;
			}
			Ok(durable)
		}
		Err(error) if error.kind() == io::ErrorKind::NotFound => {
			if synced.try_exists()? {
				fs::remove_file(synced)?;
				sync_dir(dir)?;
			}
			Ok(0)
		}
		Err(error) => Err(error.into()),
	}
}

/// An answer that says nothing about the artifact. The same request may succeed later.
#[derive(Debug)]
struct Unavailable {
	status: StatusCode,
	/// How long the server asked to be left alone.
	retry_after: Option<Duration>,
}

impl fmt::Display for Unavailable {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "download HTTP {}", self.status)
	}
}

impl std::error::Error for Unavailable {}

async fn request_range(c: &Client, a: &Artifact, offset: u64) -> Result<reqwest::Response> {
	let mut request = c
		.get(&a.url)
		.header(header::ACCEPT_ENCODING, "identity")
		.header(header::IF_MATCH, &a.etag);
	if offset > 0 {
		request = request
			.header(header::RANGE, format!("bytes={offset}-"))
			.header(header::IF_RANGE, &a.etag);
	}
	let response = request.send().await?;
	check_range(
		response.status(),
		response.headers(),
		response.content_length(),
		a,
		offset,
	)?;
	Ok(response)
}

/// Accepts only an answer that has exactly the bytes of `a` from `offset` on.
fn check_range(
	status: StatusCode,
	headers: &header::HeaderMap,
	length: Option<u64>,
	a: &Artifact,
	offset: u64,
) -> Result<()> {
	// Such an answer often comes from a proxy, which does not know the validator.
	if status.is_server_error()
		|| matches!(
			status,
			StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
		) {
		let retry_after = headers
			.get(header::RETRY_AFTER)
			.and_then(|value| value.to_str().ok()?.parse().ok())
			.map(Duration::from_secs);
		return Err(Unavailable {
			status,
			retry_after,
		}
		.into());
	}
	ensure!(
		headers.get(header::ETAG).and_then(|h| h.to_str().ok()) == Some(&a.etag),
		"validator changed/missing; refusing mixed artifact"
	);
	ensure!(
		headers
			.get(header::CONTENT_ENCODING)
			.is_none_or(|v| v == "identity"),
		"encoded HTTP body refused"
	);
	if offset > 0 {
		ensure!(
			status == StatusCode::PARTIAL_CONTENT,
			"server refused resume; partial retained"
		);
		let expected = format!("bytes {offset}-{}/{}", a.bytes - 1, a.bytes);
		ensure!(
			headers
				.get(header::CONTENT_RANGE)
				.and_then(|v| v.to_str().ok())
				== Some(&expected),
			"invalid Content-Range"
		);
	} else {
		ensure!(status == StatusCode::OK, "download HTTP {status}");
	}
	if let Some(len) = length {
		ensure!(len == a.bytes - offset, "length mismatch");
	}
	Ok(())
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
struct FileStamp {
	size: u64,
	modified: SystemTime,
	identity: Option<(u64, u64)>,
	changed: Option<(i64, i64)>,
}

impl FileStamp {
	fn read(metadata: &Metadata, size: u64) -> Result<Self> {
		#[cfg(unix)]
		use std::os::unix::fs::MetadataExt;

		ensure!(
			metadata.is_file() && metadata.len() == size,
			"artifact integrity failure: expected a regular file of {size} bytes"
		);
		Ok(Self {
			size,
			modified: metadata.modified()?,
			#[cfg(unix)]
			identity: Some((metadata.dev(), metadata.ino())),
			#[cfg(unix)]
			changed: Some((metadata.ctime(), metadata.ctime_nsec())),
			#[cfg(not(unix))]
			identity: None,
			#[cfg(not(unix))]
			changed: None,
		})
	}

	// Rename and hardlink operations may change ctime.
	fn same_after_link(&self, other: &Self) -> bool {
		self.size == other.size
			&& self.modified == other.modified
			&& self.identity == other.identity
	}
}

#[derive(Deserialize, Serialize)]
struct Receipt {
	sha256: String,
	stamp: FileStamp,
}

pub(crate) fn receipt_lock(path: &Path) -> Result<File> {
	let name = path.with_extension("verify.lock");
	lock(
		path.parent().context("artifact directory is missing")?,
		name.file_name()
			.and_then(|name| name.to_str())
			.context("invalid artifact filename")?,
	)
}

fn publish_receipt(path: &Path, sha256: String, stamp: FileStamp) -> Result<()> {
	// Keep the original digest receipt readable by older binaries.
	let _guard = receipt_lock(path)?;
	let complete = path.with_extension("complete.json");
	if complete.try_exists()? {
		let expected: String = load(&complete)?;
		ensure!(
			expected == sha256,
			"artifact differs from existing completion receipt"
		);
	} else {
		atomic(&complete, &sha256)?;
	}
	atomic(
		&path.with_extension("verified.json"),
		&Receipt { sha256, stamp },
	)
}

fn check_digest(a: &Artifact, digest: &str) -> Result<()> {
	ensure!(
		digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
		"artifact integrity failure: invalid SHA256"
	);
	ensure!(
		a.sha256
			.as_ref()
			.is_none_or(|expected| expected.eq_ignore_ascii_case(digest)),
		"artifact integrity failure: manifest SHA256 mismatch"
	);
	Ok(())
}

fn open_artifact(path: &Path) -> Result<File> {
	ensure!(
		path.metadata()?.is_file(),
		"artifact must be a regular file"
	);
	Ok(File::open(path)?)
}

fn hash_file(
	file: &mut File,
	size: u64,
	check: impl Fn() -> Result<()>,
) -> Result<(String, FileStamp)> {
	let before = FileStamp::read(&file.metadata()?, size)?;
	let mut digest = Sha256::new();
	let count = hash_tail(file, &mut digest, &check)?;
	let after = FileStamp::read(&file.metadata()?, size)?;
	ensure!(
		count == size && before == after,
		"artifact changed during verification"
	);
	file.rewind()?;
	check()?;
	Ok((format!("{:x}", digest.finalize()), after))
}

fn hash_tail(file: &mut File, digest: &mut Sha256, check: impl Fn() -> Result<()>) -> Result<u64> {
	let mut buf = vec![0; 64 * 1024];
	let mut count = 0;
	loop {
		check()?;
		let read = match file.read(&mut buf) {
			Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
			result => result?,
		};
		if read == 0 {
			break;
		}
		digest.update(&buf[..read]);
		count += read as u64;
	}
	check()?;
	Ok(count)
}

fn check_receipt(
	path: &Path,
	a: &Artifact,
	force: bool,
	check: impl Fn() -> Result<()>,
) -> Result<VerifiedArtifact> {
	let _guard = receipt_lock(path)?;
	let mut file = open_artifact(path)?;
	let stamp = FileStamp::read(&file.metadata()?, a.bytes)?;
	let expected: String = load(&path.with_extension("complete.json"))?;
	check_digest(a, &expected)?;
	let verified = path.with_extension("verified.json");
	if !force && stamp.identity.is_some() && verified.try_exists()? {
		let receipt: Receipt = load(&verified)?;
		if receipt.sha256 == expected && receipt.stamp == stamp {
			return Ok(VerifiedArtifact {
				file,
				expected,
				receipt: Some(verified),
			});
		}
	}
	// Old receipts and metadata changes require a full check against the original digest.
	let (actual, stamp) = hash_file(&mut file, a.bytes, &check)?;
	ensure!(
		actual == expected,
		"artifact integrity failure: SHA256 mismatch"
	);
	check()?;
	atomic(
		&verified,
		&Receipt {
			sha256: actual,
			stamp,
		},
	)?;
	Ok(VerifiedArtifact {
		file,
		expected,
		receipt: Some(verified),
	})
}

#[cfg(test)]
fn verified(root: &Path, a: &Artifact, force: bool) -> Result<VerifiedArtifact> {
	verified_with_check(root, a, force, || Ok(()))
}

pub(crate) fn verified_with_check(
	root: &Path,
	a: &Artifact,
	force: bool,
	check: impl Fn() -> Result<()>,
) -> Result<VerifiedArtifact> {
	let path = root.join("artifacts").join(format!("{}.artifact", a.id()));
	check_receipt(&path, a, force, check)
}

pub(crate) struct VerifiedArtifact {
	file: File,
	expected: String,
	/// The metadata receipt that let this open skip hashing, if any.
	receipt: Option<PathBuf>,
}

impl VerifiedArtifact {
	pub(crate) fn reader(&self) -> Result<ArtifactReader> {
		// Imports use one reader at a time. Cloned file handles share an offset.
		let mut file = self.file.try_clone()?;
		file.rewind()?;
		Ok(ArtifactReader {
			file,
			expected: self.expected.clone(),
			receipt: self.receipt.clone(),
			digest: Sha256::new(),
		})
	}
}

pub(crate) struct ArtifactReader {
	file: File,
	expected: String,
	receipt: Option<PathBuf>,
	digest: Sha256,
}

impl ArtifactReader {
	pub(crate) fn finish(self, stop: &AtomicBool) -> Result<()> {
		self.finish_with_check(|| crate::interrupt::check_import_interrupt(stop))
	}

	fn finish_with_check(mut self, check: impl Fn() -> Result<()>) -> Result<()> {
		// A decoder can finish without asking its reader for physical EOF.
		hash_tail(&mut self.file, &mut self.digest, check)?;
		let actual = format!("{:x}", self.digest.finalize());
		if actual == self.expected {
			return Ok(());
		}
		// Drop the metadata receipt so the next open hashes the file and refuses it
		// before importing, even if size, inode and timestamps are unchanged.
		if let Some(receipt) = &self.receipt {
			match fs::remove_file(receipt) {
				Ok(()) => {}
				Err(e) if e.kind() == io::ErrorKind::NotFound => {}
				Err(e) => {
					return Err(anyhow::Error::new(e).context(format!(
						"artifact integrity failure at EOF: SHA256 mismatch; \
						 could not remove {}",
						receipt.display()
					)));
				}
			}
		} else {
			bail!("artifact integrity failure at EOF: SHA256 mismatch");
		}
		bail!(
			"artifact integrity failure at EOF: SHA256 mismatch; run `verify --manifest` \
			 before importing again"
		)
	}
}

impl Read for ArtifactReader {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		let count = self.file.read(buf)?;
		self.digest.update(&buf[..count]);
		Ok(count)
	}
}

/// Refresh artifact identity with HEAD. Preserve the historical publication-based
/// manifest fields for artifact IDs and resumable downloads. The Spansh chain
/// derives its window separately; archive bounds remain operator supplied.
pub(crate) async fn discover(a: Artifact) -> Result<Artifact> {
	discover_with_loopback(a, false).await
}

pub(crate) async fn discover_with_loopback(a: Artifact, loopback: bool) -> Result<Artifact> {
	discover_if_present(a, loopback)
		.await?
		.context("metadata HTTP 404 Not Found")
}

pub(crate) async fn discover_if_present(a: Artifact, loopback: bool) -> Result<Option<Artifact>> {
	discover_metadata(a, loopback, None, None, true).await
}

pub(crate) async fn discover_changed(
	a: Artifact,
	loopback: bool,
	etag: Option<&str>,
	modified: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<Option<Artifact>> {
	discover_metadata(a, loopback, etag, modified, false).await
}

async fn discover_metadata(
	mut a: Artifact,
	loopback: bool,
	etag: Option<&str>,
	modified: Option<chrono::DateTime<chrono::Utc>>,
	allow_missing: bool,
) -> Result<Option<Artifact>> {
	a.validate(loopback)?;
	let previous_etag = a.etag.clone();
	let mut request = client(loopback)?
		.head(&a.url)
		.header(header::ACCEPT_ENCODING, "identity");
	if let Some(etag) = etag {
		request = request.header(header::IF_NONE_MATCH, etag);
	}
	if let Some(modified) = modified {
		request = request.header(
			header::IF_MODIFIED_SINCE,
			modified.format("%a, %d %b %Y %H:%M:%S GMT").to_string(),
		);
	}
	let r = request.send().await?;
	if (allow_missing && r.status() == StatusCode::NOT_FOUND)
		|| ((etag.is_some() || modified.is_some()) && r.status() == StatusCode::NOT_MODIFIED)
	{
		return Ok(None);
	}
	ensure!(r.status() == StatusCode::OK, "metadata HTTP {}", r.status());
	a.bytes = r
		.headers()
		.get(header::CONTENT_LENGTH)
		.context("missing Content-Length")?
		.to_str()?
		.parse()?;
	a.etag = r
		.headers()
		.get(header::ETAG)
		.context("missing ETag")?
		.to_str()?
		.into();
	if a.kind != "archive" {
		let modified = r
			.headers()
			.get(header::LAST_MODIFIED)
			.context("missing Last-Modified for snapshot coverage")?
			.to_str()?;
		let end = chrono::DateTime::parse_from_rfc2822(modified)?.with_timezone(&chrono::Utc);
		a.coverage_end = end;
		let days = match a.kind.as_str() {
			"day" => Some(1),
			"week" => Some(7),
			"month" => Some(30),
			"full" => None,
			_ => anyhow::bail!("unknown snapshot family"),
		};
		if let Some(days) = days {
			a.coverage_start = end - chrono::Duration::days(days);
		}
	}
	// A changed validator invalidates an operator-supplied checksum.
	if a.etag != previous_etag {
		a.sha256 = None;
	}
	a.validate(loopback)?;
	Ok(Some(a))
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::net::TcpListener;
	fn fixture(
		status: &str,
		headers: &str,
		body: &str,
	) -> (String, std::thread::JoinHandle<String>) {
		let l = TcpListener::bind("127.0.0.1:0").unwrap();
		let addr = l.local_addr().unwrap();
		let response = format!("HTTP/1.1 {status}\r\nConnection: close\r\n{headers}\r\n{body}");
		let task = std::thread::spawn(move || {
			let (mut s, _) = l.accept().unwrap();
			s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
			let mut request = Vec::new();
			let mut b = [0; 1];
			while s.read(&mut b).unwrap() > 0 {
				request.push(b[0]);
				if request.ends_with(b"\r\n\r\n") {
					break;
				}
			}
			s.write_all(response.as_bytes()).unwrap();
			String::from_utf8(request).unwrap()
		});
		(format!("http://{addr}/dump"), task)
	}
	fn artifact(url: String) -> Artifact {
		Artifact {
			url,
			bytes: 6,
			sha256: None,
			etag: "\"v1\"".into(),
			encoding: "raw".into(),
			kind: "archive".into(),
			coverage_start: "2026-10-30T00:00:00Z".parse().unwrap(),
			coverage_end: "2026-10-31T00:00:00Z".parse().unwrap(),
		}
	}
	fn legacy_fixture() -> Result<(tempfile::TempDir, Artifact, PathBuf)> {
		let a = artifact("http://127.0.0.1:1/dump".into());
		let root = tempfile::tempdir()?;
		let dir = root.path().join("artifacts");
		fs::create_dir(&dir)?;
		let path = dir.join(format!("{}.artifact", a.id()));
		fs::write(&path, b"abcdef")?;
		atomic(
			&path.with_extension("complete.json"),
			&edd_eddn::storage::hash(&path)?,
		)?;
		Ok((root, a, path))
	}

	#[test]
	fn receipt_rehash_checks_stop_between_reads() -> Result<()> {
		use std::{cell::Cell, sync::atomic::Ordering};

		let (_root, mut a, path) = legacy_fixture()?;
		a.bytes = 1024 * 1024 * 1024;
		OpenOptions::new()
			.write(true)
			.open(&path)?
			.set_len(a.bytes)?;
		let stop = AtomicBool::new(false);
		let checks = Cell::new(0);
		let result = check_receipt(&path, &a, false, || {
			checks.set(checks.get() + 1);
			if checks.get() == 4 {
				stop.store(true, Ordering::Relaxed);
			}
			crate::interrupt::check_import_interrupt(&stop)
		});
		assert!(
			result
				.as_ref()
				.is_err_and(crate::interrupt::import_interrupted)
		);
		// A 1 GiB file is 16384 reads; stopping on the fourth check proves the
		// hash stopped between reads instead of finishing the file.
		assert_eq!(checks.get(), 4);
		assert!(!path.with_extension("verified.json").exists());
		Ok(())
	}

	#[tokio::test]
	async fn interrupted_download_hash_keeps_part_and_resumes_without_download() -> Result<()> {
		use std::cell::Cell;

		// Port 1 refuses connections, so any download attempt fails the resume.
		let mut a = artifact("http://127.0.0.1:1/dump".into());
		let body: Vec<u8> = (0..=u8::MAX).cycle().take(4 * 64 * 1024 + 7).collect();
		a.bytes = body.len() as u64;
		a.sha256 = Some(format!("{:x}", Sha256::digest(&body)));
		let root = tempfile::tempdir()?;
		let dir = root.path().join("artifacts");
		fs::create_dir(&dir)?;
		let final_path = dir.join(format!("{}.artifact", a.id()));
		let part = final_path.with_extension("part");
		let synced = part.with_extension("part.synced");
		fs::write(&part, &body)?;
		atomic(&synced, &a.bytes)?;

		// Five reads hash the body, so the fifth check falls between reads. Without
		// per-read checks, verification makes only four checks and succeeds.
		let checks = Cell::new(0);
		let result = finish_download(&a, &dir, &final_path, &part, &synced, || {
			checks.set(checks.get() + 1);
			if checks.get() == 5 {
				return Err(crate::interrupt::ImportInterrupted.into());
			}
			Ok(())
		});
		assert!(
			result
				.as_ref()
				.is_err_and(crate::interrupt::import_interrupted)
		);
		assert_eq!(checks.get(), 5);
		assert_eq!(fs::read(&part)?, body);
		assert!(synced.exists());
		assert!(!final_path.exists());
		assert!(!final_path.with_extension("complete.json").exists());
		assert!(!final_path.with_extension("verified.json").exists());

		assert_eq!(fetch_fixture(root.path(), &a).await?, final_path);
		assert_eq!(fs::read(&final_path)?, body);
		assert!(!part.exists());
		assert!(!synced.exists());
		verified(root.path(), &a, false)?;
		Ok(())
	}

	#[test]
	fn interrupted_rehash_does_not_publish_receipt() -> Result<()> {
		let (root, a, path) = legacy_fixture()?;
		let result = verified_with_check(root.path(), &a, false, || {
			Err(crate::interrupt::ImportInterrupted.into())
		});
		assert!(
			result
				.as_ref()
				.is_err_and(crate::interrupt::import_interrupted)
		);
		assert!(!path.with_extension("verified.json").exists());
		verified(root.path(), &a, false)?;
		assert!(path.with_extension("verified.json").exists());
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn unchanged_sparse_fixture_takes_metadata_only_path() -> Result<()> {
		let (root, mut a, old_path) = legacy_fixture()?;
		a.bytes = 128 * 1024 * 1024 * 1024;
		let path = old_path.with_file_name(format!("{}.artifact", a.id()));
		let file = File::create(&path)?;
		file.set_len(a.bytes)?;
		// A real whole-file check cannot accept this deliberately false digest.
		publish_receipt(
			&path,
			"0".repeat(64),
			FileStamp::read(&file.metadata()?, a.bytes)?,
		)?;
		verified(root.path(), &a, false)?;
		Ok(())
	}

	#[test]
	fn eof_mismatch_revokes_metadata_receipt() -> Result<()> {
		let (root, a, path) = legacy_fixture()?;
		// A receipt whose digest the unchanged bytes cannot match stands in for
		// corruption that leaves size, inode and timestamps intact.
		let file = File::open(&path)?;
		atomic(&path.with_extension("complete.json"), &"0".repeat(64))?;
		publish_receipt(
			&path,
			"0".repeat(64),
			FileStamp::read(&file.metadata()?, a.bytes)?,
		)?;
		let mut reader = verified(root.path(), &a, false)?.reader()?;
		io::copy(&mut reader, &mut io::sink())?;
		assert!(reader.finish_with_check(|| Ok(())).is_err());
		assert!(!path.with_extension("verified.json").exists());
		assert!(verified(root.path(), &a, false).is_err());
		Ok(())
	}

	#[test]
	fn modified_artifact_fails_before_import() -> Result<()> {
		let (root, a, path) = legacy_fixture()?;
		verified(root.path(), &a, false)?;
		assert!(path.with_extension("verified.json").exists());
		let modified = path.metadata()?.modified()?;
		fs::write(&path, b"abcdeg")?;
		File::options()
			.write(true)
			.open(&path)?
			.set_modified(modified)?;
		assert!(verified(root.path(), &a, false).is_err());
		Ok(())
	}

	#[test]
	fn truncated_artifact_fails_before_import() -> Result<()> {
		let (root, a, path) = legacy_fixture()?;
		verified(root.path(), &a, false)?;
		fs::write(&path, b"abc")?;
		assert!(verified(root.path(), &a, false).is_err());
		Ok(())
	}

	#[test]
	fn replaced_artifact_fails_before_import() -> Result<()> {
		let (root, a, path) = legacy_fixture()?;
		verified(root.path(), &a, false)?;
		let replacement = path.with_extension("replacement");
		fs::write(&replacement, b"ghijkl")?;
		File::options()
			.write(true)
			.open(&replacement)?
			.set_modified(path.metadata()?.modified()?)?;
		fs::rename(replacement, path)?;
		assert!(verified(root.path(), &a, false).is_err());
		Ok(())
	}

	#[test]
	fn checksum_covers_bytes_read_by_import_and_physical_eof() -> Result<()> {
		let (root, a, path) = legacy_fixture()?;
		let mut good = verified(root.path(), &a, true)?.reader()?;
		good.read_exact(&mut [0; 2])?;
		good.finish_with_check(|| Ok(()))?;
		let opened = verified(root.path(), &a, false)?;
		fs::write(path, b"abcdeg")?;
		let mut reader = opened.reader()?;
		reader.read_exact(&mut [0; 2])?;
		assert!(reader.finish_with_check(|| Ok(())).is_err());
		Ok(())
	}

	#[tokio::test]
	async fn discovery_reports_missing_archives_without_failing() -> Result<()> {
		let (url, request) = fixture("404 Not Found", "Content-Length: 0\r\n", "");
		assert!(discover_if_present(artifact(url), true).await?.is_none());
		assert!(request.join().unwrap().starts_with("HEAD /dump "));
		let (url, _) = fixture("404 Not Found", "Content-Length: 0\r\n", "");
		let error = discover_with_loopback(artifact(url), true)
			.await
			.unwrap_err();
		assert!(format!("{error:#}").contains("404"));
		let (url, _) = fixture("200 OK", "ETag: \"v2\"\r\nContent-Length: 6\r\n", "");
		let found = discover_if_present(artifact(url), true)
			.await?
			.context("published archive")?;
		assert_eq!((found.bytes, found.etag.as_str()), (6, "\"v2\""));
		Ok(())
	}

	async fn fetch_fixture(root: &Path, artifact: &Artifact) -> Result<PathBuf> {
		fetch(root, artifact, 0, true, std::future::pending()).await
	}

	#[tokio::test]
	async fn resume_and_integrity() -> Result<()> {
		let (url, t) = fixture(
			"206 Partial Content",
			"ETag: \"v1\"\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\n",
			"def",
		);
		let mut a = artifact(url);
		a.sha256 = Some(format!("{:x}", <Sha256 as Digest>::digest(b"abcdef")));
		let d = tempfile::tempdir()?;
		fs::create_dir(d.path().join("artifacts"))?;
		let part = d.path().join("artifacts").join(format!("{}.part", a.id()));
		fs::write(&part, b"abcBAD")?;
		atomic(&part.with_extension("part.synced"), &3u64)?;
		let p = fetch_fixture(d.path(), &a).await?;
		let request = t.join().unwrap().to_lowercase();
		assert!(request.contains("range: bytes=3-"));
		assert!(request.contains("if-match: \"v1\""));
		assert!(request.contains("if-range: \"v1\""));
		assert_eq!(fs::read(&p)?, b"abcdef");
		// Receipt avoids a second request, and catches corruption.
		assert_eq!(fetch_fixture(d.path(), &a).await?, p);
		fs::write(&p, b"abcdeg")?;
		fetch_fixture(d.path(), &a).await.unwrap_err();
		Ok(())
	}
	#[tokio::test]
	async fn synchronizes_large_body_by_bytes() -> Result<()> {
		let cadence = 1024 * 1024;
		let body = "x".repeat(4 * cadence + cadence / 2);
		let headers = format!("ETag: \"v1\"\r\nContent-Length: {}\r\n", body.len());
		let (url, task) = fixture("200 OK", &headers, &body);
		let mut a = artifact(url);
		a.bytes = body.len() as u64;
		let root = tempfile::tempdir()?;
		fs::create_dir(root.path().join("artifacts"))?;
		let mut syncs = 0;
		let path = fetch_with_sync(
			root.path(),
			&a,
			0,
			(true, false),
			std::future::pending(),
			(cadence as u64, |file: &File| {
				syncs += 1;
				file.sync_all()
			}),
		)
		.await?;
		task.join().unwrap();
		assert!(
			syncs > 1 && syncs <= a.bytes.div_ceil(cadence as u64) + 1,
			"{syncs} syncs"
		);
		assert_eq!(fs::read(path)?, body.as_bytes());
		Ok(())
	}

	#[tokio::test]
	async fn changed_validator_retains_partial() -> Result<()> {
		let (url, t) = fixture(
			"206 Partial Content",
			"ETag: \"v2\"\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\n",
			"def",
		);
		let a = artifact(url);
		let d = tempfile::tempdir()?;
		fs::create_dir(d.path().join("artifacts"))?;
		let p = d.path().join("artifacts").join(format!("{}.part", a.id()));
		fs::write(&p, b"abc")?;
		atomic(&p.with_extension("part.synced"), &3u64)?;
		fetch_fixture(d.path(), &a).await.unwrap_err();
		t.join().unwrap();
		assert_eq!(fs::read(p)?, b"abc");
		Ok(())
	}
	#[tokio::test]
	async fn interrupted_body_resumes_without_publication() -> Result<()> {
		let (url, t) = fixture("200 OK", "ETag: \"v1\"\r\nContent-Length: 6\r\n", "abc");
		let a = artifact(url);
		let d = tempfile::tempdir()?;
		fs::create_dir(d.path().join("artifacts"))?;
		fetch_fixture(d.path(), &a).await.unwrap_err();
		t.join().unwrap();
		assert!(
			!d.path()
				.join("artifacts")
				.join(format!("{}.complete.json", a.id()))
				.exists()
		);
		Ok(())
	}
	#[tokio::test]
	async fn crash_after_publish_recovers_receipt() -> Result<()> {
		let a = artifact("http://127.0.0.1:1/dump".into());
		let d = tempfile::tempdir()?;
		fs::create_dir(d.path().join("artifacts"))?;
		let p = d
			.path()
			.join("artifacts")
			.join(format!("{}.artifact", a.id()));
		fs::write(&p, b"abcdef")?;
		assert_eq!(fetch_fixture(d.path(), &a).await?, p);
		verified(d.path(), &a, false).unwrap();
		Ok(())
	}
}

#[cfg(test)]
pub(crate) fn adopt(root: &Path, a: &Artifact, input: &Path) -> Result<PathBuf> {
	adopt_with_check(root, a, input, || Ok(()))
}

pub(crate) fn adopt_with_check(
	root: &Path,
	a: &Artifact,
	input: &Path,
	check: impl Fn() -> Result<()>,
) -> Result<PathBuf> {
	a.validate(false)?;
	let _guard = crate::work_lock::take(root, "download.lock")?;
	let mut source = open_artifact(input)?;
	let (digest, stamp) = hash_file(&mut source, a.bytes, &check)?;
	check_digest(a, &digest)?;
	let dir = root.join("artifacts");
	let p = dir.join(format!("{}.artifact", a.id()));
	let stamp = if p.exists() {
		let (existing, stamp) = hash_file(&mut open_artifact(&p)?, a.bytes, &check)?;
		ensure!(existing == digest, "existing artifact differs");
		stamp
	} else {
		fs::hard_link(input, &p).context("adoption requires same filesystem; no copy attempted")?;
		sync_dir(&dir)?;
		let linked = FileStamp::read(&p.metadata()?, a.bytes)?;
		ensure!(
			stamp.same_after_link(&linked),
			"source changed during adoption"
		);
		linked
	};
	atomic(&dir.join(format!("{}.manifest.json", a.id())), a)?;
	publish_receipt(&p, digest, stamp)?;
	Ok(p)
}

#[cfg(test)]
mod adoption_tests {
	use super::*;
	#[test]
	fn local_adoption_checks_hash_and_shares_storage() -> Result<()> {
		let d = tempfile::tempdir()?;
		fs::create_dir(d.path().join("artifacts"))?;
		let source = d.path().join("source");
		fs::write(&source, b"fixture")?;
		let mut a = Artifact {
			url: "https://example.test/source".into(),
			bytes: 7,
			sha256: Some("0".repeat(64)),
			etag: "\"v1\"".into(),
			encoding: "raw".into(),
			kind: "archive".into(),
			coverage_start: "2026-10-30T00:00:00Z".parse()?,
			coverage_end: "2026-10-31T00:00:00Z".parse()?,
		};
		adopt(d.path(), &a, &source).unwrap_err();
		a.sha256 = Some(edd_eddn::storage::hash(&source)?);
		let p = adopt(d.path(), &a, &source)?;
		verified(d.path(), &a, false)?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::MetadataExt;
			assert_eq!(source.metadata()?.ino(), p.metadata()?.ino());
		}
		Ok(())
	}
}
