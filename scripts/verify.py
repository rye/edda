#!/usr/bin/env python3
"""Explicit offline verification lanes; never selects live journals or credentials."""
import argparse
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]

def run(*args, check=True):
    print('+ ' + ' '.join(args), flush=True)
    return subprocess.run(args, cwd=ROOT, check=check)

def boundaries():
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--offline', '--no-deps', '--format-version', '1'], cwd=ROOT))
    packages = {p['name']: p for p in metadata['packages']}
    pure = {'edd-domain', 'edd-galaxy-model', 'edd-journal-protocol', 'edd-commander-state',
            'edd-body-context', 'edd-exploration', 'edd-exploration-scoring', 'edd-event-narration', 'edd-sources'}
    infra = {'sqlx', 'reqwest', 'axum', 'tokio', 'hyper', 'clap', 'fs2', 'libc'}
    server = {'edd-domain', 'edd-commander', 'edd-commander-state', 'edd-runtime',
              'edd-catalog', 'edd-galaxy', 'edd-ingestion', 'edd-search', 'edd-sources', 'edd-cache',
              'sqlx', 'axum'}
    def visit(name, forbidden, path):
        for dep in packages[name]['dependencies']:
            # Dev dependencies intentionally host integration fixtures. Build dependencies
            # are enforced, and every target-specific normal/build edge is inspected.
            if dep['kind'] == 'dev':
                continue
            target = dep['name']
            if target in forbidden:
                raise SystemExit('Forbidden dependency: ' + ' -> '.join(path + [target]))
            if target in packages and target not in path:
                visit(target, forbidden, path + [target])
    for name in sorted(pure):
        visit(name, infra, [name])
    visit('edd-collector', server, ['edd-collector'])
    print('Architecture dependency checks passed (normal/build, all target conditions).', flush=True)

def tests(package, *targets):
    args = ['cargo', 'test', '--offline', '-p', package]
    for target in targets:
        args += ['--test', target]
    run(*args, '--', '--include-ignored', '--test-threads=1')

def clippy():
    run('cargo', 'clippy', '--workspace', '--all-targets', '--offline', '--', '-D', 'warnings')

def workspace_tests():
    version = '0.9.152'
    installed = subprocess.run(['cargo', 'nextest', '--version'], cwd=ROOT,
                               capture_output=True, text=True)
    if installed.returncode or f'release: {version}' not in installed.stdout.splitlines():
        raise SystemExit(f'Install the runner with: cargo install cargo-nextest --locked --version {version}')
    suite = run('cargo', 'nextest', 'run', '--workspace', '--locked', '--offline', '--no-fail-fast', check=False)
    run('cargo', 'test', '--workspace', '--doc', '--locked', '--offline', '--no-fail-fast')
    suite.check_returncode()

def performance_tests():
    # The query performance fixtures preload pg_stat_statements, which the installed
    # PostgreSQL must provide. The tests of finishing a galaxy load and of archive
    # recovery only need a server. Nextest reuses the build of the test lane.
    selected = ['package(edd-galaxy-sync) and (test(/^performance::tests::/) or test(/^full_sync::tests::/) or test(/^maintenance::tests::/) or test(/^gaps::tests::/) or test(/^download::stream::tests::/) or binary(performance_cli))',
                'package(edd-runtime) and binary(backup_review)',
                'package(edd-galaxy-store) and binary(postgres) and (test(/finish/) or test(=a_load_goes_on_where_it_stopped) or test(/^contribution::/) or test(=any_order_gives_the_same_rows) or test(=one_bad_record_does_not_stop_the_others))',
                'package(edd-galaxy-sync) and test(/^contribution::tests::/)']
    run('cargo', 'nextest', 'run', '--workspace', '--locked', '--offline', '--no-fail-fast',
        '--run-ignored', 'only', '--test-threads', '2',
        '-E', ' or '.join(f'({part})' for part in selected))

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('lane', choices=['boundaries', 'clippy', 'test', 'fast', 'process', 'postgres', 'performance', 'platform'])
    lane = parser.parse_args().lane
    if lane in ('fast', 'test', 'performance', 'process', 'postgres'):
        run('cargo', 'build', '--locked', '--offline', '-p', 'eddington')
        metadata = json.loads(subprocess.check_output(
            ['cargo', 'metadata', '--offline', '--no-deps', '--format-version', '1'], cwd=ROOT))
        executable = 'eddington.exe' if os.name == 'nt' else 'eddington'
        os.environ['EDDINGTON_TEST_BINARY'] = str(Path(metadata['target_directory']) / 'debug' / executable)
    if lane == 'platform':
        raise SystemExit('Platform acceptance is manual: see docs/WINDOWS-COLLECTOR-BUILD.md and docs/DIRECT-TLS.md. No deployment is performed.')
    if lane == 'clippy':
        clippy()
        return
    if lane == 'test':
        workspace_tests()
        return
    if lane == 'performance':
        performance_tests()
        return
    boundaries()
    if lane == 'fast':
        clippy()
        workspace_tests()
    elif lane in ('process', 'postgres'):
        if lane == 'process':
            run('python3', 'scripts/check-roles.py', os.environ['EDDINGTON_TEST_BINARY'])
            run('python3', 'scripts/check-tunnel-role.py', os.environ['EDDINGTON_TEST_BINARY'])
            tests('edd-ingest-api', 'credential_audiences', 'ingress', 'journal_process', 'sql_process', 'tls_transport')
            tests('edd-mcp-server', 'bridge_protocol', 'http_transport')
            tests('edd-reader-client')
            tests('edd-collector', 'outage_recovery', 'rejection_recovery', 'tls_transport')
        else:
            tests('edd-galaxy')
            tests('edd-galaxy-store', 'postgres')
            tests('edd-galaxy-search', 'directory', 'exploration', 'postgres', 'stations')
            tests('edd-galaxy-sync')
            tests('edd-pg-session', 'cancelled_begin', 'transactions')
            tests('edd-runtime', 'public_transactions', 'commit_boundary', 'acquisition_renewal_review',
                  'watermark_selection', 'watermark_selection_review', 'commander_parser_upgrade',
                  'commander_aborted_builds', 'commander_abort_review', 'backup_rebind', 'combined_workload')
            tests('edd-importer', 'acquisition', 'acquisition_renewal', 'source_quarantine',
                  'edsm_identity_revision', 'broad_scan', 'recovery')
            # Legacy TestDatabase fixtures get an owned server, never ambient PGHOST.
            for package, targets in (
                ('edd-search', ['material_query', 'center', 'spatial_plan']),
                ('edd-cache', ['durable', 'resources', 'http', 'demand_status']),
                ('edd-mcp-server', ['search_query', 'center_selectors', 'reader_scope', 'commander_catalog', 'hydration']),
            ):
                args = ['cargo', 'run', '-p', 'edd-test-support', '--example', 'verify-postgres', '--offline', '--', '-p', package]
                for target in targets:
                    args += ['--test', target]
                run(*args, '--', '--include-ignored', '--test-threads=1')

if __name__ == '__main__':
    main()
