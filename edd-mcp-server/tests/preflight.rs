//! `mcp-preflight` never prints settings or errors that could contain secrets.

#[path = "../../edd-test-support/src/eddington.rs"]
mod eddington;
use std::fs;

#[test]
fn preflight_redacts_configuration_and_reader_errors_before_network_access() {
	let root = std::env::temp_dir().join(format!("edd-preflight-{}", uuid::Uuid::new_v4()));
	fs::create_dir(&root).unwrap();
	let config = root.join("settings.toml");
	let token = root.join("reader-secret-marker");
	for (settings, expected) in [
		("secret-marker = true", "invalid MCP configuration"),
		(
			"server = 'https://secret-marker@example.invalid'\ntoken_file = 'unused'",
			"invalid MCP configuration",
		),
		(
			"token_file = 'reader-secret-marker'\nhttp_bind = 'secret-marker'",
			"invalid MCP configuration",
		),
		(
			"token_file = 'reader-secret-marker'",
			"invalid reader credential",
		),
	] {
		fs::write(&config, settings).unwrap();
		let result = eddington::command("mcp")
			.current_dir(&root)
			.args([
				"preflight",
				"--config",
				"settings.toml",
				"--allow-insecure-http",
			])
			.output()
			.unwrap();
		assert!(!result.status.success());
		assert_eq!(result.stdout, [] as [u8; 0]);
		let error = String::from_utf8(result.stderr).unwrap();
		assert!(error.contains(expected), "{error}");
		assert!(!error.contains("secret-marker"));
	}
	fs::write(&token, "secret-marker\ninvalid-header").unwrap();
	let result = eddington::command("mcp")
		.current_dir(&root)
		.args([
			"preflight",
			"--config",
			"settings.toml",
			"--allow-insecure-http",
		])
		.output()
		.unwrap();
	assert!(!result.status.success() && result.stdout.is_empty());
	let error = String::from_utf8(result.stderr).unwrap();
	assert!(error.contains("invalid reader credential") && !error.contains("secret-marker"));
	fs::remove_dir_all(root).unwrap();
}
