#!/usr/bin/env python3
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('migration', Path(__file__).with_name('galaxy-queue-migrate.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class MigrationTests(unittest.TestCase):
	def fixture(self, root, count=1005):
		(root / 'queue').mkdir()
		(root / 'ack.json').write_text('2\n')
		for n in range(1, count + 1):
			(root / 'queue' / f'{n:020}.json').write_bytes(f'{{"sequence":{n},"id":18446744073709551615}}\n'.encode())

	def migrate(self, root, **kwargs):
		with contextlib.redirect_stdout(io.StringIO()):
			return module.migrate(root, apply=True, reserve_bytes=0, **kwargs)

	def test_verified_copy_retains_originals_then_consolidates_without_ack_change(self):
		with tempfile.TemporaryDirectory() as temp:
			root = Path(temp)
			self.fixture(root)
			state = self.migrate(root, keep_originals=True)
			self.assertEqual(state['phase'], 'prune')
			self.assertEqual(len(list((root / 'queue-legacy').glob('*.json'))), 1005)
			self.assertFalse((root / 'queue').exists())  # Old binaries fail closed.
			state = self.migrate(root)
			self.assertEqual(state['phase'], 'complete')
			self.assertEqual((root / 'ack.json').read_text(), '2\n')
			self.assertFalse((root / 'queue-legacy').exists())
			with sqlite3.connect(root / 'queue.sqlite') as db:
				self.assertEqual(db.execute('SELECT next_sequence,record_count FROM queue_meta').fetchone(), (1006, 1005))
				self.assertEqual(db.execute('SELECT payload FROM messages WHERE sequence=1').fetchone()[0], b'{"sequence":1,"id":18446744073709551615}\n')
			(root / 'ack.json').write_text('1005\n')
			self.assertEqual(self.migrate(root)['phase'], 'complete')

	def test_crash_after_copy_commit_replays_without_duplicate_rows(self):
		with tempfile.TemporaryDirectory() as temp:
			root = Path(temp)
			self.fixture(root)
			def crash(phase):
				if phase == 'copy':
					raise RuntimeError('simulated crash')
			with self.assertRaisesRegex(RuntimeError, 'simulated crash'):
				self.migrate(root, hook=crash)
			self.assertEqual(len(list((root / 'queue-legacy').glob('*.json'))), 1005)
			self.assertEqual(self.migrate(root)['verified_count'], 1005)

	def test_crash_during_prune_preserves_verified_database_and_resumes(self):
		with tempfile.TemporaryDirectory() as temp:
			root = Path(temp)
			self.fixture(root)
			def crash(phase):
				if phase == 'prune':
					raise RuntimeError('simulated crash')
			with self.assertRaisesRegex(RuntimeError, 'simulated crash'):
				self.migrate(root, hook=crash)
			self.assertEqual(len(list((root / 'queue-legacy').glob('*.json'))), 5)
			self.assertEqual(self.migrate(root)['phase'], 'complete')

	def test_pending_gap_and_changed_verified_copy_fail_closed(self):
		with tempfile.TemporaryDirectory() as temp:
			root = Path(temp)
			self.fixture(root, 5)
			(root / 'queue/00000000000000000004.json').unlink()
			with self.assertRaisesRegex(RuntimeError, 'sequence gap'):
				self.migrate(root)
			self.assertTrue((root / 'queue').is_dir())
		with tempfile.TemporaryDirectory() as temp:
			root = Path(temp)
			self.fixture(root, 5)
			self.migrate(root, keep_originals=True)
			with (root / 'queue.sqlite.migrating').open('ab') as stream:
				stream.write(b'tampered')
			with self.assertRaisesRegex(RuntimeError, 'database changed'):
				self.migrate(root)
			self.assertEqual(len(list((root / 'queue-legacy').glob('*.json'))), 5)


if __name__ == '__main__':
	unittest.main()
