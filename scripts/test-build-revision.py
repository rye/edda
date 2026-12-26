"""Exercise the real build script and Cargo invalidation in a tiny offline package."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def check(tmp):
	env = os.environ.copy()
	env.pop("EDDINGTON_GIT_SHA", None)
	env["CARGO_TARGET_DIR"] = str(tmp / "target")
	env["CARGO_BUILD_BUILD_DIR"] = str(tmp / "build")
	repo = tmp / "repo"
	package = repo / "eddington"
	package.mkdir(parents=True)
	for name in (".gitattributes", "eddington/build.rs"):
		shutil.copy(ROOT / name, repo / name)
	# The suite may itself be running from an expanded source archive.
	(repo / "SOURCE-REVISION.txt").write_text("$Format:%H$\n")
	(package / "Cargo.toml").write_text(
		'[package]\nname="revision-check"\nversion="0.1.0"\nedition="2024"\n'
		'[[bin]]\nname="revision-check"\npath="main.rs"\n'
	)
	(package / "main.rs").write_text('fn main(){println!("{}",env!("EDDINGTON_BUILD_SHA"));}')

	def git(*args):
		return subprocess.check_output(
			["git", "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
				"-c", "commit.gpgsign=false", *args], cwd=repo, env=env, text=True
		).strip()

	def build(root, expected=None, error=None):
		# Resolve the toolchain from the project's mise configuration.
		result = subprocess.run(
			["cargo", "run", "--offline", "--manifest-path", root / "eddington/Cargo.toml"],
			cwd=ROOT, env=env, capture_output=True, text=True
		)
		if error:
			assert result.returncode and error in result.stderr, result
		else:
			assert result.returncode == 0 and result.stdout.strip() == expected, result

	git("init", "--quiet")
	git("add", ".")
	git("commit", "-qm", "fixture")
	first = git("rev-parse", "HEAD")
	build(repo, first)
	git("commit", "--allow-empty", "-qm", "advance branch")
	second = git("rev-parse", "HEAD")
	build(repo, second)
	# Use one Cargo cache even when all source timestamps predate the build.
	for name, sha in (("one", first), ("two", second)):
		git("worktree", "add", "--quiet", "--detach", str(tmp / name), sha)
		archive = tmp / f"{name}.tar"
		git("archive", "--format=tar", "-o", str(archive), sha)
		shutil.unpack_archive(archive, tmp / f"export-{name}", filter="data")
	build(tmp / "one", first)
	build(tmp / "two", second)
	build(repo, second)
	export = tmp / "export-two"
	build(tmp / "export-one", first)
	build(export, second)
	git("checkout", "--quiet", "--detach", first)
	build(repo, first)
	env["EDDINGTON_GIT_SHA"] = first
	build(export, error="conflicts")
	env["EDDINGTON_GIT_SHA"] = second
	build(repo, error="conflicts")
	env["EDDINGTON_GIT_SHA"] = first
	(export / "SOURCE-REVISION.txt").unlink()
	build(export, first)
	(export / "SOURCE-REVISION.txt").write_text(second)
	build(export, error="conflicts")
	(export / "SOURCE-REVISION.txt").unlink()
	env["EDDINGTON_GIT_SHA"] = "bad"
	build(export, error="40-digit")
	del env["EDDINGTON_GIT_SHA"]
	build(export, error="Missing source commit")


if __name__ == "__main__":
	with tempfile.TemporaryDirectory() as directory:
		check(Path(directory))
