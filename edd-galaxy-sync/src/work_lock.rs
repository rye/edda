//! The locks of a sync root that a command holds while it does something heavy.
use anyhow::Result;
use edd_eddn::storage::{contended, lock, lock_waiting};
use std::{fs::File, path::Path, time::Duration};

const NAMES: [&str; 4] = [
	"import.lock",
	"reconcile.lock",
	"download.lock",
	"gap-fill.lock",
];
/// Longer than [`is_any_held`] can have one of them.
const PATIENCE: Duration = Duration::from_millis(500);

/// Takes one for the time that the work takes.
pub(crate) fn take(root: &Path, name: &str) -> Result<File> {
	debug_assert!(NAMES.contains(&name), "{name}");
	lock_waiting(root, name, PATIENCE)
}

/// Whether another process works. The only way to know is to have each lock for a moment,
/// which [`take`] waits for.
pub(crate) fn is_any_held(root: &Path) -> bool {
	NAMES
		.iter()
		.any(|name| lock(root, name).is_err_and(|error| contended(&error)))
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Instant;

	#[test]
	fn a_look_at_the_locks_does_not_refuse_the_work() -> Result<()> {
		let dir = tempfile::tempdir()?;
		let root = dir.path();
		assert!(!is_any_held(root));
		let looking = lock(root, "import.lock")?;
		let ends = std::thread::spawn(move || {
			std::thread::sleep(Duration::from_millis(60));
			drop(looking);
		});
		let working = take(root, "import.lock")?;
		ends.join().expect("the look ends");
		assert!(is_any_held(root));
		// Work of another process is still refused, soon.
		let started = Instant::now();
		assert!(take(root, "import.lock").is_err_and(|error| contended(&error)));
		assert!(started.elapsed() < Duration::from_secs(5));
		drop(working);
		assert!(!is_any_held(root));
		Ok(())
	}
}
