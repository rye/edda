#!/usr/bin/env python3
"""Isolated real-process companion transport/config acceptance; no live files or credentials."""
import argparse
import json
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time
import urllib.request

NAMES = ('Status', 'Cargo', 'Market', 'Outfitting', 'Shipyard', 'ModulesInfo',
         'NavRoute', 'Backpack', 'ShipLocker', 'FCMaterials')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True)
    args = parser.parse_args()
    binaries = args.bin_dir.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='edd-companion-process-') as temporary:
        root = Path(temporary)
        game = root / 'game'
        game.mkdir()
        collector_key, reader_key = secrets.token_hex(24), secrets.token_hex(24)
        for name, key in [('collector.token', collector_key), ('reader.token', reader_key)]:
            path = root / name
            path.write_text(key)
            path.chmod(0o600)
        api_config = root / 'api.toml'
        api_config.write_text('bind = "127.0.0.1:0"\ndata_dir = "server"\n'
                              'token_file = "collector.token"\nreader_token_file = "reader.token"\n'
                              'collector_id = "fixture"\n')
        collector_config = root / 'collector.toml'
        collector_config.write_text('server = "https://invalid.example"\ncollector_id = "fixture"\n'
                                    'journal_dir = "game"\nstate_dir = "collector"\n'
                                    'token_file = "collector.token"\nallow_insecure_http = true\nonce = true\n')
        expected = {}
        for name in NAMES:
            content = ('{\r\n "timestamp":"2026-10-31T00:00:00Z", "event":'
                       + json.dumps(name) + ', "MarketID":18446744073709551615, "Items":[1,2,3]\r\n}')
            expected[name + '.json'] = content.encode()
            (game / (name + '.json')).write_bytes(content.encode())
        journal = b'{"timestamp":"2026-10-31T00:00:00Z","event":"FileHeader"}\n'
        (game / 'Journal.fixture.log').write_bytes(journal)
        server = None
        log = None

        def start():
            nonlocal server, log
            log = (root / 'api.log').open('w')
            server = subprocess.Popen([str(binaries / 'eddington'), 'ingest-api', '--config', str(api_config)],
                                      stdout=log, stderr=log)
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                match = re.search(r'listening on (127\.0\.0\.1:\d+)', (root / 'api.log').read_text())
                if match:
                    return 'http://' + match[1]
                if server.poll() is not None:
                    raise RuntimeError('isolated API failed to start; no credentials printed')
                time.sleep(.05)
            raise RuntimeError('isolated API startup deadline exceeded')

        def stop():
            if server is not None and server.poll() is None:
                server.terminate()
                try:
                    server.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait(timeout=5)
            if log:
                log.close()

        def collect(base):
            result = subprocess.run([str(binaries / 'eddington'), 'collector', '--config', str(collector_config),
                                     '--server', base], capture_output=True, timeout=30)
            assert result.returncode == 0, 'isolated collector failed; private diagnostics withheld'

        def get(base, path):
            request = urllib.request.Request(base + '/v1/commander/' + path,
                                             headers={'Authorization': 'Bearer ' + reader_key})
            with urllib.request.urlopen(request, timeout=5) as response:
                return json.load(response)

        def read(base, name):
            return get(base, 'files/' + name)

        try:
            base = start()
            collect(base)
            for name, content in expected.items():
                assert read(base, name)['snapshot']['content'].encode() == content
            def archived():
                return {str(p.relative_to(root / 'server')): p.read_bytes()
                        for folder in ('records', 'batches')
                        for p in (root / 'server' / folder).glob('*.json')}
            archive = archived()
            records = [record for name, raw in archive.items()
                       for record in (json.loads(raw)['records'] if name.startswith('batches/') else [json.loads(raw)])]
            assert len(records) == 1, 'companions must not enter journal history'
            assert records[0]['record']['raw_line'].encode() == journal
            first = read(base, 'Market.json')
            snapshots = get(base, 'market-snapshots')
            assert snapshots['total'] == 1
            original_id = snapshots['snapshots'][0]['snapshot_id']
            collect(base)
            assert read(base, 'Market.json') == first, 'unchanged files must not get new receipt times'
            (game / 'Market.json').write_bytes(b'{"event":"Market","MarketID":2,"Items":[4]}')
            collect(base)
            assert get(base, 'market-snapshots')['total'] == 2
            stop()
            (game / 'Market.json').write_bytes(b'{"event":"Market","MarketID":18446744073709551615,"Items":[5]}')
            (game / 'Status.json').write_bytes(b'{')  # concurrent/partial rewrite
            base = start()
            collect(base)
            assert json.loads(read(base, 'Market.json')['snapshot']['content'])['Items'] == [5]
            assert get(base, 'market-snapshots')['total'] == 3
            assert get(base, 'market-snapshots?market_id=18446744073709551615')['total'] == 2
            assert get(base, 'market-snapshots/' + original_id)['snapshot'] == first['snapshot']
            assert read(base, 'Status.json')['snapshot']['content'].encode() == expected['Status.json']
            assert archive == archived()
            print('Companion process acceptance passed: ten files, exact bytes, TOML/CLI overrides, restart, deduplication, partial rewrite and unchanged journal history.')
        finally:
            stop()


if __name__ == '__main__':
    main()
