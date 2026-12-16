#!/usr/bin/env python3
"""Back up or restore the public galaxy schemas using local PostgreSQL tools.

A bundle has `edda_galaxy` (imports, capture, tiles and status) and, if the
database has it, `galaxy` (the typed tables), both as they were at one moment.
Uses libpq PG* credential configuration; never accepts a connection URL or token.
Restore only trusted, locally produced bundles into a database without these schemas.
Capture spool/artifacts are independent; replay after restore remains idempotent.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


REQUIRED = 'edda_galaxy'
SCHEMAS = [REQUIRED, 'galaxy']


# Says which database a bundle is of, and what had been written when it began.
SOURCE = """SELECT json_build_object(
	'started_at', now(),
	'system', (SELECT system_identifier::text FROM pg_control_system()),
	'database', (SELECT oid::bigint FROM pg_database WHERE datname = current_database()),
	'writes', (SELECT coalesce(json_object_agg(relname, n_tup_ins + n_tup_upd + n_tup_del), '{}')
		FROM pg_stat_all_tables WHERE schemaname = 'edda_galaxy'))"""


def contents(dump):
	"""The schemas that a dump creates and the tables it has rows of. pg_dump says
	nothing about a schema it didn't find."""
	listing = subprocess.run(['pg_restore', '--list', str(dump)], check=True,
		capture_output=True, text=True).stdout
	# Entries are "6; 2615 16386 SCHEMA - galaxy owner" and
	# "9; 0 16390 TABLE DATA galaxy system owner".
	entries = [line.split() for line in listing.splitlines() if not line.startswith(';')]
	found = {entry[5] for entry in entries if entry[3:5] == ['SCHEMA', '-']}
	tables = sorted('.'.join(entry[5:7]) for entry in entries if entry[3:5] == ['TABLE', 'DATA'])
	return [schema for schema in SCHEMAS if schema in found], tables


def digest(path):
	value = hashlib.sha256()
	with path.open('rb') as source:
		for block in iter(lambda: source.read(1024 * 1024), b''):
			value.update(block)
	return value.hexdigest()


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument('action', choices=['backup', 'restore'])
	parser.add_argument('--database', required=True)
	parser.add_argument('--bundle', type=Path, required=True)
	parser.add_argument('--max-bytes', type=int, default=2 * 1024**3)
	parser.add_argument('--timeout-seconds', type=int, default=3600)
	args = parser.parse_args()
	if not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_-]{0,62}', args.database):
		parser.error('database must be a local database name, not connection text')
	if not 1 <= args.max_bytes <= 4 * 1024**4 or not 1 <= args.timeout_seconds <= 86400:
		parser.error('invalid finite size or time limit')
	bundle = args.bundle.absolute()
	if args.action == 'backup':
		if bundle.exists():
			parser.error('bundle already exists')
		if shutil.disk_usage(bundle.parent).free < args.max_bytes + 64 * 1024**2:
			parser.error('insufficient free space for declared backup budget plus margin')
		with tempfile.TemporaryDirectory(prefix='.galaxy-backup-', dir=bundle.parent) as temporary:
			stage = Path(temporary)
			dump = stage / 'galaxy.dump'
			source = json.loads(subprocess.run(['psql', '--no-password', '-XAtq',
				'--set=ON_ERROR_STOP=1', '--dbname', args.database, '--command', SOURCE],
				check=True, capture_output=True, text=True, timeout=60).stdout)
			# One transaction snapshot, including current winners and provenance.
			command = ['pg_dump', '--no-password', '--format=custom', '--no-owner',
				'--no-acl', *(f'--schema={schema}' for schema in SCHEMAS),
				'--lock-wait-timeout=5s', '--dbname', args.database]
			with dump.open('xb') as output:
				process = subprocess.Popen(command, stdout=output)
				try:
					import time
					deadline = time.monotonic() + args.timeout_seconds
					while process.poll() is None:
						if dump.stat().st_size > args.max_bytes or time.monotonic() >= deadline:
							raise RuntimeError('backup exceeded its size or time budget')
						time.sleep(0.1)
					if process.returncode:
						raise RuntimeError('pg_dump failed')
				finally:
					if process.poll() is None:
						process.kill()
						process.wait()
				output.flush()
				os.fsync(output.fileno())
			if not 0 < dump.stat().st_size <= args.max_bytes:
				raise RuntimeError('invalid backup size')
			schemas, tables = contents(dump)
			if REQUIRED not in schemas:
				raise RuntimeError(f'the database has no schema {REQUIRED}')
			manifest = {'format': 1, 'schema': REQUIRED, 'schemas': schemas,
				'tables': tables, 'source': source,
				'bytes': dump.stat().st_size, 'sha256': digest(dump)}
			(stage / 'manifest.json').write_text(json.dumps(manifest) + '\n')
			# mkdir reserves a new destination; files never replace an older bundle.
			bundle.mkdir(mode=0o700)
			os.rename(dump, bundle / 'galaxy.dump')
			os.rename(stage / 'manifest.json', bundle / 'manifest.json')
	else:
		manifest = json.loads((bundle / 'manifest.json').read_text())
		dump = bundle / 'galaxy.dump'
		if (manifest.get('format') != 1 or manifest.get('schema') != REQUIRED
			or not 0 < dump.stat().st_size <= args.max_bytes
			or dump.stat().st_size != manifest.get('bytes')
			or digest(dump) != manifest.get('sha256')):
			raise RuntimeError('backup integrity verification failed')
		schemas, tables = contents(dump)
		# Bundles from before the typed tables don't list their schemas.
		if schemas != manifest.get('schemas', [REQUIRED]):
			raise RuntimeError('the dump does not have the schemas of its manifest')
		if tables != manifest.get('tables', tables):
			raise RuntimeError('the dump does not have the tables of its manifest')
		# No --clean: an existing schema is never overwritten. Errors roll back.
		subprocess.run(['pg_restore', '--no-password', '--single-transaction',
			'--exit-on-error', '--no-owner', '--no-acl', '--dbname', args.database,
			str(dump)], check=True, timeout=args.timeout_seconds)
	print(json.dumps({'action': args.action, 'schemas': schemas,
		'bytes': manifest['bytes'], 'sha256': manifest['sha256']}))


if __name__ == '__main__':
	main()
