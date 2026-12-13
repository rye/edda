use super::{
	CONFIG_SIZE_LIMIT, is_config_path_flag, parse_config_table, read_config_text, read_table,
};
use anyhow::{Context, Result, bail, ensure};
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
	mut messages: impl Write,
) -> Result<(PathBuf, toml::Table)> {
	let new = directory.join(application).join("config.toml");
	let old = directory.join("apps").join(application).join("config.toml");
	if !old.is_file() {
		return read_current(new);
	}
	check_conflict(&old, &new)?;
	let source = match read_config_text(&old, CONFIG_LABEL) {
		Err(_) if !old.is_file() && new.is_file() => return read_current(new),
		result => result?,
	};
	let original = parse_config_table(&source, CONFIG_LABEL)?;
	let prefix = Path::new("..").join("apps").join(application);
	match move_config(&old, &new, &prefix, &source) {
		Ok(settings) => {
			let _ = writeln!(
				messages,
				"Moved configuration {} to {}",
				old.display(),
				new.display()
			);
			Ok((new, settings))
		}
		Err(error) => {
			check_conflict(&old, &new)?;
			if new.is_file() {
				return read_current(new);
			}
			let command = manual_move_command(&old, &new);
			let _ = writeln!(
				messages,
				"Warning: using configuration {} in place because the move to {} failed ({error:#}). When writable, rebase relative paths for the destination before running: {command}",
				old.display(),
				new.display(),
			);
			Ok((old, original))
		}
	}
}

fn read_current(path: PathBuf) -> Result<(PathBuf, toml::Table)> {
	let settings = if path.try_exists()? {
		read_table(&path, CONFIG_LABEL)?
	} else {
		toml::Table::new()
	};
	Ok((path, settings))
}

fn check_conflict(old: &Path, new: &Path) -> Result<()> {
	if old.is_file() && new.is_file() {
		bail!(
			"Configuration files exist at both {} and {}",
			old.display(),
			new.display()
		);
	}
	Ok(())
}

fn move_config(old: &Path, new: &Path, prefix: &Path, source: &str) -> Result<toml::Table> {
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
	let settings = parse_config_table(&updated, CONFIG_LABEL)?;
	let parent = new.parent().expect("app config has a parent directory");
	fs::create_dir_all(parent)?;
	// A symlinked destination directory may change what `..` resolves to.
	ensure!(
		fs::canonicalize(parent.join(prefix))?
			== fs::canonicalize(old.parent().expect("old config has a parent directory"))?,
		"destination cannot resolve the old configuration directory"
	);
	let mut temp = tempfile::NamedTempFile::new_in(parent)?;
	temp.write_all(updated.as_bytes())?;
	temp.as_file().sync_all()?;
	drop(temp.persist_noclobber(new).map_err(|error| error.error)?);
	if let Err(error) = fs::remove_file(old)
		&& error.kind() != io::ErrorKind::NotFound
	{
		fs::remove_file(new).context("cannot roll back the new configuration file")?;
		return Err(error).context("cannot remove the old configuration file");
	}
	Ok(settings)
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
		let result = read_app_config(app, root, &mut messages);
		if !blocked {
			fs::set_permissions(&new_dir, permissions)?;
		}
		let (path, settings) = result?;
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
		let mut value = r"'data\collector.token'".parse::<Value>()?;
		rebase(&mut value, &prefix)?;
		assert_eq!(
			value.to_string(),
			r"'..\apps\edda-collector\data\collector.token'"
		);
		Ok(())
	}
}
