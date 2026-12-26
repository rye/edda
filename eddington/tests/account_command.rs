//! `eddington accounts` without a database.
#![cfg(all(unix, feature = "services"))]
use std::{fs, process::Command};

/// The command goes on as the API's system user, who can't read the operator's home.
#[test]
fn runs_in_a_folder_that_the_user_cannot_read() {
	let folder = tempfile::tempdir().unwrap();
	let config = folder.path().join("eddington.toml");
	fs::write(
		&config,
		"[edd-ingest-api.accounts]\ndatabase = 'synthetic'\nuser = 'synthetic'\n\
		host = '127.0.0.1'\nport = 1\n\
		domain = 'example.com'\norigin = 'https://app.example.com'\n",
	)
	.unwrap();
	let private = folder.path().join("private");
	fs::create_dir(&private).unwrap();
	// Entering the folder needs the permission that is then taken away.
	let output = Command::new("sh")
		.args(["-c", "chmod 000 . && exec \"$@\"", "sh"])
		.arg(env!("CARGO_BIN_EXE_eddington"))
		.args(["accounts", "list", "--config"])
		.arg(&config)
		.env_remove("DATABASE_URL")
		.current_dir(&private)
		.output()
		.unwrap();
	let error = String::from_utf8(output.stderr).unwrap();
	assert!(!output.status.success());
	assert!(
		error.contains("cannot connect to the accounts database"),
		"{error}"
	);
}
