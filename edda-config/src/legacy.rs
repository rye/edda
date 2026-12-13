use super::{
	CONFIG_SIZE_LIMIT, is_config_path_flag, parse_config_table, read_config_text, read_table,
};
use anyhow::{Context, Result, ensure};
use std::{
	fs,
	io::{self, Write},
	path::{Component, Path, PathBuf},
};
use toml_edit::{DocumentMut, Value};

const CONFIG_LABEL: &str = "TOML configuration";

pub(super) fn read_app_config(
	application: &str,
	directory: &Path,
	mut messages: Option<&mut dyn Write>,
) -> Result<(PathBuf, toml::Table)> {
	let new = directory.join(application).join("config.toml");
	let old = directory.join("apps").join(application).join("config.toml");
	let metadata = match fs::symlink_metadata(&old) {
		Ok(metadata) if metadata.is_file() || metadata.is_symlink() => metadata,
		Ok(_) => return read_current(new),
		Err(error)
			if matches!(
				error.kind(),
				io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
			) =>
		{
			return read_current(new);
		}
		Err(error) => return Err(error).context("cannot inspect legacy configuration"),
	};
	if metadata.is_symlink() && !old.is_file() {
		return read_current(new);
	}
	let source = match read_config_text(&old, CONFIG_LABEL) {
		Err(error) if is_missing(&error) && new.is_file() => return read_current(new),
		result => result?,
	};
	let original = parse_config_table(&source, CONFIG_LABEL)?;
	if metadata.is_symlink() {
		if let Some(messages) = messages {
			let command = manual_move_command(&old, &new);
			warn_once(
				&old,
				messages,
				format_args!(
					"using configuration {} in place because it is a symlink. Adjust the link target and relative config paths for the destination before running: {command}",
					old.display(),
				),
			);
		}
		return Ok((old, original));
	}
	if let Some(reason) = destination_symlink(&new) {
		if let Some(messages) = messages {
			warn_move(&old, &new, messages, format_args!("{reason}"));
		}
		return Ok((old, original));
	}

	let prefix = Path::new("..").join("apps").join(application);
	let rewritten = rewrite_config(&source, &prefix);
	if let Some(settings) = reconcile_copy(
		&old,
		&new,
		&source,
		rewritten.as_deref().ok(),
		&mut messages,
	)? {
		return Ok((new, settings));
	}
	let Some(writer) = messages else {
		return Ok((old, original));
	};
	let result = (|| {
		let updated = rewritten
			.as_ref()
			.map_err(|error| anyhow::anyhow!("{error:#}"))?;
		let settings = parse_config_table(updated, CONFIG_LABEL)?;
		let staged = stage_config(&old, &new, &prefix, metadata.permissions(), updated)?;
		publish_config(staged, &old, &new, &source)?;
		Ok::<_, anyhow::Error>(settings)
	})();
	match result {
		Ok(settings) => {
			let _ = writeln!(
				writer,
				"Moved configuration {} to {} and rewrote relative paths for the new location",
				old.display(),
				new.display(),
			);
			Ok((new, settings))
		}
		Err(error) => {
			if let Some(settings) = reconcile_copy(
				&old,
				&new,
				&source,
				rewritten.as_deref().ok(),
				&mut Some(&mut *writer),
			)? {
				return Ok((new, settings));
			}
			warn_move(&old, &new, writer, format_args!("{error:#}"));
			Ok((old, original))
		}
	}
}

fn destination_symlink(new: &Path) -> Option<&'static str> {
	let is_symlink = |path| fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink());
	if is_symlink(new.parent().expect("app config has a parent directory")) {
		Some("the destination directory is a symlink")
	} else if is_symlink(new) {
		Some("the destination config is a symlink")
	} else {
		None
	}
}

fn is_missing(error: &anyhow::Error) -> bool {
	error
		.downcast_ref::<io::Error>()
		.is_some_and(|error| error.kind() == io::ErrorKind::NotFound)
}

fn read_current(path: PathBuf) -> Result<(PathBuf, toml::Table)> {
	let settings = if path.try_exists()? {
		read_table(&path, CONFIG_LABEL)?
	} else {
		toml::Table::new()
	};
	Ok((path, settings))
}

fn reconcile_copy(
	old: &Path,
	new: &Path,
	source: &str,
	rewritten: Option<&str>,
	messages: &mut Option<&mut dyn Write>,
) -> Result<Option<toml::Table>> {
	if !new.is_file() || destination_symlink(new).is_some() {
		return Ok(None);
	}
	let current = match read_config_text(new, CONFIG_LABEL) {
		Err(error) if is_missing(&error) => return Ok(None),
		result => result.with_context(|| conflict_message(old, new))?,
	};
	ensure!(
		current == source || rewritten == Some(current.as_str()),
		"{}",
		conflict_message(old, new),
	);
	let settings = parse_config_table(&current, CONFIG_LABEL)?;
	if let Some(messages) = messages {
		let cleanup = (|| {
			ensure!(
				config_directory(old)? != config_directory(new)?,
				"both paths name the same configuration file"
			);
			sync_parent(new)?;
			remove_old(old, source)
		})();
		match cleanup {
			Ok(true) => {
				let _ = writeln!(
					messages,
					"Using matching configuration {} and removed duplicate {}",
					new.display(),
					old.display()
				);
			}
			Ok(false) => {}
			Err(error) => warn_once(
				old,
				*messages,
				format_args!(
					"using matching configuration {} and keeping {} because duplicate cleanup failed ({error:#})",
					new.display(),
					old.display(),
				),
			),
		}
	}
	Ok(Some(settings))
}

fn conflict_message(old: &Path, new: &Path) -> String {
	format!(
		"Configuration files conflict at {} and {}. Remove {} after merging any changes into {}.",
		old.display(),
		new.display(),
		old.display(),
		new.display(),
	)
}

fn warn_move(old: &Path, new: &Path, messages: &mut dyn Write, reason: std::fmt::Arguments<'_>) {
	let command = manual_move_command(old, new);
	warn_once(
		old,
		messages,
		format_args!(
			"using configuration {} in place because the move to {} failed ({reason}). Use a regular, writable destination directory and an unused destination filename. Rebase relative paths before running: {command}",
			old.display(),
			new.display(),
		),
	);
}

fn warn_once(path: &Path, messages: &mut dyn Write, warning: std::fmt::Arguments<'_>) {
	static WARNED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
	let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
	let mut warned = WARNED
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	if !warned.contains(&path) {
		warned.push(path);
		drop(warned);
		let _ = writeln!(messages, "Warning: {warning}");
	}
}

fn rewrite_config(source: &str, prefix: &Path) -> Result<String> {
	let mut document: DocumentMut = source
		.parse()
		.map_err(|_| anyhow::anyhow!("cannot edit TOML configuration"))?;
	for (key, item) in document.iter_mut() {
		if is_config_path_flag(&key.get().replace('_', "-"))
			&& let Some(value) = item.as_value_mut()
		{
			// config_args joins array elements with commas before resolving the path.
			match value {
				Value::Array(array) => {
					if let Some(first) = array.get_mut(0).filter(|first| first.is_str()) {
						rebase(first, prefix)?;
					}
				}
				_ => rebase(value, prefix)?,
			}
		}
	}
	let updated = document.to_string();
	ensure!(
		updated.len() <= CONFIG_SIZE_LIMIT,
		"rewritten configuration exceeds 64 KiB"
	);
	Ok(updated)
}

fn stage_config(
	old: &Path,
	new: &Path,
	prefix: &Path,
	permissions: fs::Permissions,
	updated: &str,
) -> Result<tempfile::NamedTempFile> {
	let parent = new.parent().expect("app config has a parent directory");
	fs::create_dir_all(parent)?;
	ensure!(
		!fs::symlink_metadata(parent)?.is_symlink(),
		"destination directory {} is a symlink",
		parent.display(),
	);
	// Directory aliases can change what the rebased path resolves to.
	let rebased_dir = fs::canonicalize(parent.join(prefix))
		.context("destination cannot resolve the old configuration directory")?;
	ensure!(
		rebased_dir == config_directory(old)?,
		"destination cannot resolve the old configuration directory",
	);
	let mut temp = tempfile::Builder::new()
		.prefix(".config.toml.migrating-")
		.tempfile_in(parent)?;
	temp.write_all(updated.as_bytes())?;
	#[cfg(unix)]
	temp.as_file().set_permissions(permissions)?;
	#[cfg(not(unix))]
	let _ = permissions;
	temp.as_file().sync_all()?;
	Ok(temp)
}

fn config_directory(path: &Path) -> io::Result<PathBuf> {
	fs::canonicalize(path.parent().expect("app config has a parent directory"))
}

fn publish_config(
	temp: tempfile::NamedTempFile,
	old: &Path,
	new: &Path,
	source: &str,
) -> Result<()> {
	drop(temp.persist_noclobber(new).map_err(|error| error.error)?);
	if let Err(error) = sync_parent(new).and_then(|()| remove_old(old, source)) {
		fs::remove_file(new).context("cannot roll back the new configuration file")?;
		return Err(error);
	}
	Ok(())
}

fn remove_old(old: &Path, source: &str) -> Result<bool> {
	let removed = (|| {
		ensure!(
			fs::symlink_metadata(old)?.is_file(),
			"old configuration changed type during migration"
		);
		ensure!(
			read_config_text(old, CONFIG_LABEL)? == source,
			"old configuration changed during migration"
		);
		fs::remove_file(old)?;
		Ok(())
	})();
	match removed {
		Ok(()) => Ok(true),
		Err(error) if is_missing(&error) => Ok(false),
		Err(error) => Err(error).context("cannot remove the old configuration file"),
	}
}

fn sync_parent(_new: &Path) -> Result<()> {
	#[cfg(unix)]
	fs::File::open(_new.parent().expect("app config has a parent directory"))
		.and_then(|directory| directory.sync_all())
		.context("cannot sync the new configuration directory")?;
	Ok(())
}

fn rebase(value: &mut Value, prefix: &Path) -> Result<()> {
	let text = match value {
		Value::String(text) => text.value().clone(),
		Value::Integer(number) => number.value().to_string(),
		_ => return Ok(()),
	};
	let path = Path::new(&text);
	// Root-relative and drive-relative Windows paths also replace the base
	// when joined, so the move within this checkout leaves them unchanged.
	if path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))) {
		return Ok(());
	}
	let path = prefix.join(path);
	let rebased = path.to_str().context("rewritten path must be UTF-8")?;
	let literal = matches!(value, Value::String(text) if text.as_repr()
		.and_then(|repr| repr.as_raw().as_str())
		.is_some_and(|raw| raw.starts_with('\'')));
	#[cfg(windows)]
	let rebased = rebased.replace(std::path::is_separator, std::path::MAIN_SEPARATOR_STR);
	#[cfg(windows)]
	let rebased = rebased.as_str();
	let mut replacement = if literal {
		format!("'{rebased}'")
			.parse()
			.unwrap_or_else(|_| Value::from(rebased))
	} else {
		Value::from(rebased)
	};
	*replacement.decor_mut() = value.decor().clone();
	*value = replacement;
	Ok(())
}

fn manual_move_command(old: &Path, new: &Path) -> String {
	if cfg!(windows) {
		let quote = |path: &Path| path.to_string_lossy().replace('\'', "''");
		format!(
			"Move-Item -LiteralPath '{}' -Destination '{}'",
			quote(old),
			quote(new)
		)
	} else {
		let quote = |path: &Path| path.to_string_lossy().replace('\'', "'\\''");
		format!("mv -- '{}' '{}'", quote(old), quote(new))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const APP: &str = "edda-collector";
	const SOURCE: &str = "# collector\ntoken_file = 'credential.token'\n";

	fn fixture() -> Result<(tempfile::TempDir, PathBuf, PathBuf)> {
		let directory = tempfile::tempdir()?;
		let old = directory.path().join("apps").join(APP).join("config.toml");
		let new = directory.path().join(APP).join("config.toml");
		fs::create_dir_all(old.parent().unwrap())?;
		fs::write(&old, SOURCE)?;
		Ok((directory, old, new))
	}

	fn prefix() -> PathBuf {
		Path::new("..").join("apps").join(APP)
	}

	#[test]
	fn reuses_identical_and_already_rebased_copies() -> Result<()> {
		for copy in [SOURCE.to_owned(), rewrite_config(SOURCE, &prefix())?] {
			let (directory, old, new) = fixture()?;
			fs::create_dir(new.parent().unwrap())?;
			fs::write(&new, &copy)?;
			let mut messages = Vec::new();
			let (path, settings) = read_app_config(APP, directory.path(), Some(&mut messages))?;
			assert_eq!(path, new);
			assert_eq!(settings, parse_config_table(&copy, CONFIG_LABEL)?);
			assert_eq!(fs::read_to_string(&new)?, copy);
			assert!(!old.exists());
			assert!(String::from_utf8(messages)?.contains("removed duplicate"));
		}
		Ok(())
	}

	#[test]
	fn publishing_never_overwrites_a_destination_created_after_staging() -> Result<()> {
		let (directory, old, new) = fixture()?;
		let rewritten = rewrite_config(SOURCE, &prefix())?;
		let staged = stage_config(
			&old,
			&new,
			&prefix(),
			fs::metadata(&old)?.permissions(),
			&rewritten,
		)?;
		fs::write(&new, "token_file = 'other.token'\n")?;
		assert!(publish_config(staged, &old, &new, SOURCE).is_err());
		assert_eq!(fs::read_to_string(&new)?, "token_file = 'other.token'\n");
		assert_eq!(fs::read_to_string(&old)?, SOURCE);
		let error = read_app_config(APP, directory.path(), Some(&mut Vec::new())).unwrap_err();
		assert!(error.to_string().contains("after merging any changes into"));
		Ok(())
	}

	#[test]
	fn rolls_back_when_the_old_path_cannot_be_removed() -> Result<()> {
		let (_directory, old, new) = fixture()?;
		let staged = stage_config(
			&old,
			&new,
			&prefix(),
			fs::metadata(&old)?.permissions(),
			SOURCE,
		)?;
		// Simulate the source changing type between staging and publication.
		fs::remove_file(&old)?;
		fs::create_dir(&old)?;
		fs::write(old.join("preserved"), SOURCE)?;
		let error = publish_config(staged, &old, &new, SOURCE).unwrap_err();
		assert_eq!(
			error.to_string(),
			"cannot remove the old configuration file"
		);
		assert_eq!(fs::read_to_string(old.join("preserved"))?, SOURCE);
		assert!(!new.exists());
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn rolls_back_and_reads_old_file_when_its_directory_is_read_only() -> Result<()> {
		use std::os::unix::fs::PermissionsExt;
		let (directory, old, new) = fixture()?;
		let parent = old.parent().unwrap();
		let permissions = fs::metadata(parent)?.permissions();
		fs::set_permissions(parent, fs::Permissions::from_mode(0o555))?;
		// The portable rollback fixture covers privileged runners.
		let mut messages = Vec::new();
		let result = if tempfile::NamedTempFile::new_in(parent).is_err() {
			Some(read_app_config(APP, directory.path(), Some(&mut messages)))
		} else {
			None
		};
		fs::set_permissions(parent, permissions)?;
		if let Some(result) = result {
			assert_eq!(result?.0, old);
			assert_eq!(fs::read_to_string(&old)?, SOURCE);
			assert!(!new.exists());
			assert!(
				String::from_utf8(messages)?.contains("cannot remove the old configuration file")
			);
		}
		Ok(())
	}

	#[test]
	fn rewrites_array_integer_and_basic_string_paths() -> Result<()> {
		let source = "array_dir = ['one', 'two'] # array\ninteger_file = 42 # integer\nbasic_dir = \"data/nested\" # basic string\n";
		let rewritten = rewrite_config(source, &prefix())?;
		let settings = parse_config_table(&rewritten, CONFIG_LABEL)?;
		let array = settings["array_dir"].as_array().unwrap();
		assert_eq!(Path::new(array[0].as_str().unwrap()), prefix().join("one"));
		assert_eq!(array[1].as_str(), Some("two"));
		assert_eq!(
			Path::new(settings["integer_file"].as_str().unwrap()),
			prefix().join("42")
		);
		assert_eq!(
			Path::new(settings["basic_dir"].as_str().unwrap()),
			prefix().join("data").join("nested")
		);
		for comment in ["# array", "# integer", "# basic string"] {
			assert!(rewritten.contains(comment));
		}
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn keeps_absolute_and_rebases_relative_literal_paths() -> Result<()> {
		let source = "absolute_dir = '/data/nested'\nrelative_dir = 'data/nested'\n";
		let rewritten = rewrite_config(source, &prefix())?;
		assert_eq!(
			rewritten,
			"absolute_dir = '/data/nested'\nrelative_dir = '../apps/edda-collector/data/nested'\n"
		);
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn leaves_a_dangling_destination_symlink_intact() -> Result<()> {
		use std::os::unix::fs::symlink;
		let (directory, old, new) = fixture()?;
		fs::create_dir(new.parent().unwrap())?;
		let missing = directory.path().join("missing.toml");
		symlink(&missing, &new)?;
		let mut messages = Vec::new();
		assert_eq!(
			read_app_config(APP, directory.path(), Some(&mut messages))?.0,
			old
		);
		assert_eq!(fs::read_link(&new)?, missing);
		assert_eq!(fs::read_to_string(&old)?, SOURCE);
		assert!(String::from_utf8(messages)?.contains("the destination config is a symlink"));
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn leaves_a_symlinked_destination_directory_intact() -> Result<()> {
		use std::os::unix::fs::symlink;
		let (directory, old, new) = fixture()?;
		let target = old.parent().unwrap();
		symlink(target, new.parent().unwrap())?;
		let mut messages = Vec::new();
		assert_eq!(
			read_app_config(APP, directory.path(), Some(&mut messages))?.0,
			old
		);
		assert_eq!(fs::read_link(new.parent().unwrap())?, target);
		assert_eq!(fs::read_to_string(&old)?, SOURCE);
		assert!(String::from_utf8(messages)?.contains("the destination directory is a symlink"));
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn preserves_a_symlinked_source_and_warns_once() -> Result<()> {
		use std::os::unix::fs::symlink;
		let (directory, old, new) = fixture()?;
		let target = old.with_file_name("linked.toml");
		fs::rename(&old, &target)?;
		symlink("linked.toml", &old)?;
		let mut messages = Vec::new();
		let (path, first) = read_app_config(APP, directory.path(), Some(&mut messages))?;
		fs::write(&target, "token_file = 'edited.token'\n")?;
		let (again, second) = read_app_config(APP, directory.path(), Some(&mut messages))?;
		assert_eq!(path, old);
		assert_eq!(again, old);
		assert_ne!(first, second);
		assert_eq!(fs::read_link(&old)?, Path::new("linked.toml"));
		assert!(!new.exists());
		let warning = String::from_utf8(messages)?;
		assert_eq!(warning.lines().count(), 1);
		assert!(warning.contains("because it is a symlink"));
		assert!(warning.contains(&manual_move_command(&old, &new)));
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn preserves_the_original_permissions() -> Result<()> {
		use std::os::unix::fs::PermissionsExt;
		let (directory, old, new) = fixture()?;
		fs::set_permissions(&old, fs::Permissions::from_mode(0o640))?;
		let mut messages = Vec::new();
		assert_eq!(
			read_app_config(APP, directory.path(), Some(&mut messages))?.0,
			new
		);
		assert_eq!(fs::metadata(&new)?.permissions().mode() & 0o777, 0o640);
		assert!(String::from_utf8(messages)?.contains("rewrote relative paths"));
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn reads_in_place_and_warns_when_destination_is_unwritable() -> Result<()> {
		use std::os::unix::fs::PermissionsExt;

		let directory = tempfile::tempdir()?;
		let root = directory.path();
		let app = "edda-collector";
		let old_dir = root.join("apps").join(app);
		let new_dir = root.join(app);
		fs::create_dir_all(&old_dir)?;
		fs::create_dir(&new_dir)?;
		let old = old_dir.join("config.toml");
		let new = new_dir.join("config.toml");
		let source = "# existing configuration\ntoken_file = 'collector.token'\n";
		fs::write(&old, source)?;

		let permissions = fs::metadata(&new_dir)?.permissions();
		fs::set_permissions(&new_dir, fs::Permissions::from_mode(0o555))?;
		// A privileged runner can write through Unix mode bits. Give it a
		// blocked destination as well so it still exercises the fallback.
		let blocked = tempfile::NamedTempFile::new_in(&new_dir).is_ok();
		if blocked {
			fs::set_permissions(&new_dir, permissions.clone())?;
			fs::remove_dir(&new_dir)?;
			fs::write(&new_dir, "destination blocked")?;
		}
		let mut messages = Vec::new();
		let result = read_app_config(app, root, Some(&mut messages));
		let repeated = read_app_config(app, root, Some(&mut messages));
		if !blocked {
			fs::set_permissions(&new_dir, permissions)?;
		}
		let (path, settings) = result?;
		assert_eq!(repeated?, (path.clone(), settings.clone()));
		assert_eq!(path, old);
		assert_eq!(settings["token_file"].as_str(), Some("collector.token"));
		assert_eq!(fs::read_to_string(&old)?, source);
		assert!(!new.exists());
		let warning = String::from_utf8(messages)?;
		assert_eq!(warning.lines().count(), 1);
		assert!(warning.starts_with("Warning:"));
		assert!(warning.contains(&manual_move_command(&old, &new)));
		Ok(())
	}

	#[cfg(windows)]
	#[test]
	fn keeps_windows_literal_backslashes() -> Result<()> {
		let prefix = Path::new("..").join("apps").join("edda-collector");
		for path in [
			r"C:\Users\collector\token",
			r"\\host\share\token",
			r"C:token",
			r"\token",
		] {
			let literal = format!("'{path}'");
			let mut value = literal.parse::<Value>()?;
			rebase(&mut value, &prefix)?;
			assert_eq!(value.to_string(), literal);
		}
		for input in [r"'data\collector.token'", "'data/collector.token'"] {
			let mut value = input.parse::<Value>()?;
			rebase(&mut value, &prefix)?;
			assert_eq!(
				value.to_string(),
				r"'..\apps\edda-collector\data\collector.token'"
			);
		}
		Ok(())
	}
}
