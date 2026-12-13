//! Shared test-only retained-report authentication. Never follows report source paths.
use super::*;
use std::{
	fs::{self, Metadata, OpenOptions},
	io::Read,
	os::unix::fs::{MetadataExt, OpenOptionsExt},
	path::Path,
	time::{Duration, Instant},
};
const REPORT: &str = "/Users/kristofer/.t3/worktrees/edda/tiered-galaxy-v1-integrate/.edda/tiered-v1/preflight-5e9bc46.json";
pub const REPORT_SHA: &str = "a0f58abe2382834f083eea6147ea3df2f74b1049f9e4814e748273d281cfa0aa";
fn identity(m: &Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
	(
		m.dev(),
		m.ino(),
		m.len(),
		m.mtime(),
		m.mtime_nsec(),
		m.ctime(),
		m.ctime_nsec(),
	)
}
/// # Errors
/// Returns an error if the report or its provenance fails validation.
pub fn authenticated_headers(path: &Path) -> Result<report::Samples> {
	Ok(authenticated_headers_timed(path)?.0)
}
/// Authentication includes path/type/identity/bounded read/SHA admission;
/// validation includes all shared report checks and header projection work.
/// Returns (samples, authentication duration, validation duration). The legacy
/// samples-only port discards both optional timing values without changing data.
///
/// # Errors
/// Returns an error if the report or its provenance fails validation.
pub fn authenticated_headers_timed(path: &Path) -> Result<(report::Samples, Duration, Duration)> {
	let start = Instant::now();
	ensure!(
		path.as_os_str() == std::ffi::OsStr::new(REPORT),
		"retained report path refused"
	);
	let bytes = read_authenticated(path, REPORT_SHA)?;
	let authentication = start.elapsed();
	let start = Instant::now();
	let samples = report::validate_headers_only(&bytes, 10000)?;
	ensure!(
		samples.whole.is_empty() && samples.headers.len() == 10000,
		"report header target refused"
	);
	ensure!(
		samples.summary["selection_policy"] == "HashRanked"
			&& samples.summary["index_exclusions"]["excluded_size_or_zero_allowance"] == 0,
		"report selection refused"
	);
	Ok((samples, authentication, start.elapsed()))
}

fn read_authenticated(path: &Path, expected_sha: &str) -> Result<Vec<u8>> {
	read_authenticated_checked(path, expected_sha, || Ok(()))
}
fn read_authenticated_checked(
	path: &Path,
	expected_sha: &str,
	after_open: impl FnOnce() -> Result<()>,
) -> Result<Vec<u8>> {
	let before = fs::symlink_metadata(path)?;
	ensure!(
		before.file_type().is_file() && before.len() <= report::MAX_REPORT as u64,
		"report type/size refused"
	);
	let file = OpenOptions::new()
		.read(true)
		.custom_flags(libc::O_NOFOLLOW)
		.open(path)?;
	ensure!(
		identity(&file.metadata()?) == identity(&before),
		"report changed at open"
	);
	after_open()?;
	let mut bytes = Vec::new();
	(&file)
		.take(report::MAX_REPORT as u64 + 1)
		.read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() <= report::MAX_REPORT && bytes.len() as u64 == before.len(),
		"report read bound"
	);
	ensure!(
		identity(&file.metadata()?) == identity(&before)
			&& identity(&fs::symlink_metadata(path)?) == identity(&before),
		"report changed during read"
	);
	ensure!(
		format!("{:x}", Sha256::digest(&bytes)) == expected_sha,
		"report SHA refused"
	);
	Ok(bytes)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::{io::Write, os::unix::fs::symlink};
	#[test]
	fn owned_report_authentication_refuses_paths_hash_types_bounds_and_changes() -> Result<()> {
		let owned = tempfile::tempdir()?;
		let path = owned.path().join("generated-report.json");
		let content = br#"{"synthetic":true,"source":"/never/follow/this/path"}"#;
		fs::write(&path, content)?;
		let hash = format!("{:x}", Sha256::digest(content));
		ensure!(
			read_authenticated(&path, &hash)? == content,
			"exact byte authentication"
		);
		let hardlink = owned.path().join("intended-hardlink");
		fs::hard_link(&path, &hardlink)?;
		ensure!(
			read_authenticated(&hardlink, &hash)? == content,
			"hardlink authentication"
		);
		ensure!(
			authenticated_headers(&path).is_err(),
			"unpinned path admitted"
		);
		ensure!(
			read_authenticated(&path, &"0".repeat(64)).is_err(),
			"wrong SHA admitted"
		);
		let link = owned.path().join("symlink");
		symlink(&path, &link)?;
		ensure!(
			read_authenticated(&link, &hash).is_err(),
			"symlink admitted"
		);
		ensure!(
			read_authenticated(owned.path(), &hash).is_err(),
			"directory admitted"
		);
		let oversized = owned.path().join("oversized");
		fs::File::create(&oversized)?.set_len(report::MAX_REPORT as u64 + 1)?;
		ensure!(
			read_authenticated(&oversized, &hash).is_err(),
			"oversized input admitted"
		);
		ensure!(
			read_authenticated_checked(&path, &hash, || {
				OpenOptions::new()
					.append(true)
					.open(&path)?
					.write_all(b" ")?;
				Ok(())
			})
			.is_err(),
			"concurrent descriptor change admitted"
		);
		fs::write(&path, content)?;
		ensure!(
			read_authenticated_checked(&path, &hash, || {
				fs::rename(&path, owned.path().join("old-generation"))?;
				fs::write(&path, content)?;
				Ok(())
			})
			.is_err(),
			"pathname replacement admitted"
		);
		// Authentication alone does not make these generated bytes a valid report.
		ensure!(
			report::validate_headers_only(content, 10000).is_err(),
			"incompatible report admitted"
		);
		Ok(())
	}
	#[test]
	fn retained_pin_and_header_limit_are_fixed_before_external_io() -> Result<()> {
		ensure!(
			REPORT_SHA == "a0f58abe2382834f083eea6147ea3df2f74b1049f9e4814e748273d281cfa0aa",
			"report pin changed"
		);
		ensure!(
			report::validate_headers_only(b"{}", 0).is_err(),
			"zero header limit"
		);
		ensure!(
			report::validate_headers_only(b"{}", 10001).is_err(),
			"large header limit"
		);
		ensure!(
			authenticated_headers(Path::new("/unapproved/report")).is_err(),
			"wrong path admitted"
		);
		ensure!(
			authenticated_headers(Path::new(&REPORT.replace("/.edda/", "/./.edda/"))).is_err(),
			"lexical path alias admitted"
		);
		Ok(())
	}
}
