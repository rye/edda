//! The workspace's library packages, and the compiler's descriptions of them.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
	collections::BTreeMap,
	path::{Path, PathBuf},
	process::{Command, Stdio},
};

/// Describes an API as JSON instead of HTML.
pub(crate) const RUSTDOC_FLAGS: [&str; 4] = ["-Z", "unstable-options", "--output-format", "json"];
/// That format is unstable. This lets the workspace's own toolchain write it, so
/// that no nightly is needed. It is set only for the commands that describe an
/// API, never for a build that anyone runs.
pub(crate) const ALLOW_UNSTABLE: (&str, &str) = ("RUSTC_BOOTSTRAP", "1");

#[derive(Deserialize)]
struct Metadata {
	workspace_root: PathBuf,
	packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
	name: String,
	targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
	name: String,
	kind: Vec<String>,
}

pub(crate) struct Workspace {
	root: PathBuf,
	/// Library target names by package.
	libraries: BTreeMap<String, String>,
}

impl Workspace {
	/// The workspace around the current directory.
	pub(crate) fn load() -> Result<Self> {
		let output = Command::new("cargo")
			.args(["metadata", "--offline", "--no-deps", "--format-version=1"])
			.stderr(Stdio::inherit())
			.output()?;
		ensure!(output.status.success(), "could not read the workspace");
		let metadata: Metadata = serde_json::from_slice(&output.stdout)?;
		let mut libraries = BTreeMap::new();
		for package in metadata.packages {
			let library = package.targets.into_iter().find(|target| {
				target
					.kind
					.iter()
					.any(|kind| kind == "lib" || kind == "rlib")
			});
			if let Some(library) = library {
				libraries.insert(package.name, library.name.replace('-', "_"));
			}
		}
		Ok(Self {
			root: metadata.workspace_root,
			libraries,
		})
	}

	/// Describes the chosen packages, or every library when none is chosen, and
	/// returns the description files.
	pub(crate) fn describe(&self, chosen: &[String]) -> Result<Vec<PathBuf>> {
		let selected: BTreeMap<&str, &str> = if chosen.is_empty() {
			let all = self.libraries.iter();
			all.map(|(package, library)| (package.as_str(), library.as_str()))
				.collect()
		} else {
			chosen
				.iter()
				.map(|package| {
					let library = self.libraries.get(package);
					let library =
						library.with_context(|| format!("no library package {package}"))?;
					Ok((package.as_str(), library.as_str()))
				})
				.collect::<Result<_>>()?
		};
		// A configured target directory can be shared, and another checkout would
		// then replace these files without Cargo noticing.
		let target = self.root.join("target/api-review");
		let status = Command::new("cargo")
			.args(["doc", "--lib", "--no-deps", "--locked", "--offline"])
			.args(selected.keys().flat_map(|package| ["-p", *package]))
			.current_dir(&self.root)
			.env("CARGO_TARGET_DIR", &target)
			.env("CARGO_BUILD_BUILD_DIR", &target)
			.env("RUSTDOCFLAGS", RUSTDOC_FLAGS.join(" "))
			.env(ALLOW_UNSTABLE.0, ALLOW_UNSTABLE.1)
			.status()?;
		ensure!(status.success(), "could not describe the crates");
		let file = |library: &&str| Path::new("doc").join(library).with_extension("json");
		Ok(selected
			.values()
			.map(|library| target.join(file(library)))
			.collect())
	}
}
