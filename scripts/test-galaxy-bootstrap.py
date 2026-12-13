#!/usr/bin/env python3
import importlib.util
import json
import subprocess
import sys
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('bootstrap', Path(__file__).with_name('galaxy-bootstrap.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class BootstrapTests(unittest.TestCase):
	def test_pinned_response_headers(self):
		manifest = {'bytes': 100, 'etag': '"pin"'}
		module.validate_headers('HTTP/2 200\r\netag: "pin"\r\ncontent-length: 100\r\n\r\n', manifest)
		module.validate_headers('HTTP/1.1 200 Connection established\n\nHTTP/2 206\netag: "pin"\ncontent-range: bytes 50-99/100\ncontent-length: 50\n', manifest)
		for text in ('HTTP/2 200\netag: "other"\ncontent-length: 100',
			'HTTP/2 206\netag: "pin"\ncontent-range: bytes 50-98/100\ncontent-length: 49',
			'HTTP/2 200\netag: "pin"\ncontent-length: 99', 'HTTP/2 500'):
			with self.assertRaises((ValueError, KeyError)):
				module.validate_headers(text, manifest)

	def test_worker_identity_refusal(self):
		with tempfile.TemporaryDirectory() as temp:
			b = object.__new__(module.Bootstrap)
			b.ops = Path(temp)
			b.a = type('Args', (), {'worker_pid': 42, 'worker_command': 'owned worker'})()
			with patch.object(module, 'command', return_value='user API'), patch.object(module.os, 'kill') as kill:
				with self.assertRaisesRegex(RuntimeError, 'identity mismatch'):
					b.stop_worker()
				kill.assert_not_called()

	def test_cleanup_is_bounded_and_resumes_worker_on_error(self):
		b = object.__new__(module.Bootstrap)
		calls = []
		b.stop_worker = lambda: calls.append('stop')
		b.start_worker = lambda: calls.append('start')
		def run(name, args):
			calls.append(args)
			if name == 'queue-cleanup':
				raise RuntimeError('fixture')
		b.run = run
		with self.assertRaisesRegex(RuntimeError, 'fixture'):
			b.cleanup()
		self.assertEqual(calls, ['stop', ['cleanup', '--older-than-seconds', '86400', '--limit', '100000', '--apply'], 'start'])

	def test_durable_atomic_and_one_time_stage(self):
		with tempfile.TemporaryDirectory() as temp:
			path = Path(temp) / 'state.json'
			module.atomic(path, {'completed': ['full']})
			self.assertEqual(module.read(path), {'completed': ['full']})
			b = object.__new__(module.Bootstrap)
			b.state = {'completed': []}
			calls = []
			b.run = lambda name, args: calls.append(name)
			b.save = lambda stage: None
			b.stage('replay', ['worker', '--once', '--replay-from', '1'])
			b.stage('replay', ['worker', '--once', '--replay-from', '1'])
			self.assertEqual(calls, ['replay'])

	def test_repeated_online_failure_blocks_acceptance_without_leaking_token(self):
		with tempfile.TemporaryDirectory() as temp:
			b = object.__new__(module.Bootstrap)
			b.ops = Path(temp)
			token = b.ops / 'token'
			token.write_text('private-test-token')
			b.a = type('Args', (), {'reader_token': token, 'api_url': 'http://example.invalid'})()
			b.state = {}
			error = module.urllib.error.HTTPError('http://example.invalid', 503, 'fixture', {}, None)
			self.addCleanup(error.close)
			with patch.object(module.urllib.request, 'urlopen', side_effect=error), patch.object(module.time, 'sleep'):
				b.api_smoke()
			self.assertTrue(b.state['query_acceptance'].startswith('blocked:'))
			blocked = (b.ops / 'acceptance-blocked.json').read_text()
			self.assertEqual(len(json.loads(blocked)['attempts']), 3)
			self.assertNotIn('private-test-token', blocked)

	def test_artifact_retirement_requires_old_completed_superseded_rolling_source(self):
		with tempfile.TemporaryDirectory() as temp:
			b = object.__new__(module.Bootstrap)
			b.root = Path(temp)
			b.ops = b.root / 'bootstrap'
			for name in ('bootstrap', 'artifacts', 'imports'):
				(b.root / name).mkdir()
			b.source = b.root / 'original.part'
			b.source.write_bytes(b'full')
			now = module.dt.datetime.now(module.UTC)
			b.spansh_coverage = lambda: {'chain': {'covered_until': now.isoformat()}}
			old = (now - module.dt.timedelta(days=32)).isoformat()
			for identity, kind, complete in (('old-rolling', 'day', True), ('full', 'full', True), ('unfinished', 'week', False), ('latest', 'month', True)):
				module.atomic(b.root / 'artifacts' / (identity + '.manifest.json'), {'kind': kind, 'bytes': 1, 'coverage_end': now.isoformat() if identity == 'latest' else old})
				artifact = b.root / 'artifacts' / (identity + '.artifact')
				artifact.write_bytes(b'x')
				module.atomic(artifact.with_name(identity + '.complete.json'), 'fixture-sha')
				checkpoint = b.root / 'imports' / (identity + '-scope.json')
				module.atomic(checkpoint, {'complete': complete})
				for path in (artifact, checkpoint):
					module.os.utime(path, (now.timestamp() - 32 * 86400,) * 2)
			b.retire_artifacts()
			self.assertTrue((b.root / 'artifacts/old-rolling.artifact').exists())
			with patch.object(b, 'spansh_coverage', return_value={'chain': {'legacy_watermark': now.isoformat()}}):
				b.retire_artifacts(apply=True)
				self.assertTrue((b.root / 'artifacts/old-rolling.artifact').exists())
			b.retire_artifacts(apply=True)
			self.assertFalse((b.root / 'artifacts/old-rolling.artifact').exists())
			for identity in ('full', 'unfinished', 'latest'):
				self.assertTrue((b.root / 'artifacts' / (identity + '.artifact')).exists())
			self.assertTrue((b.root / 'artifacts/old-rolling.complete.json').exists())
			self.assertTrue((b.root / 'artifacts/old-rolling.manifest.json').exists())
			self.assertTrue((b.root / 'artifacts/old-rolling.retired.json').exists())

	def resume_fixture(self, temp):
		b = object.__new__(module.Bootstrap)
		b.root = Path(temp)
		b.ops = b.root / 'bootstrap'
		b.ops.mkdir()
		(b.root / 'imports').mkdir()
		b.scope = {'center_ly': [1., 2., 3.], 'half_extent_ly': 500.}
		b.manifest = dict(url='https://example.invalid/full.gz', bytes=1, sha256=None, etag='"pin"', encoding='gzip', kind='full', coverage_start='1970-01-01T00:00:00Z', coverage_end='2020-01-01T00:00:00Z')
		b.base = ['fake-sync', '--root', str(b.root)]
		b.state = {'completed': ['adopt', 'baseline'], 'stage': 'replay-after-baseline', 'command_pid': 41, 'supervisor_pid': 42}
		marker = {'id': 'upgrade-one', 'version': 1, 'stage': 'replay-after-baseline', 'scope_sha256': 'scope', 'config_sha256': 'config',
			'artifact_id': module.artifact_identity(b.manifest), 'old_pid': 41, 'old_supervisor_pid': 42, 'old_argv': b.base + ['worker', '--once', '--replay-from', '1'], 'durable_ack': 123}
		module.atomic(b.ops / 'resume-marker.json', marker)
		module.atomic(b.root / 'ack.json', 123)
		module.atomic(b.root / 'imports' / (module.artifact_identity(b.manifest) + '-' + module.scope_identity(b.scope) + '.json'), {'complete': True, 'scope_hash': module.scope_identity(b.scope)})
		return b, marker

	def test_ordinary_initial_replay_starts_at_one_and_failure_stays_failure(self):
		with tempfile.TemporaryDirectory() as temp:
			b, _ = self.resume_fixture(temp)
			(b.ops / 'resume-marker.json').unlink()
			with patch.object(module, 'command', return_value=''):
				b.prepare_resume('scope', 'config')
			self.assertEqual(b.first_replay_args(), ['worker', '--once', '--replay-from', '1'])
			b.run = lambda *args: (_ for _ in ()).throw(RuntimeError('ordinary child failure'))
			with self.assertRaisesRegex(RuntimeError, 'ordinary child failure'):
				b.stage('replay-after-baseline', b.first_replay_args())
			self.assertEqual(b.state['completed'], ['adopt', 'baseline'])

	def test_resume_survives_repeated_crashes_and_does_not_reset_ack(self):
		with tempfile.TemporaryDirectory() as temp:
			b, _ = self.resume_fixture(temp)
			with patch.object(module, 'command', return_value=''):
				b.prepare_resume('scope', 'config')
				self.assertEqual(b.first_replay_args(), ['worker', '--once'])
				b.state.update(stage='failed', command_pid=None, supervisor_pid=99)
				module.atomic(b.root / 'ack.json', 456)
				b.prepare_resume('scope', 'config')
				self.assertEqual(b.first_replay_args(), ['worker', '--once'])
			self.assertEqual(module.read(b.root / 'ack.json'), 456)
			self.assertEqual(b.state['completed'], ['adopt', 'baseline'])
			# A completed first replay must not reject the intentional second reset.
			b.state['completed'].append('replay-after-baseline')
			module.atomic(b.root / 'ack.json', 1)
			b.prepare_resume('scope', 'config')
			self.assertFalse(b.resume_first)

	def test_invalid_markers_and_ack_regression_rejected(self):
		for field, value in (('scope_sha256', 'wrong'), ('config_sha256', 'wrong'), ('artifact_id', 'wrong'), ('stage', 'other'), ('old_pid', 99), ('old_supervisor_pid', 99), ('old_argv', ['user-api']), ('durable_ack', 122)):
			with self.subTest(field=field), tempfile.TemporaryDirectory() as temp:
				b, marker = self.resume_fixture(temp)
				marker[field] = value
				module.atomic(b.ops / 'resume-marker.json', marker)
				with patch.object(module, 'command', return_value=''), self.assertRaises(RuntimeError):
					b.prepare_resume('scope', 'config')
		with tempfile.TemporaryDirectory() as temp:
			b, marker = self.resume_fixture(temp)
			with patch.object(module, 'command', return_value=''):
				b.prepare_resume('scope', 'config')
				module.atomic(b.root / 'ack.json', 122)
				with self.assertRaisesRegex(RuntimeError, 'regressed'):
					b.prepare_resume('scope', 'config')

	def test_resume_rejects_live_old_owner_or_child_and_locked_worker(self):
		for active in (41, 42):
			with tempfile.TemporaryDirectory() as temp:
				b, _ = self.resume_fixture(temp)
				with patch.object(module, 'command', side_effect=lambda pid: 'live' if pid == active else ''), self.assertRaisesRegex(RuntimeError, 'still active'):
					b.prepare_resume('scope', 'config')
		with tempfile.TemporaryDirectory() as temp:
			b, _ = self.resume_fixture(temp)
			with module.exclusive_lease(b.root / 'worker.lock'), patch.object(module, 'command', return_value=''), self.assertRaisesRegex(RuntimeError, 'another owner'):
				b.prepare_resume('scope', 'config')

	def test_lease_survives_parent_close_until_child_exits(self):
		with tempfile.TemporaryDirectory() as temp:
			path = Path(temp) / 'lease'
			with module.exclusive_lease(path) as lease:
				child = subprocess.Popen([sys.executable, '-c', 'import sys;print("ready",flush=True);sys.stdin.read(1)'], pass_fds=(lease.fileno(),), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
				self.assertEqual(child.stdout.readline().strip(), 'ready')
			try:
				with self.assertRaisesRegex(RuntimeError, 'another owner'):
					with module.exclusive_lease(path):
						pass
			finally:
				child.communicate('x', timeout=5)
			with module.exclusive_lease(path):
				pass

	def test_repeated_upgrade_has_new_binding_and_stays_in_resume_mode(self):
		with tempfile.TemporaryDirectory() as temp:
			b, marker = self.resume_fixture(temp)
			with patch.object(module, 'command', return_value=''):
				b.prepare_resume('scope', 'config')
				b.state.update(command_pid=51, supervisor_pid=52, stage='replay-after-baseline', command_argv=b.base + ['worker', '--once'])
				module.atomic(b.root / 'ack.json', 456)
				marker.update(id='upgrade-two', old_pid=51, old_supervisor_pid=52, durable_ack=456, old_argv=b.base + ['worker', '--once'])
				module.atomic(b.ops / 'resume-marker.json', marker)
				b.prepare_resume('scope', 'config')
			self.assertEqual(b.first_replay_args(), ['worker', '--once'])
			self.assertEqual(len(module.read(b.ops / 'resume-accepted.json')), 2)

	def test_accepted_marker_change_or_removal_cannot_reset_replay(self):
		with tempfile.TemporaryDirectory() as temp:
			b, marker = self.resume_fixture(temp)
			with patch.object(module, 'command', return_value=''):
				b.prepare_resume('scope', 'config')
				marker['durable_ack'] = 124
				module.atomic(b.ops / 'resume-marker.json', marker)
				with self.assertRaisesRegex(RuntimeError, 'was changed'):
					b.prepare_resume('scope', 'config')
				(b.ops / 'resume-marker.json').unlink()
				with self.assertRaisesRegex(RuntimeError, 'marker missing'):
					b.prepare_resume('scope', 'config')

	def test_duplicate_supervisor_owner_refused_before_work(self):
		with tempfile.TemporaryDirectory() as temp:
			ops = Path(temp) / 'bootstrap'
			ops.mkdir()
			with module.exclusive_lease(ops / 'supervisor.lock'), self.assertRaises(BlockingIOError):
				module.Bootstrap(type('Args', (), {'root': Path(temp)})())

	def test_run_nonzero_exit_never_becomes_completed_stage(self):
		with tempfile.TemporaryDirectory() as temp:
			b = object.__new__(module.Bootstrap)
			b.ops = Path(temp)
			b.base = [sys.executable, '-c', 'raise SystemExit(3)']
			b.invariant = lambda: None
			b.save = lambda *args, **kwargs: None
			b.state = {'completed': ['adopt', 'baseline']}
			with self.assertRaisesRegex(RuntimeError, 'exited 3'):
				b.stage('replay-after-baseline', [])
			self.assertEqual(b.state['completed'], ['adopt', 'baseline'])

	def test_accepted_resume_never_signals_configured_original_worker(self):
		class ReachedReport(Exception):
			pass
		with tempfile.TemporaryDirectory() as temp:
			b, _ = self.resume_fixture(temp)
			with patch.object(module, 'command', return_value=''):
				b.prepare_resume('scope', 'config')
			b.a = type('Args', (), {'archive_from': '2020-01-01', 'archive_until': '2020-01-02'})()
			calls = []
			b.run = lambda name, args, **kwargs: calls.append((name, args)) or 0
			b.save = lambda *args, **kwargs: None
			b.stop_worker = lambda: self.fail('accepted resume must not signal configured original PID')
			b.start_worker = lambda: None
			b.discover = lambda: b.ops / 'archives.json'
			b.report = lambda: (_ for _ in ()).throw(ReachedReport())
			module.atomic(b.ops / 'download-validation.json', {})
			with self.assertRaises(ReachedReport):
				b.bootstrap()
			self.assertEqual(calls[0], ('replay-after-baseline', ['worker', '--once']))
			self.assertIn('replay-after-archives', b.state['completed'])


if __name__ == '__main__':
	unittest.main()
