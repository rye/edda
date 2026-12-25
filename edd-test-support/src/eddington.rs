//! Locates the built `eddington` executable for process tests.
//!
//! Included with `#[path]` so test crates need no dependency on the binary
//! package. Cargo cannot export another package's binary to these tests, so
//! build it first: `cargo build -p eddington`. Nothing here runs Cargo.
use std::{env, path::PathBuf, process::Command};

/// Absolute path to the executable, for target layouts where it is not beside
/// the test's `deps` directory (such as a separate Cargo build directory).
const OVERRIDE: &str = "EDDINGTON_TEST_BINARY";

fn binary() -> PathBuf {
	if let Some(path) = env::var_os(OVERRIDE) {
		let path = PathBuf::from(path);
		assert!(
			path.is_absolute() && path.is_file(),
			"{OVERRIDE} must be the absolute path of a built eddington executable: {}",
			path.display()
		);
		return path;
	}
	let test = env::current_exe().expect("locate the running test executable");
	let path = test
		.parent()
		.and_then(|deps| deps.parent())
		.expect("test executable is inside a Cargo profile directory")
		.join(format!("eddington{}", env::consts::EXE_SUFFIX));
	assert!(
		path.is_file(),
		"{} is missing: run `cargo build -p eddington`, or set {OVERRIDE}",
		path.display()
	);
	path
}

/// Starts building an invocation of one real `eddington` subcommand.
///
/// `eddington` reads the nearest `eddington.toml` above its working directory.
/// Started in the checkout, a test would use the developer's own servers and
/// databases, so it starts in the temporary directory instead. A test that wants
/// a configuration names it or sets the directory itself.
pub(crate) fn command(subcommand: &str) -> Command {
	let mut command = Command::new(binary());
	command.arg(subcommand).current_dir(env::temp_dir());
	for prefix in ["EDDINGTON", "EDD", "EDDA"] {
		command.env_remove(format!("{prefix}_CONFIG"));
		command.env_remove(format!("{prefix}_PROFILE"));
	}
	command
}
