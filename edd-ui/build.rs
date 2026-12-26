//! Bundles the React dashboard with Bun, so the program needs neither Bun nor
//! the source tree at run time. Dependencies must already be installed: this
//! never uses the network.
use std::{env, path::PathBuf, process::Command};

fn main() {
	let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets this"));
	let app = manifest.join("../apps/edd-ui");
	for input in ["src", "package.json", "bun.lock", "tsconfig.json"] {
		println!("cargo::rerun-if-changed={}", app.join(input).display());
	}
	println!("cargo::rerun-if-changed=build.rs");
	let setup = "run `bun install --frozen-lockfile` in apps/edd-ui, then build again";
	assert!(
		app.join("node_modules/react-dom/package.json").is_file(),
		"the dashboard dependencies are not installed: {setup}"
	);
	let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets this"));
	// The server asks for these names. See apps/edd-ui/src/bundle.ts.
	let files = ["app.js", "app.css"].map(|name| output.join(name));
	for file in &files {
		// Cargo keeps the last build's files, which must not pass for this one's.
		let _ = std::fs::remove_file(file);
	}
	let status = Command::new("bun")
		.current_dir(&app)
		.env("NODE_ENV", "production")
		.args(["--no-env-file", "build", "src/next.tsx"])
		.args(["--target=browser", "--minify", "--env=disable"])
		.args(["--define", "process.env.NODE_ENV=\"production\""])
		.args(["--entry-naming=app.[ext]", "--outdir"])
		.arg(&output)
		.status()
		.unwrap_or_else(|error| {
			panic!("cannot run Bun ({error}): install the version in mise.toml")
		});
	assert!(status.success(), "Bun cannot bundle the dashboard: {setup}");
	for file in &files {
		assert!(file.is_file(), "Bun wrote no {}", file.display());
	}
}
