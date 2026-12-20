#!/usr/bin/env python3
"""Offline, resumable conversion of the legacy EDDN file queue to SQLite.

All raw bytes and the authoritative ACK are preserved. Originals are removed
only after the entire committed database passes payload checks and quick_check.
No listener, projector, API or PostgreSQL service is started by this command.
"""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
from state_root import state_root
import sqlite3
import time

APP_ID = 1162105138
SCHEMA = Path(__file__).resolve().parents[1] / 'edd-eddn/src/spool.sql'
GIB = 1024 ** 3
FENCE = b'EDDN queue format 2: messages are in queue.sqlite. This file prevents legacy binaries from recreating the flat-file queue.\n'


def sync_dir(path):
	fd = os.open(path, os.O_RDONLY)
	try:
		os.fsync(fd)
	finally:
		os.close(fd)


def atomic(path, value):
	tmp = path.with_suffix('.tmp')
	with tmp.open('w') as stream:
		json.dump(value, stream, separators=(',', ':'))
		stream.write('\n')
		stream.flush()
		os.fsync(stream.fileno())
	os.replace(tmp, path)
	sync_dir(path.parent)


def digest(path):
	h = hashlib.sha256()
	with path.open('rb') as stream:
		while block := stream.read(1024 * 1024):
			h.update(block)
	return h.hexdigest()


def ids(path):
	values = []
	with os.scandir(path) as entries:
		for entry in entries:
			if entry.is_symlink():
				raise RuntimeError('symlink in legacy queue; refusing conversion')
			if not entry.name.endswith('.json'):
				continue  # Unpublished temporary files remain in the legacy folder.
			stem = entry.name[:-5]
			if len(stem) != 20 or not stem.isascii() or not stem.isdigit() or not entry.is_file(follow_symlinks=False):
				raise RuntimeError('unexpected JSON entry in legacy queue')
			values.append(int(stem))
	values.sort()
	return values


def configure(db):
	db.execute('PRAGMA journal_mode=WAL')
	db.execute('PRAGMA synchronous=FULL')
	db.execute('PRAGMA fullfsync=ON')
	db.execute('PRAGMA checkpoint_fullfsync=ON')
	db.execute('PRAGMA wal_autocheckpoint=1000')


def allocated(path):
	return sum(p.stat().st_blocks * 512 for p in
		(path, Path(str(path) + '-wal'), Path(str(path) + '-shm')) if p.exists())


def migrate(root, apply=False, max_staging_bytes=20 * GIB, reserve_bytes=10 * GIB, hook=None, keep_originals=False):
	import fcntl
	root = Path(root).resolve()
	marker_path = root / 'queue-migration.json'
	legacy, original = root / 'queue-legacy', root / 'queue'
	stage, final = root / 'queue.sqlite.migrating', root / 'queue.sqlite'
	if any(p.is_symlink() for p in (marker_path, legacy, original, stage, final)):
		raise RuntimeError('queue paths must not be symlinks')
	ack_path = root / 'ack.json'
	ack = json.loads(ack_path.read_text()) if ack_path.exists() else 0
	if type(ack) is not int or not 0 <= ack < 2**63 - 1:
		raise RuntimeError('invalid authoritative ACK')
	with contextlib.ExitStack() as stack:
		for path in [root / 'capture.lock', root / 'worker.lock', root / 'import.lock',
			root / 'bootstrap/supervisor.lock', root / 'bootstrap/stage-child.lock']:
			if not path.parent.exists():
				continue
			stream = stack.enter_context(path.open('a+'))
			fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
		if marker_path.exists():
			marker = json.loads(marker_path.read_text())
			if marker.get('version') != 2 or marker.get('phase') not in ('copy', 'prune', 'complete'):
				raise RuntimeError('invalid migration marker or changed ACK; refusing conversion')
			if marker['phase'] == 'complete':
				if not final.is_file():
					raise RuntimeError('completed queue database unavailable')
				return marker
			if marker.get('ack') != ack:
				raise RuntimeError('authoritative ACK changed during conversion')
		else:
			if not original.is_dir() or legacy.exists() or stage.exists() or final.exists():
				raise RuntimeError('expected one legacy queue and no destination database')
			sequences = ids(original)
			if sequences and (sequences[-1] >= 2**63 - 1 or sequences[0] <= 0):
				raise RuntimeError('queue sequence outside supported range')
			pending = [n for n in sequences if n > ack]
			if pending and (pending[0] != ack + 1 or len(pending) != pending[-1] - ack):
				raise RuntimeError('unacknowledged legacy sequence gap; originals retained')
			marker = dict(version=2, phase='copy', ack=ack, initial_count=len(sequences),
				first=sequences[0] if sequences else 0, last=sequences[-1] if sequences else 0)
			if not apply:
				return marker
			atomic(marker_path, marker)
		if not apply:
			return marker
		if not legacy.exists():
			if marker['phase'] == 'prune' and final.exists() and not stage.exists():
				pass  # Crash after database activation and final legacy removal.
			elif not original.is_dir():
				raise RuntimeError('legacy input unavailable; originals were not deleted')
			else:
				os.rename(original, legacy)
				sync_dir(root)
		elif original.exists() and not (marker['phase'] == 'prune' and final.exists() and original.is_file() and original.read_bytes() == FENCE):
			raise RuntimeError('both legacy paths exist; refusing ambiguous input')
		last_report = 0.0
		def progress(**values):
			nonlocal last_report
			marker.update(values)
			if time.monotonic() - last_report >= 2:
				atomic(marker_path, marker)
				print(json.dumps(values), flush=True)
				last_report = time.monotonic()
		if marker['phase'] == 'copy':
			existed = stage.exists()
			with contextlib.closing(sqlite3.connect(stage, isolation_level=None)) as db:
				if existed and (db.execute('PRAGMA application_id').fetchone()[0] != APP_ID or db.execute('PRAGMA user_version').fetchone()[0] != 2):
					if db.execute('SELECT count(*) FROM sqlite_master').fetchone()[0] or db.execute('PRAGMA application_id').fetchone()[0]:
						raise RuntimeError('unrecognized staging database')
				configure(db)
				db.executescript(SCHEMA.read_text())
				batch, batch_bytes = [], 0
				def commit():
					nonlocal batch, batch_bytes
					if not batch:
						return
					space = os.statvfs(root)
					if space.f_bavail * space.f_frsize < reserve_bytes + 2 * batch_bytes + GIB:
						raise RuntimeError('free-space reserve reached; originals retained')
					if allocated(stage) + 2 * batch_bytes + 32 * 1024**2 > max_staging_bytes:
						raise RuntimeError('staging budget reached; originals retained')
					db.execute('BEGIN IMMEDIATE')
					try:
						for sequence, raw, sha, stamp in batch:
							prior = db.execute('SELECT payload,sha256 FROM messages WHERE sequence=?', (sequence,)).fetchone()
							if prior is None:
								db.execute('INSERT INTO messages VALUES(?,?,?,?)', (sequence, raw, sha, stamp))
							elif prior != (raw, sha):
								raise RuntimeError('copied payload differs from original; originals retained')
						db.execute('COMMIT')
					except BaseException:
						db.execute('ROLLBACK')
						raise
					progress(copied=db.execute('SELECT record_count FROM queue_meta').fetchone()[0], through=batch[-1][0])
					batch, batch_bytes = [], 0
					if hook:
						hook('copy')
				for sequence in ids(legacy):
					if not marker['first'] <= sequence <= marker['last']:
						raise RuntimeError('legacy queue changed during conversion')
					path = legacy / f'{sequence:020}.json'
					with path.open('rb') as source:
						before = os.fstat(source.fileno())
						raw = source.read(256 * 1024**2 + 1)
						after = os.fstat(source.fileno())
					if len(raw) > 256 * 1024**2 or (before.st_ino, before.st_mtime_ns, before.st_size) != (after.st_ino, after.st_mtime_ns, after.st_size):
						raise RuntimeError('oversized or changing source record; originals retained')
					batch.append((sequence, raw, hashlib.sha256(raw).digest(), int(before.st_mtime)))
					batch_bytes += len(raw)
					if len(batch) >= 1000 or batch_bytes >= 8 * 1024**2:
						commit()
				commit()
				count = db.execute('SELECT record_count FROM queue_meta').fetchone()[0]
				if count != marker['initial_count']:
					raise RuntimeError('source count mismatch; originals retained')
				db.execute('UPDATE queue_meta SET next_sequence=?', (max(ack, marker['last']) + 1,))
				if db.execute('PRAGMA wal_checkpoint(TRUNCATE)').fetchone()[0]:
					raise RuntimeError('staging checkpoint busy; originals retained')
			# A fresh read connection verifies every committed payload before ANY
			# source deletion, and checks SQLite's complete B-tree structure.
			with contextlib.closing(sqlite3.connect(stage.as_uri() + '?mode=ro', uri=True)) as db:
				if db.execute('PRAGMA quick_check').fetchall() != [('ok',)]:
					raise RuntimeError('SQLite integrity failure; originals retained')
				count = logical = 0
				for sequence, raw, sha in db.execute('SELECT sequence,payload,sha256 FROM messages ORDER BY sequence'):
					if hashlib.sha256(raw).digest() != sha:
						raise RuntimeError('payload checksum failed; originals retained')
					count += 1
					logical += len(raw)
				if (count, logical) != db.execute('SELECT record_count,logical_bytes FROM queue_meta').fetchone() or count != marker['initial_count']:
					raise RuntimeError('verified count/size mismatch; originals retained')
			marker.update(phase='prune', verified_count=count, logical_bytes=logical, database_sha256=digest(stage))
			atomic(marker_path, marker)
		if marker['phase'] == 'prune':
			if keep_originals:
				return marker
			database = stage if stage.exists() else final
			if digest(database) != marker['database_sha256']:
				raise RuntimeError('verified database changed; remaining originals retained')
			sequences = ids(legacy) if legacy.exists() else []
			for start in range(0, len(sequences), 1000):
				for sequence in sequences[start:start + 1000]:
					(legacy / f'{sequence:020}.json').unlink()
				sync_dir(legacy)
				progress(remaining_legacy_records=max(0, len(sequences) - start - 1000))
				if hook:
					hook('prune')
			if stage.exists():
				os.rename(stage, final)
				sync_dir(root)
			if original.exists():
				if not original.is_file() or original.read_bytes() != FENCE:
					raise RuntimeError('unexpected replacement queue path; verified database retained')
			else:
				with original.open('xb') as stream:
					stream.write(FENCE)
					stream.flush()
					os.fsync(stream.fileno())
				sync_dir(root)
			# Unknown temporary/metadata files are deliberately retained.
			if legacy.exists() and not any(legacy.iterdir()):
				legacy.rmdir()
				sync_dir(root)
			marker.update(phase='complete', remaining_legacy_records=0, completed_at_unix=time.time())
			atomic(marker_path, marker)
		return marker


def main():
	p = argparse.ArgumentParser(description=__doc__)
	p.add_argument('--root', type=Path, default=state_root() / 'galaxy-sync')
	p.add_argument('--apply', action='store_true')
	p.add_argument('--keep-originals', action='store_true', help='Verify the full copy but stop before removing any originals')
	p.add_argument('--max-staging-bytes', type=int, default=20 * GIB)
	p.add_argument('--reserve-bytes', type=int, default=10 * GIB)
	a = p.parse_args()
	os.umask(0o077)
	print(json.dumps(migrate(a.root, a.apply, a.max_staging_bytes, a.reserve_bytes, keep_originals=a.keep_originals)), flush=True)


if __name__ == '__main__':
	main()
