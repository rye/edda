//! Read-only source traversal reuses the existing preflight's exact identity and
//! compressed-byte meter without changing the active preflight implementation.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;
use crate::parser;
use std::io::Read;
#[allow(dead_code)]
pub(super) mod preflight_reuse {
	include!("preflight.rs");
	pub(super) fn stat(m: &std::fs::Metadata) -> Result<Value> {
		Ok(serde_json::to_value(identity(m))?)
	}
	pub(super) fn traverse(
		file: File,
		spec: SourceSpec,
		cancel: &Cancel,
		stop: Cancel,
		sender: &tokio::sync::mpsc::Sender<SourceRecord>,
	) -> Result<StreamProof> {
		let SourceSpec {
			path,
			expected,
			sha,
			length,
			record_bound,
		} = spec;
		ensure!(
			stat(&file.metadata()?)? == expected,
			"source descriptor changed before traversal"
		);
		let mut compressed = Meter::new(file);
		let mut buffered = BufReader::new(&mut compressed);
		let mut decoder = flate2::bufread::MultiGzDecoder::new(&mut buffered);
		let mut decompressed = Meter::new(&mut decoder);
		decompressed.hash_enabled = false;
		let mut checked = CancelRead {
			inner: &mut decompressed,
			cancel: cancel.clone(),
			stop,
		};
		let mut totals = Totals::default();
		let count = parser::array_with_metadata(
			&mut BufReader::new(&mut checked),
			record_bound,
			|meta, raw| {
				cancel.check()?;
				totals.observe(&meta, &raw)?;
				sender
					.blocking_send(SourceRecord { meta, raw })
					.map_err(|_| anyhow::anyhow!("source reader receiver closed"))?;
				Ok(())
			},
		)?;
		let decompressed = decompressed.bytes;
		drop(decoder);
		drop(buffered);
		ensure!(
			compressed.bytes == length && format!("{:x}", compressed.hash.finalize()) == sha,
			"compressed source identity/hash mismatch"
		);
		ensure!(
			stat(&compressed.inner.metadata()?)? == expected
				&& stat(&std::fs::metadata(path)?)? == expected,
			"source identity changed at EOF"
		);
		Ok(StreamProof {
			records: count,
			decompressed_bytes: decompressed,
			totals,
		})
	}
	use super::{Cancel, CancelRead, SourceRecord, SourceSpec, StreamProof, Totals};
}
struct SourceSpec {
	path: PathBuf,
	expected: Value,
	sha: String,
	length: u64,
	record_bound: usize,
}

struct CancelRead<R> {
	inner: R,
	cancel: Cancel,
	stop: Cancel,
}
impl<R: Read> Read for CancelRead<R> {
	fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
		if self.cancel.check().is_err() || self.stop.check().is_err() {
			return Err(std::io::Error::other("source cancelled"));
		}
		self.inner.read(buf)
	}
}
pub struct SourceRecord {
	pub meta: parser::RecordMetadata,
	pub raw: Value,
}
#[derive(Default, PartialEq, Eq)]
pub struct Totals {
	pub selected: u64,
	pub outside: u64,
	pub invalid: u64,
	pub object_bytes: u64,
	pub selected_bytes: u64,
}
impl Totals {
	fn observe(&mut self, meta: &parser::RecordMetadata, raw: &Value) -> Result<()> {
		self.object_bytes = self
			.object_bytes
			.checked_add(meta.original_object_bytes)
			.context("original source byte counter overflow")?;
		match classify(raw) {
			ip::Classification::Selected => {
				self.selected += 1;
				self.selected_bytes = self
					.selected_bytes
					.checked_add(meta.original_object_bytes)
					.context("selected byte overflow")?;
			}
			ip::Classification::Outside => self.outside += 1,
			ip::Classification::InvalidUnlocated => self.invalid += 1,
		}
		Ok(())
	}
}

pub struct StreamProof {
	pub records: u64,
	pub decompressed_bytes: u64,
	pub totals: Totals,
}
pub struct Reader {
	pub receiver: tokio::sync::mpsc::Receiver<SourceRecord>,
	task: Option<tokio::task::JoinHandle<Result<StreamProof>>>,
	proof: Option<StreamProof>,
	completed: bool,
	cancel: Cancel,
}
impl Reader {
	pub fn start(file: File, config: &Config, report: &Preflight, cancel: Cancel) -> Self {
		let (sender, receiver) = tokio::sync::mpsc::channel(1);
		let spec = SourceSpec {
			path: config.source.clone(),
			expected: report.identity.clone(),
			sha: report.sha.clone(),
			length: report.length,
			record_bound: report.record_bound,
		};
		let worker_cancel = cancel;
		let stop = Cancel::default();
		let worker_stop = stop.clone();
		let task = tokio::task::spawn_blocking(move || {
			preflight_reuse::traverse(file, spec, &worker_cancel, worker_stop, &sender)
		});
		Self {
			receiver,
			task: Some(task),
			proof: None,
			completed: false,
			cancel: stop,
		}
	}
	pub async fn verify(&mut self) -> Result<&StreamProof> {
		if let Some(task) = self.task.take() {
			self.proof = Some(task.await.context("source reader task failed")??);
		}
		ensure!(self.proof.is_some(), "source reader proof missing");
		self.completed = true;
		self.proof.as_ref().context("source reader proof missing")
	}
	pub async fn finish(mut self) -> Result<StreamProof> {
		self.verify().await?;
		self.proof.take().context("source proof missing")
	}
	pub async fn stop(mut self) {
		self.cancel.cancel();
		self.receiver.close();

		if let Some(task) = self.task.take() {
			let _ = task.await;
		}
	}
}
impl Drop for Reader {
	fn drop(&mut self) {
		if !self.completed {
			self.cancel.cancel();
			self.receiver.close();
		}
	}
}

pub struct Preflight {
	pub sha: String,
	pub length: u64,
	pub identity: Value,
	pub record_bound: usize,
	pub expected_records: u64,
	pub expected_eligible: u64,
	pub expected_totals: Totals,
	pub expected_decoded: u64,
}
fn integer(v: &Value, key: &str) -> Result<u64> {
	v[key]
		.as_u64()
		.context("preflight aggregate integer missing")
}
fn checked_record_bound(bound: u64) -> Result<usize> {
	let bound = usize::try_from(bound).context("record cap unsupported")?;
	ensure!(
		(1..=MAX_SYSTEM_BYTES).contains(&bound),
		"record cap unsupported"
	);
	Ok(bound)
}

#[test]
fn preflight_record_bound_cannot_wrap_to_supported_size() -> Result<()> {
	assert_eq!(checked_record_bound(1)?, 1);
	assert_eq!(
		checked_record_bound((1 << 32) + 1).unwrap_err().to_string(),
		"record cap unsupported"
	);
	Ok(())
}
fn sha_valid(s: &str) -> bool {
	s.len() == 64
		&& s.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub fn bounded_json(path: &Path, max: usize) -> Result<Value> {
	let file = File::open(path)?;
	ensure!(
		file.metadata()?.is_file() && file.metadata()?.len() <= max as u64,
		"bounded JSON file type/size"
	);
	let mut bytes = Vec::new();
	file.take(max as u64 + 1).read_to_end(&mut bytes)?;
	edda_sources::parse_public_json_record(&bytes, max)
}
impl Preflight {
	pub fn load(path: &Path) -> Result<Self> {
		let v = bounded_json(path, 16 * 1024 * 1024)?;
		for field in [
			"integrity_verified",
			"parser_eof",
			"gzip_eof",
			"compressed_eof",
			"identity_verified",
		] {
			ensure!(v[field] == true, "partial/unverified preflight report");
		}
		let fingerprint = contract_fingerprint()?;
		for (field, expected) in [
			("report_version", "galaxy-preflight-v2"),
			("contract", edda_galaxy_contract::VERSION),
			("contract_fingerprint", fingerprint.as_str()),
			("parser", parser::VERSION),
			("classifier", CLASSIFIER),
			("transformation", tiered::SPANSH_TRANSFORMATION),
		] {
			ensure!(
				v[field].as_str() == Some(expected),
				"incompatible preflight aggregate report"
			);
		}
		ensure!(
			v["index_scope"] == "dump-wide" && v["detail_selection"] == "region-18",
			"preflight scope mismatch"
		);
		let sha = v["expected_sha256"]
			.as_str()
			.context("artifact digest missing")?
			.to_owned();
		let length = integer(&v, "expected_length")?;
		ensure!(
			sha_valid(&sha)
				&& v["compressed_sha256_of_read_bytes"] == sha
				&& integer(&v, "compressed_bytes_read")? == length
				&& length > 0,
			"preflight artifact aggregate mismatch"
		);
		let identity = checked_identity(&v, length)?;
		let c = &v["counts"];
		let scanned = integer(c, "scanned")?;
		ensure!(
			integer(c, "selected")?
				.checked_add(integer(c, "outside")?)
				.and_then(|n| n.checked_add(integer(c, "invalid_unlocated").ok()?))
				== Some(scanned),
			"preflight coordinate partition mismatch"
		);
		ensure!(
			integer(c, "index_projection_eligible")?
				.checked_add(integer(c, "index_projection_rejected")?)
				== Some(scanned),
			"preflight projection partition mismatch"
		);
		let record_bound = checked_record_bound(integer(&v, "record_bound")?)?;
		let report_bound = integer(&v, "report_bound")?;
		ensure!(
			(65536..=16 * 1024 * 1024).contains(&report_bound)
				&& std::fs::metadata(path)?.len() <= report_bound,
			"report publication bound"
		);
		// Samples deliberately are not ingestion inputs; only aggregate identity is consumed.
		let expected_totals = Totals {
			selected: integer(c, "selected")?,
			outside: integer(c, "outside")?,
			invalid: integer(c, "invalid_unlocated")?,
			object_bytes: integer(c, "original_object_bytes")?,
			selected_bytes: integer(c, "selected_original_object_bytes")?,
		};
		let expected_decoded = integer(&v, "decompressed_bytes")?;
		ensure!(
			expected_totals.selected_bytes <= expected_totals.object_bytes
				&& expected_totals.object_bytes <= expected_decoded
				&& i64::try_from(scanned).is_ok(),
			"preflight byte/ordinal aggregate invalid"
		);
		ensure!(
			u128::from(expected_totals.object_bytes)
				<= u128::from(scanned) * (record_bound as u128),
			"preflight object byte bound mismatch"
		);
		Ok(Self {
			sha,
			length,
			identity,
			record_bound,
			expected_records: scanned,
			expected_eligible: integer(c, "index_projection_eligible")?,
			expected_totals,
			expected_decoded,
		})
	}
	pub fn verify_terminal(&self, counts: &Accounting) -> Result<()> {
		ensure!(
			counts.scanned_records == self.expected_records
				&& counts.selected_records == self.expected_totals.selected
				&& counts.outside_records == self.expected_totals.outside
				&& counts.invalid_unlocated_records == self.expected_totals.invalid
				&& counts.index_committed_records == self.expected_eligible,
			"terminal counters disagree with verified preflight aggregates"
		);
		Ok(())
	}
	pub fn verify_totals(&self, proof: &StreamProof, indexed: u64) -> Result<()> {
		ensure!(
			proof.records == self.expected_records
				&& proof.decompressed_bytes == self.expected_decoded
				&& proof.totals == self.expected_totals
				&& indexed == self.expected_eligible,
			"traversal differs from verified preflight aggregates"
		);
		Ok(())
	}

	pub fn open(&self, path: &Path) -> Result<File> {
		let f = File::open(path)?;
		ensure!(f.metadata()?.is_file(), "source must be regular");
		self.check(&f, path)?;
		Ok(f)
	}
	pub fn check(&self, file: &File, path: &Path) -> Result<()> {
		ensure!(
			preflight_reuse::stat(&file.metadata()?)? == self.identity
				&& preflight_reuse::stat(&std::fs::metadata(path)?)? == self.identity,
			"source descriptor/path changed"
		);
		Ok(())
	}
}
pub fn classify(raw: &Value) -> ip::Classification {
	let position = serde_json::from_value::<PositionLy>(raw["coords"].clone())
		.ok()
		.filter(|p| ticks(*p).is_ok());
	match position {
		None => ip::Classification::InvalidUnlocated,
		Some(p) if region(p) == Some(18) => ip::Classification::Selected,
		Some(_) => ip::Classification::Outside,
	}
}

fn checked_identity(v: &Value, length: u64) -> Result<Value> {
	let identity = v["initial_identity"].clone();
	for key in [
		"device",
		"inode",
		"links",
		"logical_bytes",
		"allocated_bytes",
	] {
		integer(&identity, key)?;
	}
	for key in ["mtime", "ctime"] {
		ensure!(
			identity[key]
				.as_array()
				.is_some_and(|a| a.len() == 2 && a.iter().all(Value::is_i64)),
			"preflight descriptor timestamp malformed"
		);
	}
	ensure!(
		identity == v["final_descriptor_identity"]
			&& identity == v["final_path_identity"]
			&& integer(&identity, "logical_bytes")? == length,
		"preflight descriptor evidence mismatch"
	);
	Ok(identity)
}
