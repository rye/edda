#!/usr/bin/env python3
"""Explicit local-history acceptance using isolated real collector/API processes.

Private input and output stay local. No live service, SQL, speech, or source
provider is used. Build the binaries separately; this command never installs them.
"""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import secrets
import signal
import subprocess
import sys
import time
import urllib.request


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def stable(value):
    """Compare persisted facts while excluding time-dependent presentation ages."""
    if isinstance(value, dict):
        return {key: stable(item) for key, item in value.items()
                if key not in {'source_age_seconds', 'receipt_age_seconds'}}
    if isinstance(value, list):
        return [stable(item) for item in value]
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--journal-dir', type=Path, required=True)
    parser.add_argument('--bin-dir', type=Path, required=True)
    parser.add_argument('--run-dir', type=Path, required=True,
                        help='New private directory; existing destinations are refused')
    parser.add_argument('--parser-version', type=int, choices=(1, 2, 3, 4), default=4,
                        help='Filesystem replay parser (default: %(default)s)')
    parser.add_argument('--timeout-seconds', type=int, default=600)
    args = parser.parse_args()
    require(args.timeout_seconds > 0, 'timeout must be positive')
    source = args.journal_dir.resolve(strict=True)
    binaries = args.bin_dir.resolve(strict=True)
    for name in ('edd-ingest-api', 'edd-collector'):
        require((binaries / name).is_file(), f'Build {name} first')
    files = sorted(source.glob('Journal.*.log'))
    require(files, 'No journal files found')
    # Retain only digests and offsets, never all raw payloads in the harness.
    expected = []
    hashes = {}
    kinds = Counter()
    last_location = None
    partial_bytes = 0
    malformed = 0
    for file in files:
        digest = hashlib.sha256()
        offset = 0
        with file.open('rb') as stream:
            for raw in stream:
                digest.update(raw)
                if not raw.endswith(b'\n'):
                    partial_bytes += len(raw)
                    continue
                expected.append((offset, sha256(raw)))
                offset += len(raw)
                try:
                    event = json.loads(raw)
                    kind = event.get('event') if isinstance(event, dict) else None
                    kinds[kind or '<missing>'] += 1
                    if kind in ('Location', 'FSDJump', 'CarrierJump') and isinstance(event.get('StarPos'), list) and len(event['StarPos']) == 3:
                        last_location = event
                except (ValueError, UnicodeError):
                    malformed += 1
        hashes[file.name] = digest.hexdigest()
    require(expected, 'No complete journal lines found')
    root = args.run_dir.resolve()
    require(not root.is_relative_to(source), 'Run directory must be outside source journals')
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    collector_token = secrets.token_hex(32)
    reader_token = secrets.token_hex(32)
    for name, token in (('collector.token', collector_token), ('reader.token', reader_token)):
        with open(root / name, 'x', opener=lambda path, flags: os.open(path, flags, 0o600)) as output:
            output.write(token + '\n')
    server = None
    logs = []
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def stop(check=True):
        nonlocal server
        if server is not None:
            if server.poll() is None:
                server.send_signal(signal.SIGINT)
                try:
                    server.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()
                    raise RuntimeError('Owned API failed graceful shutdown')
            if check:
                require(server.returncode == 0, 'Owned API exited unsuccessfully; see private log')
            server = None

    def start(generation):
        nonlocal server
        log_path = root / f'api-{generation}.log'
        log = log_path.open('xb')
        logs.append(log)
        server = subprocess.Popen([
            str(binaries / 'edd-ingest-api'), '--journal-parser-version', str(args.parser_version), '--bind', '127.0.0.1:0',
            '--data-dir', str(root / 'archive'), '--collector-id', 'local-history-validation',
            '--token-file', str(root / 'collector.token'),
            '--reader-token-file', str(root / 'reader.token'),
        ], stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        deadline = time.monotonic() + args.timeout_seconds
        while time.monotonic() < deadline:
            require(server.poll() is None, 'Owned API failed startup; see private log')
            for line in log_path.read_text().splitlines(keepends=True):
                prefix = 'Eddington journal prototype listening on '
                if line.endswith('\n') and line.startswith(prefix):
                    return 'http://' + line[len(prefix):].split()[0]
            time.sleep(0.05)
        raise RuntimeError('Owned API startup timed out')

    def read(base, endpoint):
        request = urllib.request.Request(base + '/v1/commander/' + endpoint,
                                        headers={'Authorization': 'Bearer ' + reader_token})
        with http.open(request, timeout=30) as response:
            body = response.read(1024 * 1024 + 1)
        require(len(body) <= 1024 * 1024, 'Private response exceeds bound')
        return json.loads(body)

    def collect(base, name):
        with (root / name).open('xb') as log:
            subprocess.run([
                str(binaries / 'edd-collector'), '--server', base,
                '--collector-id', 'local-history-validation', '--journal-dir', str(source),
                '--state-dir', str(root / 'collector'), '--token-file', str(root / 'collector.token'),
                '--max-spool-bytes', str(2 * 1024 * 1024), '--allow-insecure-http', '--once',
            ], stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                check=True, timeout=args.timeout_seconds)

    def archive_proof():
        records = {}
        for batch in (root / 'archive/batches').glob('*.json'):
            for stored in json.loads(batch.read_bytes())['records']:
                record = stored['record']
                sequence = record['sequence']
                require(sequence not in records, 'Duplicate archived sequence')
                raw = record['raw_line'].encode('utf-8')
                file_id = record['file_id'].encode('utf-8')
                identity = (len(file_id).to_bytes(8, 'big') + file_id
                            + record['byte_offset'].to_bytes(8, 'big') + raw)
                require(sha256(identity) == record['event_id'], 'Invalid archived event digest')
                records[sequence] = (record['byte_offset'], sha256(raw))
        require(sorted(records) == list(range(1, len(expected) + 1)), 'Archive has gaps or extra records')
        require([records[i] for i in range(1, len(expected) + 1)] == expected,
                'Archive differs from exact ordered source bytes/offsets')
        return {p.name: sha256(p.read_bytes()) for p in (root / 'archive/batches').glob('*.json')}

    started = time.monotonic()
    try:
        base = start(1)
        collect(base, 'collector-first.log')
        context = read(base, 'context')
        require(context['parser_version'] == args.parser_version, 'Replay parser version differs')
        inventory = read(base, 'inventory')
        require(int(context['received_through']) == len(expected), 'Receipt watermark differs')
        require(int(context['processed_through']) == len(expected), 'Processing watermark differs')
        require(not context['transport_gap'], 'Transport gap remains')
        require(context['malformed_events'] == malformed, 'Malformed-record count differs')
        if last_location:
            location = context['confirmed_location']
            require(location['system_name'] == last_location.get('StarSystem'), 'Final system differs')
            require(location['star_pos_ly'] == last_location['StarPos'], 'Final coordinates differ')
        archived = archive_proof()
        # The first process writes one disposition per source record. Restart
        # appends replay diagnostics, so characterize the first pass before it.
        dispositions = Counter()
        with (root / 'archive/processing.jsonl').open() as stream:
            for sequence, line in enumerate(stream, 1):
                disposition = json.loads(line)
                require(disposition['sequence'] == sequence, 'Disposition sequence differs')
                require(disposition['parser_version'] == args.parser_version,
                        'Disposition parser version differs')
                dispositions[disposition['disposition']] += 1
        require(sum(dispositions.values()) == len(expected), 'Disposition coverage differs')
        stop()
        base = start(2)
        require(stable(read(base, 'context')) == stable(context), 'Restart changed context facts')
        require(stable(read(base, 'inventory')) == stable(inventory), 'Restart changed inventory facts')
        collect(base, 'collector-second.log')
        require(archive_proof() == archived, 'Second collector run changed raw archive')
        require('sending ' not in (root / 'collector-second.log').read_text(), 'Acknowledged history uploaded again')
        require(stable(read(base, 'inventory')) == stable(inventory), 'Repeat delivery changed inventory')
        require(sorted(p.name for p in source.glob('Journal.*.log')) == sorted(hashes), 'Source file set changed during validation')
        for file in files:
            require(sha256(file.read_bytes()) == hashes[file.name], 'Source changed during validation')
        stop()
        report = {
            'status': 'passed', 'parser_version': args.parser_version, 'files': len(files), 'complete_records': len(expected),
            'source_bytes': sum(p.stat().st_size for p in files), 'partial_tail_bytes': partial_bytes,
            'source_sha256': hashes, 'event_counts': dict(kinds.most_common()),
            'malformed_records': malformed, 'unsupported_events': context['unknown_events'],
            'disposition_counts': dict(dispositions.most_common()),
            'warnings': context['warnings'], 'inventory_category_complete': inventory['category_complete'],
            'checks': ['ordered_exact_raw_bytes_and_offsets', 'contiguous_receipts_and_processing',
                       'event_identity_digests', 'final_confirmed_location', 'api_restart_context_inventory',
                       'collector_restart_no_reupload', 'unchanged_sources'],
            'elapsed_seconds': round(time.monotonic() - started, 3),
            'scope': 'macOS isolated legacy authority; not Windows or SQL-mode acceptance',
        }
        (root / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
        print(json.dumps({k: report[k] for k in ('status', 'files', 'complete_records', 'source_bytes', 'elapsed_seconds')}))
        print(f'Private evidence: {root / "report.json"}')
    finally:
        try:
            stop(check=sys.exc_info()[0] is None)
        finally:
            for log in logs:
                log.close()


if __name__ == '__main__':
    main()
