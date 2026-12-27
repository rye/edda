//! Bundles the React dashboard with Bun, so the program needs neither Bun nor
//! the source tree at run time. Dependencies must already be installed: this
//! never uses the network. `apps/edd-ui/src/bundle.ts` does the work.
use std::{
	env,
	fmt::Write as _,
	fs,
	path::{Path, PathBuf},
	process::Command,
};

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
	// Cargo keeps the last build's files, which must not pass for this one's.
	let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets this")).join("dashboard");
	let _ = fs::remove_dir_all(&output);
	let status = Command::new("bun")
		.current_dir(&app)
		.env("NODE_ENV", "production")
		.args(["--no-env-file", "src/bundle.ts"])
		.arg(&output)
		.status()
		.unwrap_or_else(|error| {
			panic!("cannot run Bun ({error}): install the version in mise.toml")
		});
	assert!(status.success(), "Bun cannot bundle the dashboard: {setup}");

	let mut files = String::from("&[\n");
	for build in entries(&output.join("next")) {
		for file in entries(&build) {
			if file
				.extension()
				.is_some_and(|kind| kind == "br" || kind == "gz")
			{
				continue;
			}
			let path = file.strip_prefix(&output).expect("a file below it");
			let path = path.to_str().expect("an ASCII name");
			let file = file.display();
			writeln!(
				files,
				"\tBundled {{ path: \"/{path}\", plain: include_bytes!(r\"{file}\"), \
				brotli: include_bytes!(r\"{file}.br\"), gzip: include_bytes!(r\"{file}.gz\") }},"
			)
			.expect("a string takes everything");
		}
	}
	files.push(']');
	fs::write(output.join("files.rs"), files).expect("cannot list the dashboard's files");
}

fn entries(directory: &Path) -> Vec<PathBuf> {
	let mut entries: Vec<_> = fs::read_dir(directory)
		.and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
		.unwrap_or_else(|error| panic!("cannot read {}: {error}", directory.display()))
		.into_iter()
		.map(|entry| entry.path())
		.collect();
	entries.sort();
	entries
}
