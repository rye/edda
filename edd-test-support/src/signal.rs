use anyhow::{Context, Result, ensure};

/// Sends a signal, for example `libc::SIGTERM`, to a child process of the test.
///
/// Pass what `Child::id` of Tokio returns. That is `None` once the child has been waited
/// for, because its process ID can then belong to another process. With a child of the
/// standard library, pass `Some(child.id())`, and only before you wait for it.
///
/// The signal goes to this process alone, not to those that it started. The function does
/// not wait for an effect.
///
/// # Errors
/// Returns an error if `child` is `None` or zero, or the system refuses to send the signal.
pub fn signal(child: Option<u32>, signal: i32) -> Result<()> {
	let pid = i32::try_from(child.context("the child has already exited")?)?;
	ensure!(pid > 0, "a child has a positive PID");
	// SAFETY: kill takes two numbers and reads no memory of this process.
	let sent = unsafe { libc::kill(pid, signal) };
	ensure!(
		sent == 0,
		"signal {signal} was not sent: {}",
		std::io::Error::last_os_error()
	);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::{os::unix::process::ExitStatusExt, process::Command};

	#[test]
	fn only_a_child_that_still_runs_gets_a_signal() -> Result<()> {
		let mut child = Command::new("sleep").arg("60").spawn()?;
		signal(Some(child.id()), libc::SIGTERM)?;
		assert_eq!(child.wait()?.signal(), Some(libc::SIGTERM));
		assert!(signal(None, libc::SIGTERM).is_err());
		// Zero would reach every process of the group that runs the tests.
		assert!(signal(Some(0), libc::SIGTERM).is_err());
		Ok(())
	}
}
