#!/usr/bin/env python3
"""Resumable operator-owned galaxy bootstrap; never manages API/PG/capture.

External curl exit is recorded only when known; full artifact verification is required.
No download is started.
State/logs are private under ROOT/bootstrap; foreground by default. Safe to resume.
"""
import argparse
import contextlib
import datetime as dt
import fcntl
import json
import math
import hashlib
import os
from pathlib import Path
import signal
import subprocess
import time
import urllib.error
import urllib.request

FAMILIES = ('Journal.FSDJump Journal.Location Journal.CarrierJump Journal.Scan '
	'Journal.Docked Journal.FSSBodySignals Journal.FSSAllBodiesFound '
	'Journal.FSSDiscoveryScan Journal.FSSSignalDiscovered Journal.SAASignalsFound '
	'Journal.ScanBaryCentre Journal.CodexEntry Journal.ApproachSettlement '
	'Journal.NavBeaconScan Journal.NavRoute Journal.DockingGranted '
	'Journal.DockingDenied Journal.ScanOrganic Outfitting Shipyard Commodity '
	'Journal.FCMaterials CAPI.FCMaterials').split()
UTC = dt.timezone.utc


def read(path):
	return json.loads(Path(path).read_text())


def atomic(path, value):
	path = Path(path)
	tmp = path.with_suffix('.tmp')
	with tmp.open('w') as stream:
		json.dump(value, stream, separators=(',', ':'))
		stream.write('\n')
		stream.flush()
		os.fsync(stream.fileno())
	os.replace(tmp, path)
	fd = os.open(path.parent, os.O_RDONLY)
	try:
		os.fsync(fd)
	finally:
		os.close(fd)


def artifact_identity(manifest):
	fields = 'url bytes sha256 etag encoding kind coverage_start coverage_end'.split()
	return hashlib.sha256(json.dumps({k: manifest[k] for k in fields}, separators=(',', ':')).encode()).hexdigest()


def scope_identity(scope):
	return hashlib.sha256(json.dumps(scope, separators=(',', ':')).encode()).hexdigest()


@contextlib.contextmanager
def exclusive_lease(path):
	# Pass this descriptor to a child: it retains the lease if the supervisor dies
	# even in the narrow window before its PID can be published to state.json.
	with Path(path).open('a+') as lease:
		try:
			fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
		except BlockingIOError as error:
			raise RuntimeError('another owner or child still holds ' + str(path)) from error
		yield lease


def command(pid):
	p = subprocess.run(['ps', '-p', str(pid), '-o', 'command='], capture_output=True, text=True)
	if p.returncode not in (0, 1):
		raise RuntimeError('cannot inspect process identity: ' + p.stderr)
	return p.stdout.strip()


def validate_headers(text, manifest):
	# Validate final response, not an interim proxy/redirect block.
	blocks = text.replace('\r\n', '\n').strip().split('\n\n')
	lines = blocks[-1].splitlines()
	if not lines or lines[0].split()[1] not in ('200', '206'):
		raise ValueError('download final HTTP response is not 200/206')
	headers = dict(line.split(':', 1) for line in lines[1:] if ':' in line)
	headers = {k.lower(): v.strip() for k, v in headers.items()}
	if headers.get('etag') != manifest['etag']:
		raise ValueError('download ETag mismatch')
	if lines[0].split()[1] == '200':
		if int(headers['content-length']) != manifest['bytes']:
			raise ValueError('download length mismatch')
	else:
		start_end, total = headers['content-range'].removeprefix('bytes ').split('/')
		start, end = map(int, start_end.split('-'))
		if int(total) != manifest['bytes'] or end + 1 != int(total) or int(headers['content-length']) != end - start + 1:
			raise ValueError('download range mismatch')


class Bootstrap:
	def __init__(self, args):
		self.a = args
		self.root = args.root.resolve()
		self.ops = self.root / 'bootstrap'
		self.ops.mkdir(exist_ok=True)
		self.lock = (self.ops / 'supervisor.lock').open('a+')
		try:
			fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
		except BaseException:
			self.lock.close()
			raise
		self.manifest = read(self.root / 'baseline-manifest.json')
		self.scope_bytes = (self.root / 'scope.json').read_bytes()
		self.scope = json.loads(self.scope_bytes)
		self.budget = read(self.root / 'storage-budget.json')
		self.source = Path(self.budget['source']['path'])
		if self.scope['half_extent_ly'] != 500.0 or len(self.scope['center_ly']) != 3 or not all(math.isfinite(v) for v in self.scope['center_ly']):
			raise RuntimeError('scope must contain finite coordinates and approved 500 Ly extent')
		if self.budget['full_manifest'] != self.manifest or self.budget['margin_bytes'] < 21474836480:
			raise RuntimeError('original full pin / margin mismatch')
		self.base = [str(args.binary.resolve()), '--root', str(self.root), '--database-url', args.database_url,
			'--database-volume', str(args.database_volume), '--disk-reserve-bytes', '10737418240']
		self.statepath = self.ops / 'state.json'
		self.state = read(self.statepath) if self.statepath.exists() else {'completed': [], 'failures': []}
		identity = hashlib.sha256(self.scope_bytes).hexdigest()
		if self.state.get('scope_sha256', identity) != identity:
			raise RuntimeError('scope changed across supervisor restarts')
		config_identity = hashlib.sha256(args.config.read_bytes()).hexdigest()
		if self.state.get('config_sha256', config_identity) != config_identity:
			raise RuntimeError('bootstrap runtime config changed across restarts')
		self.prepare_resume(identity, config_identity)
		self.state.update(supervisor_pid=os.getpid(), binary=self.base[0], scope_sha256=identity, config_sha256=config_identity)
		self.worker = None
		self.save('starting')

	def prepare_resume(self, scope_sha256, config_sha256):
		"""Accept only an operator-written, quiescent, bound upgrade intent.

		No process is signaled here. Accepted intents remain durable so crashes
		and repeated upgrades never revert a resumed replay to --replay-from 1.
		"""
		self.resume_first = False
		with exclusive_lease(self.ops / 'stage-child.lock'):
			pass
		path = self.ops / 'resume-marker.json'
		if not path.exists():
			previous_pid = self.state.get('command_pid')
			if previous_pid and command(previous_pid):
				raise RuntimeError('previous child still active; refusing duplicate child')
			if self.state.get('resume_first_worker') and 'replay-after-baseline' not in self.state['completed']:
				raise RuntimeError('accepted resume marker missing; refusing to reset replay')
			return
		marker = read(path)
		marker_id = marker.get('id')
		if not isinstance(marker_id, str) or not 1 <= len(marker_id) <= 100:
			raise RuntimeError('invalid resume marker id')
		bindings = {'version': 1, 'stage': 'replay-after-baseline',
			'scope_sha256': scope_sha256, 'config_sha256': config_sha256,
			'artifact_id': artifact_identity(self.manifest)}
		if any(marker.get(k) != v for k, v in bindings.items()):
			raise RuntimeError('resume marker binding mismatch')
		if not {'adopt', 'baseline'}.issubset(self.state['completed']):
			raise RuntimeError('resume requires completed adopt and baseline')
		checkpoint = self.root / 'imports' / (bindings['artifact_id'] + '-' + scope_identity(self.scope) + '.json')
		if not checkpoint.exists() or not read(checkpoint).get('complete') or read(checkpoint).get('scope_hash') != scope_identity(self.scope):
			raise RuntimeError('resume baseline checkpoint incomplete or wrong scope')
		allowed = [self.base + ['worker', '--once', '--replay-from', '1'], self.base + ['worker', '--once']]
		if marker.get('old_argv') not in allowed:
			raise RuntimeError('resume old command mismatch')
		for field in ('old_pid', 'old_supervisor_pid', 'durable_ack'):
			if type(marker.get(field)) is not int or marker[field] < (0 if field == 'durable_ack' else 1):
				raise RuntimeError('invalid resume numeric binding: ' + field)
		accepted_path = self.ops / 'resume-accepted.json'
		accepted = read(accepted_path) if accepted_path.exists() else {}
		digest = hashlib.sha256(json.dumps(marker, sort_keys=True, separators=(',', ':')).encode()).hexdigest()
		prior = accepted.get(marker_id)
		if prior and prior['digest'] != digest:
			raise RuntimeError('accepted resume marker was changed')
		if prior and marker['stage'] in self.state['completed']:
			return
		ack = read(self.root / 'ack.json')
		if type(ack) is not int or ack < marker['durable_ack'] or (not prior and ack != marker['durable_ack']):
			raise RuntimeError('durable ack differs from resume handoff or regressed')
		if not prior:
			if self.state.get('stage') != marker['stage'] or self.state.get('command_pid') != marker['old_pid'] or self.state.get('supervisor_pid') != marker['old_supervisor_pid']:
				raise RuntimeError('resume marker does not match old owner/stage/PID')
			if self.state.get('command_argv', marker['old_argv']) != marker['old_argv']:
				raise RuntimeError('recorded old command differs from resume marker')
			if command(marker['old_pid']) or command(marker['old_supervisor_pid']):
				raise RuntimeError('old child/supervisor still active; parent must quiesce them first')
			with exclusive_lease(self.root / 'worker.lock'):
				pass
			accepted[marker_id] = {'digest': digest, 'marker': marker, 'accepted_at': dt.datetime.now(UTC).isoformat()}
			atomic(accepted_path, accepted)
		if marker['stage'] not in self.state['completed']:
			# A previous resumed child may outlive its supervisor. The inherited
			# stage lease is authoritative; the PID check also covers v1 children.
			previous_pid = self.state.get('command_pid')
			if previous_pid and command(previous_pid):
				raise RuntimeError('previous stage child still active; refusing duplicate child')
			with exclusive_lease(self.root / 'worker.lock'):
				pass
			self.resume_first = True
			self.state['resume_first_worker'] = True
			self.state['active_resume_marker'] = marker_id

	def first_replay_args(self):
		return ['worker', '--once'] if self.resume_first else ['worker', '--once', '--replay-from', '1']

	def save(self, stage, **extra):
		if self.source.exists():
			n = self.source.stat().st_size
			self.state.update(downloaded_bytes=n, remaining_bytes=max(0, self.manifest['bytes'] - n))
		self.state.update(stage=stage, updated_at=dt.datetime.now(UTC).isoformat(), **extra)
		atomic(self.statepath, self.state)
		print(json.dumps({'stage': stage, **extra}), flush=True)

	def invariant(self):
		if (self.root / 'scope.json').read_bytes() != self.scope_bytes:
			raise RuntimeError('scope changed during bootstrap')
		st = self.source.stat()
		if (st.st_dev, st.st_ino) != (self.budget['source']['dev'], self.budget['source']['ino']):
			raise RuntimeError('pinned source inode replaced')
		if st.st_size > self.manifest['bytes']:
			raise RuntimeError('pinned source grew beyond expected bytes')
		return st.st_size

	def run(self, name, args, check=True):
		self.invariant()
		with exclusive_lease(self.ops / 'stage-child.lock') as lease:
			self.save(name, command_argv=self.base + args)
			with (self.ops / (name + '.log')).open('a') as out, (self.ops / (name + '.err')).open('a') as err:
				process = subprocess.Popen(self.base + args, stdout=out, stderr=err, pass_fds=(lease.fileno(),))
				self.save(name, command_pid=process.pid)
				while process.poll() is None:
					try:
						process.wait(timeout=60)
					except subprocess.TimeoutExpired:
						self.invariant()
				code = process.returncode
			self.save(name, last_command_exit=code, command_pid=None)
		if check and code:
			raise RuntimeError(f'{name} exited {code}; see {self.ops / (name + ".err")}')
		return code

	def stage(self, name, args):
		if name not in self.state['completed']:
			self.run(name, args)
			self.state['completed'].append(name)
			self.save(name + '-complete')

	def wait_download(self):
		while True:
			n = self.invariant()
			cmd = command(self.a.download_pid)
			if cmd and not ('curl ' in cmd and str(self.source.name) in cmd and self.manifest['url'] in cmd):
				raise RuntimeError('download PID reused; cannot establish transfer completion')
			receipt = self.root / 'download-exit.json'
			if n == self.manifest['bytes'] and not cmd:
				if receipt.exists():
					r = read(receipt)
					if r != {'pid': self.a.download_pid, 'exit_code': 0, 'bytes': self.manifest['bytes'], 'etag': self.manifest['etag']}:
						raise RuntimeError('external downloader reported unsuccessful or mismatched transfer')
				validate_headers(self.a.headers.read_text(), self.manifest)
				atomic(self.ops / 'download-validation.json', {'curl_exit_code': 0 if receipt.exists() else None,
					'bytes': n, 'etag': self.manifest['etag'], 'headers_match': True,
					'downloader_closed': True, 'gzip_crc_eof_verified': False,
					'status': 'candidate: adoption SHA and full import CRC/EOF still required'})
				break
			if not cmd and n != self.manifest['bytes']:
				raise RuntimeError('external downloader stopped before pinned length; no automatic duplicate/resume')
			self.save('waiting-download', downloaded_bytes=n, remaining_bytes=self.manifest['bytes'] - n,
				exit_receipt_available=receipt.exists())
			time.sleep(60)

	def stop_worker(self):
		owned = self.ops / 'worker.json'
		if owned.exists():
			r = read(owned)
			pid, expected = r['pid'], r['command']
		else:
			pid, expected = self.a.worker_pid, self.a.worker_command
		actual = command(pid)
		if not actual:
			return
		if actual != expected:
			raise RuntimeError(f'worker PID {pid} identity mismatch; refusing signal')
		os.kill(pid, signal.SIGINT)
		time.sleep(5)
		if command(pid) == expected:
			os.kill(pid, signal.SIGTERM)
			for _ in range(10):
				if command(pid) != expected:
					break
				time.sleep(1)
		if command(pid) == expected:
			raise RuntimeError('owned worker did not stop on TERM; no forced kill')
		if self.worker is not None:
			self.worker.wait(timeout=5)

	def start_worker(self):
		owned = self.ops / 'worker.json'
		if owned.exists():
			r = read(owned)
			if command(r['pid']) == r['command']:
				return
		out = (self.ops / 'worker.log').open('a')
		err = (self.ops / 'worker.err').open('a')
		self.worker = subprocess.Popen(self.base + ['worker'], stdout=out, stderr=err, start_new_session=True)
		out.close()
		err.close()
		time.sleep(2)
		if self.worker.poll() is not None:
			raise RuntimeError('owned maintenance worker failed to start; inspect worker.err')
		atomic(owned, {'pid': self.worker.pid, 'command': command(self.worker.pid),
			'log': str(self.ops / 'worker.log'), 'err': str(self.ops / 'worker.err')})

	def discover(self):
		plan = self.ops / 'archives.json'
		if plan.exists():
			return plan
		# One finite probe per family/date. Preserve successful pins despite missing families.
		all_manifests, missing = [], []
		day = dt.date.fromisoformat(self.a.archive_from)
		end = dt.date.fromisoformat(self.a.archive_until)
		if not (day < end <= dt.datetime.now(UTC).date()) or (end - day).days > 31:
			raise RuntimeError('archive range must be 1..31 finalized days, until exclusive')
		while day < end:
			date = day.isoformat()
			until = (day + dt.timedelta(days=1)).isoformat()
			for family in FAMILIES:
				name = 'discover-' + date + '-' + family
				output = self.ops / (name + '.json')
				attempt = self.ops / (name + '.attempt.json')
				if not output.exists() and not attempt.exists():
					atomic(attempt, {'started': dt.datetime.now(UTC).isoformat()})
					code = self.run(name, ['discover-archives', '--from', date, '--until', until,
						'--families', family, '--output', str(output)], check=False)
					atomic(attempt, {'exit_code': code})
				if output.exists():
					all_manifests.extend(read(output))
				else:
					missing.append({'date': date, 'family': family, 'diagnostic': str(self.ops / (name + '.err'))})
			day += dt.timedelta(days=1)
		atomic(self.ops / 'archive-missing.json', missing)
		if not all_manifests:
			raise RuntimeError('no finalized archives discovered; inspect per-family errors')
		all_manifests.sort(key=lambda a: ('/Journal.' not in a['url'], a['coverage_start'], a['url']))
		atomic(plan, all_manifests)
		return plan

	def sql_report(self):
		x, y, z = map(float, self.scope['center_ly'])
		query = f"""SELECT json_build_object(
		'systems', (SELECT count(*) FROM edda_galaxy.entity WHERE kind='system'),
		'overlay_bodies', (SELECT count(*) FROM edda_galaxy.entity WHERE kind='body'),
		'stations', (SELECT count(*) FROM edda_galaxy.entity WHERE kind='station'),
		'baseline_systems', (SELECT count(*) FROM edda_galaxy.system_record_location),
		'baseline_payload_bytes', (SELECT coalesce(sum(octet_length(payload)),0) FROM edda_galaxy.system_record_chunk),
		'baseline_raw_system_bytes', (SELECT coalesce(sum(raw_system_bytes),0) FROM edda_galaxy.system_record_chunk),
		'outside_box_systems', (SELECT count(*) FROM edda_galaxy.entity WHERE kind='system' AND data ? 'coords'
		AND (abs((data->'coords'->>0)::float8-({x!r}))>500
		OR abs((data->'coords'->>1)::float8-({y!r}))>500 OR abs((data->'coords'->>2)::float8-({z!r}))>500)))"""
		result = subprocess.run(['psql', self.a.database_url, '-XAt', '-v', 'ON_ERROR_STOP=1', '-c', query], check=True, capture_output=True, text=True)
		r = json.loads(result.stdout)
		atomic(self.ops / 'counts.json', r)
		if r['outside_box_systems']:
			raise RuntimeError('out-of-box systems retained; no automatic deletion')

	def api_smoke(self):
		attempts = []
		for attempt in range(3):
			try:
				token = self.a.reader_token.read_text().strip()
				body = json.dumps({'radius_ly': 1000, 'limit': 5, 'filter': {'commodity': 'gold'}}).encode()
				req = urllib.request.Request(self.a.api_url + '/v1/galaxy/search/markets', data=body,
					headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
				started = time.monotonic()
				with urllib.request.urlopen(req, timeout=15) as response:
					result = json.load(response)
				atomic(self.ops / 'query-smoke.json', {'elapsed_seconds': time.monotonic() - started, 'response': result})
				self.state['query_acceptance'] = 'accepted'
				(self.ops / 'acceptance-blocked.json').unlink(missing_ok=True)
				return
			except Exception as error:
				# Never serialize credentials/request headers or exception text.
				is_timeout = isinstance(error, TimeoutError) or isinstance(getattr(error, 'reason', None), TimeoutError)
				code = getattr(error, 'code', None)
				attempts.append({'error_type': type(error).__name__, 'http_status': code, 'timeout': is_timeout})
				atomic(self.ops / 'query-smoke-error.json', {'attempts': attempts})
				if code is None and not is_timeout:
					self.state['query_acceptance'] = 'offline-or-unconfigured; operator-managed API'
					return
				if attempt < 2:
					time.sleep(60)
		self.state['query_acceptance'] = 'blocked: repeated online HTTP failure or query timeout'
		atomic(self.ops / 'acceptance-blocked.json', {'attempts': attempts,
			'issue': 'Full-region gold query fails repeatedly; bootstrap acceptance unresolved. Keep capture/worker running; parent query fix required.'})

	def report(self):
		self.run('storage', ['storage-report'])
		self.sql_report()
		self.api_smoke()

	def spansh_coverage(self):
		result = subprocess.run(self.base + ['status', '--spansh-coverage'],
			capture_output=True, text=True, timeout=15)
		if result.returncode != 0:
			raise RuntimeError('could not read local Spansh coverage')
		return json.loads(result.stdout)

	def retire_artifacts(self, apply=False, limit=2):
		"""Retire bounded obsolete rolling downloads, preserving manifests/receipts.

		Full sources, archives, partials and every uncompleted import are excluded.
		All three client locks prevent retirement racing download/import/reconcile.
		"""
		cutoff = time.time() - 30 * 86400
		retired = []
		with contextlib.ExitStack() as stack:
			for name in ('reconcile.lock', 'download.lock', 'import.lock'):
				lock = stack.enter_context((self.root / name).open('a+'))
				fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
			covered_until = self.spansh_coverage()['chain'].get('covered_until')
			coverage = dt.datetime.fromisoformat(covered_until.replace('Z', '+00:00')) if covered_until else None
			for manifest_path in sorted((self.root / 'artifacts').glob('*.manifest.json')):
				manifest = read(manifest_path)
				if manifest['kind'] not in ('day', 'week', 'month'):
					continue
				identity = manifest_path.name.removesuffix('.manifest.json')
				artifact = manifest_path.with_name(identity + '.artifact')
				receipt = manifest_path.with_name(identity + '.complete.json')
				checkpoints = list((self.root / 'imports').glob(identity + '-*.json'))
				end = dt.datetime.fromisoformat(manifest['coverage_end'].replace('Z', '+00:00'))
				if not artifact.exists() or artifact.is_symlink() or not receipt.exists():
					continue
				if end.timestamp() >= cutoff or coverage is None or coverage <= end or artifact.stat().st_mtime >= cutoff:
					continue
				if not checkpoints or not all(read(p).get('complete') and p.stat().st_mtime < cutoff for p in checkpoints):
					continue
				if artifact.stat().st_size != manifest['bytes'] or artifact.stat().st_ino == self.source.stat().st_ino:
					raise RuntimeError('refuse unexpected retirement size or original source inode')
				entry = {'artifact': identity, 'bytes': artifact.stat().st_size, 'retired_at': dt.datetime.now(UTC).isoformat(),
					'sha256': read(receipt), 'policy': 'completed rolling artifact superseded and retained >=30 days'}
				retired.append(entry)
				if apply:
					# Durable intent first; recovery can distinguish deliberate source retirement.
					atomic(manifest_path.with_name(identity + '.retired.json'), entry)
					artifact.unlink()
					fd = os.open(artifact.parent, os.O_RDONLY)
					try:
						os.fsync(fd)
					finally:
						os.close(fd)
				if len(retired) >= limit:
					break
		atomic(self.ops / ('artifact-retirement-applied.json' if apply else 'artifact-retirement-dry.json'), retired)

	def cleanup(self):
		# Only called after baseline + BOTH replays + catch-up are durable.
		self.stop_worker()
		try:
			self.run('queue-cleanup', ['cleanup', '--older-than-seconds', '86400', '--limit', '100000', '--apply'])
		finally:
			self.start_worker()
		cutoff = (dt.datetime.now(UTC) - dt.timedelta(days=30)).isoformat()
		self.run('purge-dry', ['purge', '--before', cutoff, '--limit', '1000'])
		self.run('purge', ['purge', '--before', cutoff, '--limit', '1000', '--apply'])
		self.run('compact-dry', ['compact-records', '--limit', '2'])
		self.retire_artifacts()
		self.retire_artifacts(apply=True)

	def bootstrap(self):
		if 'baseline' not in self.state['completed']:
			self.wait_download()
			self.stage('adopt', ['adopt', '--manifest', str(self.root / 'baseline-manifest.json'), '--input', str(self.source)])
			self.stage('baseline', ['import', '--manifest', str(self.root / 'baseline-manifest.json')])
		# Complete flag is only published after decoder EOF and DB commits.
		artifact_id = artifact_identity(self.manifest)
		scope_id = scope_identity(self.scope)
		checkpoint = self.root / 'imports' / f'{artifact_id}-{scope_id}.json'
		if not checkpoint.exists() or not read(checkpoint).get('complete') or read(checkpoint).get('scope_hash') != scope_id:
			raise RuntimeError('no completed baseline import checkpoint')
		if 'replay-after-archives' not in self.state['completed']:
			if not self.resume_first and 'replay-after-baseline' not in self.state['completed']:
				self.stop_worker()
			self.stage('replay-after-baseline', self.first_replay_args())
			plan = self.discover()
			self.stage('catch-up', ['catch-up', '--manifests', str(plan), '--from', self.a.archive_from + 'T00:00:00Z', '--until', self.a.archive_until + 'T00:00:00Z'])
			self.stage('replay-after-archives', ['worker', '--once', '--replay-from', '1'])
		validation = read(self.ops / 'download-validation.json')
		validation.update(gzip_crc_eof_verified=True, artifact_sha256_verified=True, status='verified full artifact and completed scoped import')
		atomic(self.ops / 'download-validation.json', validation)
		self.start_worker()
		while 'initial-maintain' not in self.state['completed']:
			code = self.run('initial-maintain', ['maintain', '--once'], check=False)
			if not code:
				self.state['completed'].append('initial-maintain')
				self.save('initial-maintain-complete')
				break
			self.save('maintenance-retry-pending', maintenance_last_exit=code)
			for _ in range(60):
				time.sleep(60)
				self.invariant()
				self.start_worker()
		self.report()
		self.cleanup()
		self.save('bootstrap-acceptance-blocked' if self.state.get('query_acceptance', '').startswith('blocked:') else 'bootstrap-complete', coverage='partial: selected finalized families; EDDN delivery and client restart gaps remain')
		next_maintain = time.monotonic() + 21600
		next_cleanup = time.monotonic() + 3600
		while True:
			time.sleep(60)
			self.invariant()
			self.start_worker()
			if time.monotonic() >= next_maintain:
				code = self.run('periodic-maintain', ['maintain', '--once'], check=False)
				next_maintain = time.monotonic() + (3600 if code else 21600)
				self.state['maintenance_last_exit'] = code
			if time.monotonic() >= next_cleanup:
				self.cleanup()
				self.report()
				next_cleanup = time.monotonic() + 3600
			self.save('maintenance-active')


def main():
	p = argparse.ArgumentParser(description=__doc__)
	p.add_argument('--root', type=Path, default=Path('.edda/galaxy-sync'))
	p.add_argument('--binary', type=Path, default=Path('.edda/bin/edda-galaxy-sync-bootstrap'))
	p.add_argument('--config', type=Path, required=True, help='Private immutable runtime JSON; see docs/GALAXY-SYNC.md')
	args = p.parse_args()
	config = read(args.config)
	for name in ('database_url', 'database_volume', 'download_pid', 'worker_pid', 'worker_command',
		'headers', 'archive_from', 'archive_until', 'reader_token', 'api_url'):
		setattr(args, name, config[name])
	for name in ('database_volume', 'headers', 'reader_token'):
		setattr(args, name, Path(getattr(args, name)))
	bootstrap = Bootstrap(args)
	try:
		bootstrap.bootstrap()
	except Exception as error:
		bootstrap.state['failures'].append({'at': dt.datetime.now(UTC).isoformat(), 'error': str(error)})
		bootstrap.save('failed', error=str(error))
		raise


if __name__ == '__main__':
	main()
