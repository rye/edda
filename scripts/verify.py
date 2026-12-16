#!/usr/bin/env python3
"""Explicit offline verification lanes; never selects live journals or credentials."""
import argparse
import json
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
    pure = {'edda-domain', 'edda-galaxy-model', 'edda-journal-protocol', 'edda-commander-state',
            'edda-body-context', 'edda-exploration', 'edda-exploration-scoring', 'edda-event-narration', 'edda-sources'}
    infra = {'sqlx', 'reqwest', 'axum', 'tokio', 'hyper', 'clap', 'fs2', 'libc'}
    server = {'edda-domain', 'edda-commander', 'edda-commander-state', 'edda-runtime',
              'edda-catalog', 'edda-galaxy', 'edda-ingestion', 'edda-search', 'edda-sources', 'edda-cache',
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
    visit('edda-collector', server, ['edda-collector'])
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
    # These fixtures preload pg_stat_statements, which the installed PostgreSQL
    # must provide. Nextest reuses the build of the test lane.
    selected = ['package(edda-galaxy-sync) and (test(/^performance::tests::/) or binary(performance_cli))',
                'package(edda-catalog) and binary(market_reader)',
                'package(edda-runtime) and binary(backup_review)']
    run('cargo', 'nextest', 'run', '--workspace', '--locked', '--offline', '--no-fail-fast',
        '--run-ignored', 'only', '--test-threads', '2',
        '-E', ' or '.join(f'({part})' for part in selected))

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('lane', choices=['boundaries', 'clippy', 'test', 'fast', 'process', 'postgres', 'performance', 'platform'])
    lane = parser.parse_args().lane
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
        run('cargo', 'build', '--workspace', '--bins', '--offline')
        if lane == 'process':
            tests('edda-ingest-api', 'credential_audiences', 'ingress', 'journal_process', 'sql_process', 'tls_transport')
            tests('edda-mcp-server', 'bridge_protocol', 'http_transport')
            tests('edda-reader-client')
            tests('edda-collector', 'outage_recovery', 'rejection_recovery', 'tls_transport')
        else:
            tests('edda-galaxy', 'postgres', 'eddn_identity', 'online_migration')
            tests('edda-galaxy-store', 'postgres')
            tests('edda-galaxy-search', 'directory', 'exploration', 'postgres', 'stations')
            tests('edda-galaxy-sync')
            tests('edda-pg-session', 'cancelled_begin', 'transactions')
            tests('edda-runtime', 'public_transactions', 'commit_boundary', 'acquisition_renewal_review',
                  'watermark_selection', 'watermark_selection_review', 'commander_parser_upgrade',
                  'commander_aborted_builds', 'commander_abort_review', 'backup_rebind', 'combined_workload')
            tests('edda-importer', 'acquisition', 'acquisition_renewal', 'source_quarantine',
                  'edsm_identity_revision', 'broad_scan', 'recovery')
            # Legacy TestDatabase fixtures get an owned server, never ambient PGHOST.
            for package, targets in (
                ('edda-search', ['material_query', 'center', 'spatial_plan']),
                ('edda-cache', ['durable', 'resources', 'http', 'demand_status']),
                ('edda-mcp-server', ['search_query', 'center_selectors', 'reader_scope', 'commander_catalog', 'hydration']),
            ):
                args = ['cargo', 'run', '-p', 'edda-test-support', '--example', 'verify-postgres', '--offline', '--', '-p', package]
                for target in targets:
                    args += ['--test', target]
                run(*args, '--', '--include-ignored', '--test-threads=1')

if __name__ == '__main__':
    main()
