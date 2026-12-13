//! Bounded file checkpoint follows, never precedes, the authoritative DB commit.
use super::{
	Context, Deserialize, File, Path, PathBuf, Result, Serialize, encoded_bytes, ensure, ip,
};
use std::{
	io::Read,
	os::unix::fs::{MetadataExt, OpenOptionsExt},
};
const BOUND: usize = 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
	pub binding: ip::SourceRunBinding,
	pub progress: ip::RunProgress,
}
pub struct Files {
	_lock: File,
	dir: PathBuf,
	path: PathBuf,
	identity: (u64, u64),
}
impl Files {
	pub fn open(dir: &Path) -> Result<Self> {
		let dir = std::fs::canonicalize(dir)?;
		let m = std::fs::metadata(&dir)?;
		ensure!(
			m.is_dir() && m.mode() & 0o022 == 0,
			"checkpoint directory must be existing and private"
		);
		let lock_path = dir.join("source-run.lock");
		if let Ok(m) = std::fs::symlink_metadata(&lock_path) {
			ensure!(m.is_file() && m.nlink() == 1, "unsafe checkpoint lock");
		}
		let lock = std::fs::OpenOptions::new()
			.read(true)
			.write(true)
			.create(true)
			.truncate(false)
			.mode(0o600)
			.open(&lock_path)?;
		let opened = lock.metadata()?;
		let named = std::fs::symlink_metadata(&lock_path)?;
		ensure!(
			opened.is_file()
				&& named.is_file()
				&& opened.nlink() == 1
				&& (opened.dev(), opened.ino()) == (named.dev(), named.ino()),
			"checkpoint lock replaced"
		);
		fs2::FileExt::try_lock_exclusive(&lock).context("checkpoint directory in use")?;
		Ok(Self {
			_lock: lock,
			path: dir.join("source-run.json"),
			dir,
			identity: (m.dev(), m.ino()),
		})
	}
	pub fn validate(&self, binding: &ip::SourceRunBinding, db: &ip::RunProgress) -> Result<()> {
		let named = match std::fs::symlink_metadata(&self.path) {
			Ok(m) => m,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
			Err(e) => return Err(e.into()),
		};
		ensure!(
			named.is_file() && named.nlink() == 1,
			"unsafe checkpoint input"
		);
		let input = File::open(&self.path)?;
		let opened = input.metadata()?;
		ensure!(
			opened.is_file()
				&& opened.nlink() == 1
				&& opened.len() <= BOUND as u64
				&& (opened.dev(), opened.ino()) == (named.dev(), named.ino()),
			"checkpoint input replaced or oversized"
		);
		let mut bytes = Vec::new();
		input.take(BOUND as u64 + 1).read_to_end(&mut bytes)?;
		let f: Checkpoint =
			serde_json::from_value(edda_sources::parse_public_json_record(&bytes, BOUND)?)?;
		binding.can_resume(&f.binding)?;
		f.progress.accounting.validate()?;
		ensure!(
			f.progress.accounting.scanned_records <= db.accounting.scanned_records,
			"file checkpoint ahead of database"
		);
		ensure!(
			f.progress.accounting.parser_eof == f.progress.accounting.decompressor_eof,
			"file has single EOF marker"
		);
		let mut normalized = f.progress.clone();
		if db.accounting.parser_eof && !normalized.accounting.parser_eof {
			normalized.accounting.parser_eof = true;
			normalized.accounting.decompressor_eof = true;
		}
		if f.progress.accounting.scanned_records == db.accounting.scanned_records {
			ensure!(
				normalized == *db,
				"same-ordinal file checkpoint conflicts with DB beyond lagging EOF publication"
			);
		}
		let file_numbers = serde_json::to_value(&f.progress)?;
		let db_numbers = serde_json::to_value(db)?;
		for category in ["accounting", "markets"] {
			for (key, value) in file_numbers[category].as_object().unwrap() {
				if let Some(n) = value.as_u64() {
					ensure!(
						db_numbers[category][key]
							.as_u64()
							.is_some_and(|limit| n <= limit),
						"file checkpoint counter ahead of database"
					);
				}
			}
		}
		ensure!(
			!(f.progress.accounting.parser_eof || f.progress.accounting.decompressor_eof)
				|| f.progress == *db,
			"lagging file falsely claims EOF"
		);
		Ok(())
	}
	pub fn publish(
		&self,
		binding: &ip::SourceRunBinding,
		progress: &ip::RunProgress,
	) -> Result<()> {
		let m = std::fs::symlink_metadata(&self.dir)?;
		ensure!(
			m.is_dir() && (m.dev(), m.ino()) == self.identity && m.mode() & 0o022 == 0,
			"checkpoint directory replaced"
		);
		if let Ok(m) = std::fs::symlink_metadata(&self.path) {
			ensure!(
				m.is_file() && m.nlink() == 1,
				"unsafe checkpoint destination"
			);
		}
		let value = Checkpoint {
			binding: binding.clone(),
			progress: progress.clone(),
		};
		encoded_bytes(&value, BOUND)?;
		let tmp = self
			.dir
			.join(format!(".source-run.{}.pending", std::process::id()));
		let mut f = std::fs::OpenOptions::new()
			.write(true)
			.create_new(true)
			.mode(0o600)
			.open(&tmp)?;
		let result = (|| -> Result<()> {
			serde_json::to_writer(&mut f, &value)?;
			f.sync_all()?;
			std::fs::rename(&tmp, &self.path)?;
			File::open(&self.dir)?.sync_all()?;
			Ok(())
		})();
		if let (Ok(a), Ok(b)) = (f.metadata(), std::fs::symlink_metadata(&tmp))
			&& (a.dev(), a.ino()) == (b.dev(), b.ino())
		{
			let _ = std::fs::remove_file(tmp);
		}
		result
	}
}
