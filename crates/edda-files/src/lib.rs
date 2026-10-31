//! Pure filesystem publication. No copy/overwrite fallback, domain or SQL.
use std::{fs, io, path::Path};

/// Checks directory entries rather than following symlinks. This is only an
/// early diagnostic; `publish_new` enforces exclusivity atomically.
pub fn entry_absent(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Atomically rename to a previously absent entry. Every existing target,
/// including an empty directory or dangling symlink, is preserved. The caller
/// owns durability sync of the parent directory and source/target validation.
/// Unsupported platforms fail closed; callers must not substitute overwriting
/// rename/copy. Windows support needs a separate native implementation/proof.
pub fn publish_new(source: &Path, target: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let source = CString::new(source.as_os_str().as_bytes()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "publication source contains NUL",
            )
        })?;
        let target = CString::new(target.as_os_str().as_bytes()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "publication target contains NUL",
            )
        })?;
        // SAFETY: Both NUL-terminated strings remain alive for this call. The
        // kernel retains neither pointer. Exclusive flags forbid replacement.
        #[cfg(target_os = "macos")]
        let result =
            unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                target.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (source, target);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "atomic exclusive publication is not implemented on this platform",
        ))
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    struct Owned(std::path::PathBuf);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn existing_entries_and_a_target_created_after_check_are_never_replaced() {
        let root =
            std::env::temp_dir().join(format!("edda-exclusive-publish-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let _owned = Owned(root.clone());
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("marker"), b"source").unwrap();
        let target = root.join("target");
        assert!(entry_absent(&target).unwrap());
        fs::create_dir(&target).unwrap();
        assert!(publish_new(&source, &target).is_err());
        assert!(source.join("marker").exists() && !target.join("marker").exists());
        let file = root.join("file");
        fs::write(&file, b"retained").unwrap();
        assert!(publish_new(&source, &file).is_err());
        assert_eq!(fs::read(file).unwrap(), b"retained");
        let link = root.join("dangling");
        std::os::unix::fs::symlink(root.join("missing"), &link).unwrap();
        assert!(!entry_absent(&link).unwrap());
        assert!(publish_new(&source, &link).is_err());
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
        let fresh = root.join("fresh");
        publish_new(&source, &fresh).unwrap();
        assert!(!source.exists() && fresh.join("marker").exists());
    }
}
