//! How much memory this process can still get.

/// `None` if the system does not say.
#[cfg(target_os = "linux")]
pub(crate) fn available() -> Option<u64> {
	use std::{fs::read_to_string, path::Path};
	let system = linux::available(&read_to_string("/proc/meminfo").ok()?)?;
	let groups = read_to_string("/proc/self/cgroup").unwrap_or_default();
	let limit = linux::group(&groups).and_then(|group| {
		// Every group above has a limit of its own.
		Path::new(group)
			.ancestors()
			.filter_map(|group| {
				let group = group.strip_prefix("/").unwrap_or(group);
				let limit = Path::new("/sys/fs/cgroup").join(group).join("memory.max");
				read_to_string(limit).ok()?.trim().parse().ok()
			})
			.min()
	});
	Some(limit.map_or(system, |limit: u64| limit.min(system)))
}

#[cfg(any(target_os = "linux", test))]
mod linux {
	/// From the text of `/proc/meminfo`.
	pub(super) fn available(text: &str) -> Option<u64> {
		let line = text
			.lines()
			.find_map(|line| line.strip_prefix("MemAvailable:"))?;
		let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
		kib.checked_mul(1024)
	}

	/// The control group of version 2 from the text of `/proc/self/cgroup`.
	#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "Linux only"))]
	pub(super) fn group(text: &str) -> Option<&str> {
		text.lines().find_map(|line| line.strip_prefix("0::"))
	}
}

#[cfg(target_os = "macos")]
pub(crate) fn available() -> Option<u64> {
	fn number<T: Default>(name: &std::ffi::CStr) -> Option<T> {
		let mut value = T::default();
		let mut size = size_of::<T>();
		// SAFETY: the name ends with a zero byte, and `value` has room for `size` bytes. The
		// callers ask for plain integers.
		let failed = unsafe {
			libc::sysctlbyname(
				name.as_ptr(),
				(&raw mut value).cast(),
				&raw mut size,
				std::ptr::null_mut(),
				0,
			)
		};
		(failed == 0 && size == size_of::<T>()).then_some(value)
	}
	let all: u64 = number(c"hw.memsize")?;
	let percent: u32 = number(c"kern.memorystatus_level")?;
	Some(all / 100 * u64::from(percent.min(100)))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn available() -> Option<u64> {
	None
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_available_memory_is_what_the_system_says() {
		let text = "MemTotal:        4005180 kB\nMemFree:          190112 kB\nMemAvailable:    2951020 kB\n";
		assert_eq!(linux::available(text), Some(2_951_020 * 1024));
		assert_eq!(linux::available("MemFree: 1 kB\n"), None);
		if cfg!(any(target_os = "linux", target_os = "macos")) {
			assert!(available().is_some_and(|bytes| bytes > 0));
		}
	}
}
