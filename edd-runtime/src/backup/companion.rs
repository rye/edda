//! Separate latest-file authority; never part of journal replay or SQL reduction.
use super::{
	BackupLimits, Context, Deserialize, Path, Result, Serialize, Value, digest, ensure, files, fs,
	malformed,
};
use edd_journal_protocol::expeditions::{EXPEDITIONS_FILE, Expeditions, MAX_EXPEDITIONS_BYTES};
use edd_journal_protocol::route_history::{
	MAX_ROUTE_BASELINES_BYTES, MAX_ROUTE_HISTORY_BYTES, ROUTE_BASELINES_FILE, ROUTE_HISTORY_FILE,
	RouteBaselines, RouteSnapshotHistory,
};
use edd_journal_protocol::{CompanionSnapshot, MAX_BATCH_BYTES, valid_companion_name};
use sha2::{Digest, Sha256};
use std::io::Read;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
	pub version: u32,
	pub collector_id: String,
	pub files: u32,
	pub bytes: u64,
	pub sha256: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub market_history: Option<MarketHistory>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub route_history_bytes: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub route_baselines_bytes: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub expeditions_bytes: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MarketHistory {
	pub files: u32,
	pub bytes: u64,
	pub sha256: String,
}
impl Snapshot {
	pub(super) fn validate(&self, limits: &BackupLimits) -> Result<()> {
		ensure!(
			self.version == 1
				&& (1..=128).contains(&self.collector_id.len())
				&& self.files <= 64
				&& u64::from(self.files)
					+ u64::from(self.route_history_bytes.is_some())
					+ u64::from(self.route_baselines_bytes.is_some())
					+ u64::from(self.expeditions_bytes.is_some())
					+ self
						.market_history
						.as_ref()
						.map_or(0, |history| u64::from(history.files))
					<= u64::from(limits.max_files)
				&& self.bytes <= limits.max_archive_bytes
				&& self.route_history_bytes.is_none_or(
					|bytes| bytes <= self.bytes && bytes <= MAX_ROUTE_HISTORY_BYTES as u64
				)
				&& self.route_baselines_bytes.is_none_or(
					|bytes| bytes <= self.bytes && bytes <= MAX_ROUTE_BASELINES_BYTES as u64
				)
				&& self.expeditions_bytes.is_none_or(
					|bytes| bytes <= self.bytes && bytes <= MAX_EXPEDITIONS_BYTES as u64
				)
				&& digest(&self.sha256),
			"invalid bounded companion authority summary"
		);
		if let Some(history) = &self.market_history {
			ensure!(
				history.files <= 4096
					&& history.bytes <= 256 * 1024 * 1024
					&& history.bytes <= self.bytes
					&& digest(&history.sha256),
				"invalid bounded market history summary"
			);
		}
		Ok(())
	}
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
	snapshot: CompanionSnapshot,
	// Validate the unsigned receipt clock while hashing the original archive bytes.
	#[expect(
		dead_code,
		reason = "deserialization validates the retained receipt clock"
	)]
	received_at_unix: u64,
	retention: String,
}
pub(super) fn valid_market_name(name: &str) -> bool {
	name.strip_suffix(".json").is_some_and(|id| {
		id.len() == 64
			&& id
				.bytes()
				.all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
	})
}
fn stored_bytes(
	path: &Path,
	name: &str,
	collector: &str,
	limits: &BackupLimits,
	history: bool,
) -> Result<Vec<u8>> {
	let bytes = read(path, limits.max_file_bytes.min(MAX_BATCH_BYTES as u64))?;
	let stored: Stored = serde_json::from_slice(&bytes)
		.map_err(|error| malformed("invalid stored companion envelope", error))?;
	ensure!(
		stored.snapshot.valid() && stored.snapshot.collector_id == collector,
		"invalid or misbound companion snapshot"
	);
	if history {
		ensure!(
			valid_market_name(name)
				&& stored.snapshot.name == "Market.json"
				&& stored.snapshot.sha256 == name[..64]
				&& stored.retention == "immutable_market_snapshot",
			"invalid retained market snapshot identity"
		);
		let content: Value = serde_json::from_str(&stored.snapshot.content)
			.map_err(|error| malformed("invalid retained market JSON", error))?;
		ensure!(
			content
				.get("MarketID")
				.and_then(|value| value
					.as_u64()
					.or_else(|| value.as_str()?.parse::<u64>().ok()))
				.is_some(),
			"retained market snapshot lacks bounded market identity"
		);
	} else {
		ensure!(
			stored.snapshot.name == name && stored.retention == "latest_observed_version",
			"invalid latest companion identity"
		);
	}
	Ok(bytes)
}
fn absorb(hash: &mut Sha256, name: &str, bytes: &[u8]) {
	hash.update((name.len() as u64).to_be_bytes());
	hash.update(name.as_bytes());
	hash.update((bytes.len() as u64).to_be_bytes());
	hash.update(Sha256::digest(bytes));
}
fn market_history(
	path: &Path,
	collector: &str,
	limits: &BackupLimits,
) -> Result<Option<MarketHistory>> {
	if files::absent(path)? {
		return Ok(None);
	}
	files::directory(path)?;
	let mut names = Vec::new();
	for entry in fs::read_dir(path)? {
		ensure!(
			names.len() < 4096 && names.len() < limits.max_files as usize,
			"retained market file count exceeds bound"
		);
		let name = entry?
			.file_name()
			.into_string()
			.map_err(|_not_utf8| anyhow::anyhow!("invalid retained market filename"))?;
		ensure!(
			valid_market_name(&name),
			"unexpected retained market entry or unfinished publication"
		);
		names.push(name);
	}
	names.sort();
	let mut hash = Sha256::new();
	hash.update(b"edda-backup-market-history-v1\0");
	hash.update((collector.len() as u64).to_be_bytes());
	hash.update(collector.as_bytes());
	let mut total = 0u64;
	for name in &names {
		let bytes = stored_bytes(&path.join(name), name, collector, limits, true)?;
		total = total
			.checked_add(bytes.len() as u64)
			.context("retained market byte overflow")?;
		ensure!(
			total <= 256 * 1024 * 1024 && total <= limits.max_archive_bytes,
			"retained market bytes exceed backup bounds"
		);
		absorb(&mut hash, name, &bytes);
	}
	Ok(Some(MarketHistory {
		files: u32::try_from(names.len())?,
		bytes: total,
		sha256: format!("{:x}", hash.finalize()),
	}))
}
fn read(path: &Path, maximum: u64) -> Result<Vec<u8>> {
	let mut file = files::open_regular(path, maximum)?;
	let before = file.metadata()?;
	let mut bytes = Vec::new();
	(&mut file).take(maximum + 1).read_to_end(&mut bytes)?;
	let after = file.metadata()?;
	ensure!(
		bytes.len() as u64 <= maximum
			&& bytes.len() as u64 == before.len()
			&& after.len() == before.len()
			&& after.modified().ok() == before.modified().ok(),
		"companion authority input changed during bounded read"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let entry = fs::symlink_metadata(path)?;
		ensure!(
			after.ctime() == before.ctime()
				&& after.ctime_nsec() == before.ctime_nsec()
				&& entry.dev() == before.dev()
				&& entry.ino() == before.ino()
				&& after.nlink() == 1,
			"companion authority input identity changed"
		);
	}
	Ok(bytes)
}
fn route_history(
	path: &Path,
	collector: &str,
	limits: &BackupLimits,
	hash: &mut Sha256,
) -> Result<Option<u64>> {
	let path = path.join(ROUTE_HISTORY_FILE);
	if files::absent(&path)? {
		return Ok(None);
	}
	let bytes = read(
		&path,
		limits.max_file_bytes.min(MAX_ROUTE_HISTORY_BYTES as u64),
	)?;
	let history: RouteSnapshotHistory = serde_json::from_slice(&bytes)
		.map_err(|error| malformed("invalid retained route envelopes", error))?;
	ensure!(history.valid(collector), "invalid retained route history");
	absorb(hash, ROUTE_HISTORY_FILE, &bytes);
	Ok(Some(bytes.len() as u64))
}
fn route_baselines(path: &Path, limits: &BackupLimits, hash: &mut Sha256) -> Result<Option<u64>> {
	let path = path.join(ROUTE_BASELINES_FILE);
	if files::absent(&path)? {
		return Ok(None);
	}
	let bytes = read(
		&path,
		limits.max_file_bytes.min(MAX_ROUTE_BASELINES_BYTES as u64),
	)?;
	let baselines: RouteBaselines = serde_json::from_slice(&bytes)
		.map_err(|error| malformed("invalid retained route baselines", error))?;
	ensure!(baselines.valid(), "invalid retained route baselines");
	absorb(hash, ROUTE_BASELINES_FILE, &bytes);
	Ok(Some(bytes.len() as u64))
}
fn expeditions(path: &Path, limits: &BackupLimits, hash: &mut Sha256) -> Result<Option<u64>> {
	let path = path.join(EXPEDITIONS_FILE);
	if files::absent(&path)? {
		return Ok(None);
	}
	let bytes = read(
		&path,
		limits.max_file_bytes.min(MAX_EXPEDITIONS_BYTES as u64),
	)?;
	let expeditions: Expeditions = serde_json::from_slice(&bytes)
		.map_err(|error| malformed("invalid retained expeditions", error))?;
	ensure!(expeditions.valid(), "invalid retained expeditions");
	absorb(hash, EXPEDITIONS_FILE, &bytes);
	Ok(Some(bytes.len() as u64))
}

pub(super) fn snapshot(
	root: &Path,
	limits: &BackupLimits,
	expected_collector: Option<&str>,
) -> Result<Option<Snapshot>> {
	let path = root.join("companion");
	if files::absent(&path)? {
		return Ok(None);
	}
	files::directory(&path)?;
	let enrollment: edd_private_journal::Enrollment =
		serde_json::from_slice(&read(&root.join("enrollment.json"), 16384)?)
			.map_err(|error| malformed("invalid companion archive enrollment", error))?;
	ensure!(
		(1..=128).contains(&enrollment.collector_id.len())
			&& (1..=128).contains(&enrollment.stream_id.len())
			&& expected_collector.is_none_or(|expected| expected == enrollment.collector_id),
		"companion enrollment differs from archive profile"
	);
	let mut names = Vec::new();
	for entry in fs::read_dir(&path)? {
		let name = entry?
			.file_name()
			.into_string()
			.map_err(|_not_utf8| anyhow::anyhow!("invalid companion filename"))?;
		if [
			"market-history",
			ROUTE_HISTORY_FILE,
			ROUTE_BASELINES_FILE,
			EXPEDITIONS_FILE,
		]
		.contains(&name.as_str())
		{
			continue;
		}
		ensure!(
			names.len() < 64 && names.len() < limits.max_files as usize,
			"companion file count exceeds bound"
		);
		ensure!(
			valid_companion_name(&name),
			"unexpected companion entry or unfinished publication"
		);
		names.push(name);
	}
	names.sort();
	let mut hash = Sha256::new();
	hash.update(b"edda-backup-companion-v1\0");
	hash.update((enrollment.collector_id.len() as u64).to_be_bytes());
	hash.update(enrollment.collector_id.as_bytes());
	let mut total = 0u64;
	for name in &names {
		let bytes = stored_bytes(
			&path.join(name),
			name,
			&enrollment.collector_id,
			limits,
			false,
		)?;
		total = total
			.checked_add(bytes.len() as u64)
			.context("companion byte overflow")?;
		ensure!(
			total <= limits.max_archive_bytes,
			"companion authority exceeds archive byte bound"
		);
		absorb(&mut hash, name, &bytes);
	}
	let market_history = market_history(
		&path.join("market-history"),
		&enrollment.collector_id,
		limits,
	)?;
	hash.update([u8::from(market_history.is_some())]);
	if let Some(history) = &market_history {
		total = total
			.checked_add(history.bytes)
			.context("companion byte overflow")?;
		hash.update(history.files.to_be_bytes());
		hash.update(history.bytes.to_be_bytes());
		hash.update(history.sha256.as_bytes());
	}
	let route_history_bytes = route_history(&path, &enrollment.collector_id, limits, &mut hash)?;
	let route_baselines_bytes = route_baselines(&path, limits, &mut hash)?;
	let expeditions_bytes = expeditions(&path, limits, &mut hash)?;
	total = total
		.checked_add(route_history_bytes.unwrap_or_default())
		.and_then(|total| total.checked_add(route_baselines_bytes.unwrap_or_default()))
		.and_then(|total| total.checked_add(expeditions_bytes.unwrap_or_default()))
		.context("companion byte overflow")?;
	let snapshot = Snapshot {
		version: 1,
		collector_id: enrollment.collector_id,
		files: u32::try_from(names.len())?,
		bytes: total,
		sha256: format!("{:x}", hash.finalize()),
		market_history,
		route_history_bytes,
		route_baselines_bytes,
		expeditions_bytes,
	};
	snapshot.validate(limits)?;
	Ok(Some(snapshot))
}

#[cfg(test)]
mod tests {
	use super::*;

	const CONTENT_SHA256: &str = "12268f7883aaf697f826f1a9d274355bd0d7317785b2ac658f116aa767b9be7c";
	const LATEST: &str = r#"{"snapshot":{"schema_version":1,"collector_id":"synthetic","name":"Market.json","captured_at_unix":1,"content":"{\"MarketID\":42}","sha256":"12268f7883aaf697f826f1a9d274355bd0d7317785b2ac658f116aa767b9be7c"},"received_at_unix":2,"retention":"latest_observed_version"}"#;
	const RETAINED: &str = r#"{"snapshot":{"schema_version":1,"collector_id":"synthetic","name":"Market.json","captured_at_unix":1,"content":"{\"MarketID\":42}","sha256":"12268f7883aaf697f826f1a9d274355bd0d7317785b2ac658f116aa767b9be7c"},"received_at_unix":2,"retention":"immutable_market_snapshot"}"#;

	#[test]
	fn digests_match_backups_made_before_the_rename() -> Result<()> {
		let path = std::env::temp_dir().join(format!("edd-companion-{}", uuid::Uuid::new_v4()));
		files::private_dir(&path)?;
		let temp = files::Temp { path, keep: false };
		let companion = temp.path.join("companion");
		let history = companion.join("market-history");
		files::private_dir(&companion)?;
		files::private_dir(&history)?;
		fs::write(
			temp.path.join("enrollment.json"),
			r#"{"collector_id":"synthetic","stream_id":"stream"}"#,
		)?;
		fs::write(companion.join("Market.json"), LATEST)?;
		fs::write(history.join(format!("{CONTENT_SHA256}.json")), RETAINED)?;
		let snapshot = snapshot(&temp.path, &BackupLimits::default(), None)?
			.context("missing companion snapshot")?;
		assert_eq!(
			snapshot
				.market_history
				.context("missing market history")?
				.sha256,
			"44c31e2bcb1f9465ccacc6be62ca1cc3475c88754fd488d87a3e931851f6fa14"
		);
		assert_eq!(
			snapshot.sha256,
			"aeffee6f3da559c133fc2e76625be769ac0e4b5abb2be59af54e38c904555f5b"
		);
		Ok(())
	}
}
