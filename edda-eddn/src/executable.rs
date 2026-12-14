//! Whether the file this process runs from still exists.
//!
//! macOS identifies a process by the path of its executable when it checks file
//! access again. Once the file is gone that lookup fails, and access can stay
//! refused until a new process starts. The path the process was launched with
//! does not tell: a new build or a changed symlink can make it exist again.
use std::sync::OnceLock;

/// Ask only after a refused file operation. Remember the running file at the
/// start with [`remember`]. If the system cannot tell, the file counts as
/// present.
pub(crate) fn is_gone() -> bool {
	system::is_gone(*running())
}

/// Note which file this process runs from, while it is certainly there.
pub(crate) fn remember() {
	running();
}

fn running() -> &'static Option<system::Identity> {
	static RUNNING: OnceLock<Option<system::Identity>> = OnceLock::new();
	RUNNING.get_or_init(system::identity)
}

#[cfg(target_os = "macos")]
mod system {
	use std::{
		ffi::{CStr, OsStr},
		fs,
		io::{Error, ErrorKind, Result},
		os::unix::{ffi::OsStrExt, fs::MetadataExt},
	};

	pub(super) type Identity = (u64, u64);

	/// The file at the path the kernel gives for this process: the current one
	/// after a move, and a "not found" error after the file was deleted.
	fn current() -> Result<Identity> {
		let mut path = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
		let pid = i32::try_from(std::process::id()).map_err(Error::other)?;
		// SAFETY: the buffer is writable for the given length.
		let length = unsafe {
			libc::proc_pidpath(
				pid,
				path.as_mut_ptr().cast(),
				path.len().try_into().unwrap(),
			)
		};
		if length <= 0 {
			return Err(Error::last_os_error());
		}
		let path = CStr::from_bytes_until_nul(&path).map_err(Error::other)?;
		let file = fs::metadata(OsStr::from_bytes(path.to_bytes()))?;
		Ok((file.dev(), file.ino()))
	}

	pub(super) fn identity() -> Option<Identity> {
		current().ok()
	}

	pub(super) fn is_gone(running: Option<Identity>) -> bool {
		match current() {
			// The kernel may still give the old path when another file took it.
			Ok(current) => running.is_some_and(|running| running != current),
			Err(error) => error.kind() == ErrorKind::NotFound,
		}
	}
}

#[cfg(target_os = "linux")]
mod system {
	use std::{fs, os::unix::ffi::OsStrExt};

	pub(super) type Identity = ();

	pub(super) fn identity() -> Option<Identity> {
		None
	}

	/// The kernel marks the path of a deleted file, also when a new file has
	/// the same path.
	pub(super) fn is_gone(_: Option<Identity>) -> bool {
		fs::read_link("/proc/self/exe").is_ok_and(|path| {
			path.as_os_str().as_bytes().ends_with(b" (deleted)")
				&& matches!(path.try_exists(), Ok(false))
		})
	}
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod system {
	pub(super) type Identity = ();

	pub(super) fn identity() -> Option<Identity> {
		None
	}

	pub(super) fn is_gone(_: Option<Identity>) -> bool {
		false
	}
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(crate) mod tests {
	use super::*;
	use anyhow::Result;
	use std::{
		fs,
		io::{BufRead, BufReader, Write},
		os::unix::fs::symlink,
		path::Path,
		process::{Child, Command, Stdio},
	};

	/// A copy of this test binary that runs one ignored test, in steps.
	pub(crate) struct Copy {
		pub(crate) child: Child,
		output: BufReader<std::process::ChildStdout>,
	}

	impl Copy {
		pub(crate) fn run(binary: &Path, test: &str, root: &Path) -> Result<Self> {
			let mut child = Command::new(binary)
				.args(["--exact", test, "--ignored", "--nocapture"])
				.env(ROOT, root)
				.stdin(Stdio::piped())
				.stdout(Stdio::piped())
				.stderr(fs::File::create(root.join("stderr"))?)
				.spawn()?;
			let output = BufReader::new(child.stdout.take().unwrap());
			Ok(Self { child, output })
		}
		/// The next thing the test says.
		pub(crate) fn said(&mut self) -> Result<String> {
			loop {
				let mut line = String::new();
				anyhow::ensure!(self.output.read_line(&mut line)? > 0, "the copy ended");
				if let Some((_, said)) = line.trim_end().split_once("said: ") {
					return Ok(said.into());
				}
			}
		}
		pub(crate) fn go_on(&mut self) -> Result<()> {
			Ok(self.child.stdin.as_mut().unwrap().write_all(b"\n")?)
		}
	}

	impl Drop for Copy {
		fn drop(&mut self) {
			let _ = self.child.kill();
			let _ = self.child.wait();
		}
	}

	pub(crate) const ROOT: &str = "EDDA_TEST_COPY_ROOT";

	pub(crate) fn say(text: impl std::fmt::Display) {
		println!("\nsaid: {text}");
	}

	pub(crate) fn wait() -> Result<()> {
		std::io::stdin().read_line(&mut String::new())?;
		Ok(())
	}

	#[test]
	#[ignore = "runs in a copy of the test binary"]
	fn copy_looks_for_itself() -> Result<()> {
		if std::env::var_os(ROOT).is_none() {
			return Ok(());
		}
		remember();
		say(is_gone());
		wait()?;
		say(is_gone());
		Ok(())
	}

	#[test]
	fn only_a_missing_file_counts_as_gone() -> Result<()> {
		type Change = fn(&Path) -> std::io::Result<()>;
		// Each starts from `current -> old`, with another build in `new`.
		let cases: [(&str, &str, Change, bool); 8] = [
			(
				"deleted directory",
				"old/app",
				|d| fs::remove_dir_all(d.join("old")),
				true,
			),
			(
				"new build at the same path",
				"old/app",
				|d| fs::rename(d.join("new/app"), d.join("old/app")),
				true,
			),
			(
				"directory deleted and created again",
				"old/app",
				|d| {
					fs::remove_dir_all(d.join("old"))?;
					fs::rename(d.join("new"), d.join("old"))
				},
				true,
			),
			(
				"symlink to a new build, old one deleted",
				"current/app",
				|d| {
					fs::remove_file(d.join("current"))?;
					symlink(d.join("new"), d.join("current"))?;
					fs::remove_dir_all(d.join("old"))
				},
				true,
			),
			(
				"symlink to a new build, old one kept",
				"current/app",
				|d| {
					fs::remove_file(d.join("current"))?;
					symlink(d.join("new"), d.join("current"))
				},
				false,
			),
			(
				"symlink deleted",
				"current/app",
				|d| fs::remove_file(d.join("current")),
				false,
			),
			(
				"moved file",
				"old/app",
				|d| fs::rename(d.join("old/app"), d.join("old/moved")),
				false,
			),
			(
				"moved directory",
				"old/app",
				|d| fs::rename(d.join("old"), d.join("moved")),
				false,
			),
		];
		for (name, launch, change, gone) in cases {
			let dir = tempfile::tempdir()?;
			let d = dir.path();
			for build in ["old", "new"] {
				fs::create_dir(d.join(build))?;
				fs::copy(std::env::current_exe()?, d.join(build).join("app"))?;
			}
			symlink(d.join("old"), d.join("current"))?;
			let mut copy = Copy::run(
				&d.join(launch),
				"executable::tests::copy_looks_for_itself",
				d,
			)?;
			assert_eq!(copy.said()?, "false", "{name}");
			change(d)?;
			copy.go_on()?;
			assert_eq!(copy.said()?, gone.to_string(), "{name}");
		}
		Ok(())
	}
}
