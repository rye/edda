//! Record the base commit even when only the Windows collector is enabled.
use std::{env, fs, path::Path, process::Command};

fn main() {
	// A shared Cargo cache can switch between existing worktrees or source
	// archives with no changed timestamps. Depend on a deliberately absent
	// path so Cargo rechecks the revision on every build of this package.
	println!("cargo::rerun-if-changed=revision-always-check");
	let mut revision = None;
	let mut record = |source: &str, value: &str| {
		let sha = value.trim().to_ascii_lowercase();
		assert!(
			sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) && sha != "0".repeat(40),
			"{source} must be a full 40-digit Git commit SHA"
		);
		assert!(
			revision.as_ref().is_none_or(|known| known == &sha),
			"{source} conflicts with the other source revision information"
		);
		revision = Some(sha);
	};
	if Path::new("../.git")
		.try_exists()
		.expect("Cannot check for Git metadata")
	{
		let result = Command::new("git")
			.current_dir("..")
			.args(["rev-parse", "--verify", "HEAD^{commit}"])
			.output()
			.expect("Git is required to identify the source commit in a checkout");
		assert!(
			result.status.success(),
			"Cannot resolve Git HEAD: {}",
			String::from_utf8_lossy(&result.stderr)
		);
		record("Git HEAD", &String::from_utf8_lossy(&result.stdout));
	}
	let marker = Path::new("../SOURCE-REVISION.txt");
	if marker
		.try_exists()
		.expect("Cannot check SOURCE-REVISION.txt")
	{
		let contents = fs::read_to_string(marker).expect("Cannot read SOURCE-REVISION.txt");
		// git archive substitutes the commit in the tracked placeholder.
		if contents.trim() != "$Format:%H$" {
			record("SOURCE-REVISION.txt", &contents);
		}
	}
	if let Some(value) = env::var_os("EDDINGTON_GIT_SHA") {
		record("EDDINGTON_GIT_SHA", &value.to_string_lossy());
	}
	let sha = revision.expect(
		"Missing source commit. Build a Git checkout or provide the full SHA via EDDINGTON_GIT_SHA or SOURCE-REVISION.txt",
	);
	println!("cargo::rustc-env=EDDINGTON_BUILD_SHA={sha}");
}
