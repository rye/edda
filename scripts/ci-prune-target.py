#!/usr/bin/env python3
"""Drop workspace build outputs from target/ before CI saves its build cache.

Every CI run rebuilds the workspace crates, so caching them only wastes space.
Compiled dependencies are kept; they change only with Cargo.lock or the
toolchain, and both are part of the cache key.
"""
import json
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def remove(path):
	if path.is_dir() and not path.is_symlink():
		shutil.rmtree(path)
	else:
		path.unlink(missing_ok=True)


def unit_name(entry):
	"""`libedd_core-1a2b.rlib` -> `edd_core`, `edd-core-1a2b` -> `edd-core`."""
	stem = entry.split('.', 1)[0]
	if stem.startswith('lib'):
		stem = stem[3:]
	return stem.rsplit('-', 1)[0] if '-' in stem else stem


def main():
	metadata = json.loads(subprocess.check_output(
		['cargo', 'metadata', '--offline', '--no-deps', '--format-version', '1'], cwd=ROOT))
	target = Path(metadata['target_directory'])
	names = set()
	for package in metadata['packages']:
		names.add(package['name'])
		names.update(t['name'] for t in package['targets'])
	names |= {name.replace('-', '_') for name in names}

	removed = 0
	# Profiles live at target/<profile> or target/<triple>/<profile>.
	profiles = [d.parent for d in [*target.glob('*/deps'), *target.glob('*/*/deps')] if d.is_dir()]
	for profile in profiles:
		for leftover in ('incremental', 'examples'):
			remove(profile / leftover)
		for entry in profile.iterdir():
			if entry.is_file() or entry.is_symlink():
				remove(entry)
		for unit_dir in ('deps', '.fingerprint', 'build'):
			for entry in (profile / unit_dir).glob('*'):
				if unit_name(entry.name) in names:
					remove(entry)
					removed += 1
	for scratch in ('api-review', 'nextest', 'tmp'):
		remove(target / scratch)
	print(f'Removed {removed} workspace build entries from {target}.', flush=True)


if __name__ == '__main__':
	main()
