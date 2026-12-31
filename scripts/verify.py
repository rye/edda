#!/usr/bin/env python3
"""Explicit offline verification lanes; never selects live journals or credentials."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]

# Crates in which only `src/database.rs` and `src/database/` may use sqlx.
DATABASE_MODULES = ['edd-accounts', 'edd-galaxy-sync', 'edd-ingest-api']

def run(*args, check=True, env=None):
    print('+ ' + ' '.join(args), flush=True)
    return subprocess.run(args, cwd=ROOT, check=check, env=env)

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
    workspace_manifests(sorted(Path(p['manifest_path']) for p in metadata['packages']))
    for crate in DATABASE_MODULES:
        database_module(crate)

def crate_code(crate):
    # Tests may include files of another crate, which then use the dependencies of this one.
    texts, waiting = {}, list(crate.rglob('*.rs'))
    while waiting:
        path = waiting.pop().resolve()
        if path in texts or not path.is_file():
            continue
        texts[path] = path.read_text(encoding='utf-8')
        for included in re.findall(r'#\[path = "(.+?)"\]', texts[path]):
            included = path.parent / included
            waiting += included.parent.rglob('*.rs') if included.name == 'mod.rs' else [included]
    return '\n'.join(texts.values())

def workspace_manifests(manifests):
    # One place holds each version, so two crates cannot ask for different ones.
    shared = set(tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['dependencies'])
    problems, used = [], set()
    for path in manifests:
        manifest = tomllib.loads(path.read_text(encoding='utf-8'))
        name = path.relative_to(ROOT)
        if manifest.get('lints') != {'workspace': True}:
            problems.append(f'{name}: [lints] must be `workspace = true`')
        for key in ('version', 'edition', 'publish'):
            if manifest['package'].get(key) != {'workspace': True}:
                problems.append(f'{name}: `{key}` must be `{key}.workspace = true`')
        code = crate_code(path.parent)
        for table in [manifest, *manifest.get('target', {}).values()]:
            for kind in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                for dependency, entry in table.get(kind, {}).items():
                    used.add(dependency)
                    if not (isinstance(entry, dict) and entry.get('workspace')):
                        problems.append(f'{name}: `{dependency}` must come from [workspace.dependencies]')
                    if not re.search(rf'\b{dependency.replace("-", "_")}\b', code):
                        problems.append(f'{name}: no source file names `{dependency}`')
                    if kind == 'dev-dependencies' and entry == manifest.get('dependencies', {}).get(dependency):
                        problems.append(f'{name}: tests already have `{dependency}` from [dependencies]')
    problems += [f'Cargo.toml: no crate uses the workspace dependency `{name}`' for name in sorted(shared - used)]
    if problems:
        raise SystemExit('Problems in the manifests of crates:\n' + '\n'.join(problems))
    print('Every crate takes its version, lints and dependencies from the workspace and uses them.', flush=True)

def database_module(crate):
    source = ROOT / crate / 'src'
    module = source / 'database'
    if not module.with_suffix('.rs').is_file():
        raise SystemExit(f'{crate} has no src/database.rs')
    outside = []
    for path in sorted(source.rglob('*.rs')):
        # Tests may prepare a database of their own.
        if path == module.with_suffix('.rs') or module in path.parents or path.stem.endswith('tests'):
            continue
        for number, line in enumerate(path.read_text(encoding='utf-8').splitlines(), 1):
            if re.search(r'\bsqlx\b', line.split('//')[0]):
                outside.append(f'{path.relative_to(ROOT)}:{number}: {line.strip()}')
    if outside:
        raise SystemExit(f'Only {crate}/src/database may use sqlx:\n' + '\n'.join(outside))
    print(f'{crate} uses sqlx only in its database module.', flush=True)

def clippy():
    # `cargo fmt --check` says nothing about statements that rustfmt gave up on.
    run('cargo', 'run', '--locked', '--offline', '-p', 'edd-readability', '--', '--unformatted')
    run('cargo', 'clippy', '--workspace', '--all-targets', '--offline', '--', '-D', 'warnings')
    # The exporter of the stances wire contract, which no default feature builds.
    run('cargo', 'clippy', '-p', 'edd-accounts', '--all-targets', '--features', 'schemars',
        '--offline', '--', '-D', 'warnings')
    # Finds links in documentation that lead nowhere.
    run('cargo', 'doc', '--workspace', '--no-deps', '--offline',
        env={**os.environ, 'RUSTDOCFLAGS': '-D warnings'})

def api_review():
    run('cargo', 'run', '--locked', '--offline', '-p', 'edd-api-review', '--', '--check',
        '--accepted', '.agents/skills/edd-api-review/references/accepted.toml')

def require_nextest():
    version = '0.9.152'
    installed = subprocess.run(['cargo', 'nextest', '--version'], cwd=ROOT,
                               capture_output=True, text=True)
    if installed.returncode or f'release: {version}' not in installed.stdout.splitlines():
        raise SystemExit(f'Install the runner with: cargo install cargo-nextest --locked --version {version}')

def workspace_tests():
    require_nextest()
    suite = run('cargo', 'nextest', 'run', '--workspace', '--locked', '--offline', '--no-fail-fast', check=False)
    run('cargo', 'test', '--workspace', '--doc', '--locked', '--offline', '--no-fail-fast')
    suite.check_returncode()

def database_tests(partition):
    # Every ignored test, except the manual ones that .config/nextest.toml leaves out.
    # A test never has to be listed here. The private server is for `TestDatabase`,
    # and the other fixtures start their own.
    require_nextest()
    run('cargo', 'run', '--locked', '--offline', '-p', 'edd-test-support', '--example', 'verify-postgres', '--',
        'nextest', 'run', '--profile', 'database', '--run-ignored', 'only', '--workspace', '--locked', '--offline',
        '--no-fail-fast', *(['--partition', partition] if partition else []))

def role_checks():
    executable = os.environ['EDDINGTON_TEST_BINARY']
    run('python3', 'scripts/check-roles.py', executable)
    run('python3', 'scripts/check-tunnel-role.py', executable)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('lane', choices=['boundaries', 'clippy', 'api-review', 'test', 'fast', 'roles', 'database', 'platform'])
    parser.add_argument('--partition', help='run one part of the database tests, such as count:1/2')
    options = parser.parse_args()
    lane = options.lane
    if options.partition and lane != 'database':
        parser.error('--partition is only for the database lane')
    if lane in ('fast', 'test', 'roles', 'database'):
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
    if lane == 'api-review':
        api_review()
        return
    if lane == 'test':
        workspace_tests()
        return
    if lane == 'roles':
        role_checks()
        return
    if lane == 'database':
        database_tests(options.partition)
        return
    boundaries()
    if lane == 'fast':
        clippy()
        api_review()
        workspace_tests()

if __name__ == '__main__':
    main()
