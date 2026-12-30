//! The workspace's library packages, and the compiler's descriptions of them.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
	collections::{BTreeMap, BTreeSet},
	fs,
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
	manifest_path: PathBuf,
	targets: Vec<Target>,
	dependencies: Vec<Dependency>,
	/// The registries that may have it. Null for all of them.
	publish: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Dependency {
	/// Of the package, also if the dependent package calls it something else.
	name: String,
	/// Only of a package on this computer.
	path: Option<PathBuf>,
	/// `dev` or `build`, or nothing for one that the package itself uses.
	kind: Option<String>,
}

#[derive(Deserialize)]
struct Target {
	name: String,
	kind: Vec<String>,
}

pub(crate) struct Workspace {
	pub(crate) root: PathBuf,
	/// Library target names by package.
	libraries: BTreeMap<String, (String, PathBuf)>,
	/// Every package, with its directory and the packages here that it depends on.
	packages: BTreeMap<String, (PathBuf, BTreeSet<String>)>,
	/// The packages that some other one here needs for more than its tests.
	needed: BTreeSet<String>,
	/// The packages that never leave this workspace.
	unpublished: BTreeSet<String>,
	/// The features that a build of the whole workspace gives a package.
	features: BTreeMap<String, BTreeSet<String>>,
	pub(crate) toolchain: String,
	host: String,
	artifacts: tempfile::TempDir,
}

pub(crate) struct Description {
	pub(crate) package: String,
	pub(crate) library: String,
	pub(crate) directory: PathBuf,
	pub(crate) file: PathBuf,
}

impl Workspace {
	/// The workspace around the current directory.
	pub(crate) fn load(directory: &Path) -> Result<Self> {
		let output = Command::new("rustc")
			.args(["--version", "--verbose"])
			.current_dir(directory)
			.output()?;
		ensure!(output.status.success(), "could not read compiler version");
		let version = String::from_utf8(output.stdout)?;
		let toolchain = version
			.lines()
			.next()
			.context("missing compiler version")?
			.to_owned();
		let host = version
			.lines()
			.find_map(|line| line.strip_prefix("host: "))
			.context("missing compiler host target")?
			.to_owned();
		let output = Command::new("cargo")
			.current_dir(directory)
			.args(["metadata", "--offline", "--no-deps", "--format-version=1"])
			.stderr(Stdio::inherit())
			.output()?;
		ensure!(output.status.success(), "could not read the workspace");
		let metadata: Metadata = serde_json::from_slice(&output.stdout)?;
		let mut libraries = BTreeMap::new();
		let mut packages = BTreeMap::new();
		let mut needed = BTreeSet::new();
		let mut unpublished = BTreeSet::new();
		let features = features(&metadata, &host)?;
		for package in metadata.packages {
			let directory = package
				.manifest_path
				.parent()
				.context("package has no directory")?
				.to_owned();
			if package
				.publish
				.is_some_and(|registries| registries.is_empty())
			{
				unpublished.insert(package.name.clone());
			}
			let local = package.dependencies.into_iter();
			let local = local.filter(|dependency| dependency.path.is_some());
			let local: Vec<_> = local.collect();
			let beyond_tests = local
				.iter()
				.filter(|dependency| dependency.kind.as_deref() != Some("dev"));
			needed.extend(beyond_tests.map(|dependency| dependency.name.clone()));
			let local = local
				.into_iter()
				.map(|dependency| dependency.name)
				.collect();
			packages.insert(package.name.clone(), (directory.clone(), local));
			let library = package.targets.into_iter().find(|target| {
				target
					.kind
					.iter()
					.any(|kind| kind == "lib" || kind == "rlib")
			});
			if let Some(library) = library {
				libraries.insert(package.name, (library.name.replace('-', "_"), directory));
			}
		}
		// Use a workspace-local unique output directory: Cargo may succeed
		// without generating JSON (for example, with an overridden rustdoc).
		// Never let that invocation read artifacts from an earlier review.
		let runs = metadata.workspace_root.join("target/api-review/runs");
		fs::create_dir_all(&runs)?;
		let artifacts = tempfile::Builder::new()
			.prefix("review-")
			.tempdir_in(runs)?;
		Ok(Self {
			artifacts,
			toolchain,
			host,
			root: metadata.workspace_root,
			libraries,
			packages,
			needed,
			unpublished,
			features,
		})
	}

	pub(crate) fn is_unpublished(&self, package: &str) -> bool {
		self.unpublished.contains(package)
	}

	/// Whether other packages here depend on this one, all of them for their tests.
	pub(crate) fn is_for_tests(&self, package: &str) -> bool {
		!self.needed.contains(package) && self.dependents(package).next().is_some()
	}

	/// The packages that depend on this one, with their directories.
	pub(crate) fn dependents<'a>(
		&'a self,
		package: &'a str,
	) -> impl Iterator<Item = (&'a str, &'a Path)> {
		self.packages
			.iter()
			.filter(move |(_, (_, dependencies))| dependencies.contains(package))
			.map(|(name, (directory, _))| (name.as_str(), directory.as_path()))
	}

	/// The directories of the packages that depend on this one, directly or through others,
	/// which can reexport its items.
	pub(crate) fn all_dependents<'a>(&'a self, package: &'a str) -> Vec<&'a Path> {
		let mut found = BTreeMap::new();
		let mut waiting = vec![package];
		while let Some(package) = waiting.pop() {
			for (dependent, directory) in self.dependents(package) {
				if found.insert(dependent, directory).is_none() {
					waiting.push(dependent);
				}
			}
		}
		found.into_values().collect()
	}

	/// Describes the chosen packages, or every library when none is chosen, and
	/// returns the description files.
	pub(crate) fn describe(&self, chosen: &[String], internal: bool) -> Result<Vec<Description>> {
		let selected: BTreeMap<&str, &(String, PathBuf)> = if chosen.is_empty() {
			let all = self.libraries.iter();
			all.map(|(package, library)| (package.as_str(), library))
				.collect()
		} else {
			chosen
				.iter()
				.map(|package| {
					let library = self.libraries.get(package);
					let library =
						library.with_context(|| format!("no library package {package}"))?;
					Ok((package.as_str(), library))
				})
				.collect::<Result<_>>()?
		};
		// A configured target directory can be shared, and another checkout would
		// then replace these files without Cargo noticing.
		ensure!(!selected.is_empty(), "no library packages selected");
		let mut targets = BTreeSet::new();
		for (name, _) in selected.values() {
			ensure!(
				targets.insert(name),
				"duplicate library target {name}; select packages separately"
			);
		}
		let mode = if internal { "internal" } else { "public" };
		let target = self.artifacts.path().join(mode);
		// Intermediate build products may be reused, but the output directory
		// above is unique for each review and is removed on drop.
		let build = self.root.join("target/api-review/build").join(mode);
		let mut flags = RUSTDOC_FLAGS.to_vec();
		if internal {
			flags.push("--document-private-items");
		}
		// Otherwise a package has other features alone than together with those that use it.
		// One that no other uses has its default features anyway.
		let used = selected
			.keys()
			.filter(|package| self.dependents(package).next().is_some());
		let features = used.flat_map(|package| {
			let features = self.features.get(*package).into_iter().flatten();
			features.map(move |feature| format!("{package}/{feature}"))
		});
		let status = Command::new("cargo")
			.args(["doc", "--lib", "--no-deps", "--locked"])
			// A workspace may select a different build target. Always document
			// the host and read that same target’s artifacts.
			.args(["--target", &self.host])
			.args(selected.keys().flat_map(|package| ["-p", *package]))
			.args(["--features", &features.collect::<Vec<_>>().join(",")])
			.current_dir(&self.root)
			.arg("--target-dir")
			.arg(&target)
			.env("CARGO_BUILD_BUILD_DIR", &build)
			.env("CARGO_ENCODED_RUSTDOCFLAGS", flags.join("\x1f"))
			.env_remove("RUSTDOCFLAGS")
			.env(ALLOW_UNSTABLE.0, ALLOW_UNSTABLE.1)
			// Standard output is for the report alone.
			.stdout(std::io::stderr())
			.status()?;
		ensure!(status.success(), "could not describe the crates");
		Ok(selected
			.into_iter()
			.map(|(package, (library, directory))| Description {
				package: package.to_owned(),
				library: library.clone(),
				directory: directory.clone(),
				file: target
					.join(&self.host)
					.join("doc")
					.join(library)
					.with_extension("json"),
			})
			.collect())
	}
}

/// The features of each package in a build of the whole workspace, without its tests.
/// The metadata has more: also those for tests and for other platforms.
fn features(metadata: &Metadata, host: &str) -> Result<BTreeMap<String, BTreeSet<String>>> {
	let output = Command::new("cargo")
		.current_dir(&metadata.workspace_root)
		.args(["tree", "--workspace", "--locked", "--edges", "no-dev"])
		.args(["--color", "never"])
		.args(["--target", host, "--prefix", "none", "--format", "{p}|{f}"])
		.stderr(Stdio::inherit())
		.output()?;
	ensure!(
		output.status.success(),
		"could not read the features of the packages"
	);
	let mut features: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
	for line in String::from_utf8(output.stdout)?.lines() {
		let Some((package, chosen)) = line.split_once('|') else {
			continue;
		};
		let member = metadata.packages.iter().find(|member| {
			let directory = member.manifest_path.parent().unwrap_or(Path::new(""));
			package.split(' ').next() == Some(&member.name)
				&& package.contains(&format!("({})", directory.display()))
		});
		if let Some(member) = member {
			// A package that the tree has already shown ends with a star.
			let chosen = chosen.trim_end_matches(" (*)").split(',');
			let chosen = chosen.filter(|feature| !feature.is_empty());
			let known = features.entry(member.name.clone()).or_default();
			known.extend(chosen.map(str::to_owned));
		}
	}
	Ok(features)
}
