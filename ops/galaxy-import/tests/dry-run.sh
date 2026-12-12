#!/bin/sh
set -eu
SCRIPTS=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fixture="$tmp/fixture's directory"
export HOME="$tmp/home"
export CALLS="$tmp/calls"
export RUN_ROOT="$fixture/run"
export EDDA_IMPORT_ENV="$tmp/import.env"
export CARGO_HOME="$fixture/cargo"
export CARGO_TARGET_DIR="$fixture/target"
export DATABASE_URL='postgresql:///fixture?host=/tmp&port=5432&user=fixture'
mkdir -p "$HOME" "$tmp/stubs" "$RUN_ROOT/bin" "$RUN_ROOT/root/imports"
export PATH="$tmp/stubs:$PATH"
cat > "$EDDA_IMPORT_ENV" <<'ENV'
DATA_VOLUME="$RUN_ROOT/.."
DISK_RESERVE_BYTES=1025
SOURCE_DUMP="$RUN_ROOT/dump with spaces.json.gz"
ARTIFACT_KEY=fixture
SCOPE_ARGS='--all'
TELEMETRY_ARGS='--coverage-detail 10 20 500'
ENV
cat > "$RUN_ROOT/bin/edda-galaxy-sync" <<'STUB'
#!/bin/sh
set -eu
[ -n "$DATABASE_URL" ]
printf 'sync' >> "$CALLS"
printf ' <%s>' "$@" >> "$CALLS"
printf '\n' >> "$CALLS"
case " $* " in
	*' import '*) printf '{"complete": true}\n' > "$RUN_ROOT/root/imports/fixture-scope.json";;
esac
STUB
cat > "$RUN_ROOT/bin/edda-galaxy-migrate-online" <<'STUB'
#!/bin/sh
set -eu
[ -n "$DATABASE_URL" ]
echo migrate-online >> "$CALLS"
exit "${FAIL_ONLINE:-0}"
STUB
cat > "$tmp/stubs/psql" <<'STUB'
#!/bin/sh
echo 24
STUB
cat > "$tmp/stubs/df" <<'STUB'
#!/bin/sh
echo 'Filesystem 1024-blocks Used Available Capacity Mounted on'
echo "fixture 100 20 ${AVAILABLE:-80} 20% /"
STUB
cat > "$tmp/stubs/git" <<'STUB'
#!/bin/sh
printf 'git %s\n' "$*" >> "$CALLS"
case "$1" in
	status) printf '%s' "${DIRTY:-}";;
	merge-base) [ -z "${DIVERGED:-}" ];;
	rev-parse) printf '%s\n' "${COMMIT:?}";;
esac
STUB
cat > "$tmp/stubs/cargo" <<'STUB'
#!/bin/sh
set -eu
[ -n "$CARGO_HOME" ] && [ "$CARGO_BUILD_JOBS" -eq 4 ]
printf 'cargo %s\n' "$*" >> "$CALLS"
mkdir -p "$CARGO_TARGET_DIR/release/examples"
printf '#!/bin/sh\n' > "$CARGO_TARGET_DIR/release/edda-galaxy-sync"
printf '#!/bin/sh\n' > "$CARGO_TARGET_DIR/release/examples/migrate-online"
STUB
cat > "$tmp/stubs/ssh" <<'STUB'
#!/bin/sh
set -eu
for command do :; done
IFS= read -r incoming
[ "$incoming" = 'fixture:pass\word' ]
case "$command" in *"$incoming"*) exit 99;; esac
printf '%s\n' "$incoming" | sh -c "$command"
STUB
chmod +x "$RUN_ROOT/bin/"* "$tmp/stubs/"*

refuses() {
	expected=$1
	shift
	if "$@" > "$tmp/refusal" 2>&1; then
		echo "Expected failure: $*" >&2
		exit 1
	fi
	grep -F "$expected" "$tmp/refusal"
}

refuses 'Cannot read' env EDDA_IMPORT_ENV="$tmp/missing" "$SCRIPTS/run-import.sh"
refuses 'Cannot read' env EDDA_IMPORT_ENV="$tmp/missing" "$SCRIPTS/deploy.sh"
refuses 'dirty tree' env DIRTY=changed "$SCRIPTS/deploy.sh"
refuses 'non-fast-forward' env DIVERGED=1 "$SCRIPTS/deploy.sh"
: > "$CALLS"
printf '%s\n' "$$" > "$RUN_ROOT/run.pid"
refuses 'already running' "$SCRIPTS/run-import.sh"
refuses 'is running' "$SCRIPTS/deploy.sh"
mkdir -p "$fixture/clone/ops"
ln -s "$SCRIPTS" "$fixture/clone/ops/galaxy-import"
printf '%s\n' 'db-host:5432:fixture:fixture:fixture\:pass\\word' > "$HOME/.pgpass"
refuses 'already running' env EDDA_IMPORT_HOST=db-host EDDA_IMPORT_CLONE="$fixture/clone" \
	EDDA_IMPORT_REMOTE_ENV="$EDDA_IMPORT_ENV" PGPASS_PORT=5432 PGPASS_DATABASE=fixture PGPASS_USER=fixture \
	"$SCRIPTS/start-remote.sh"
[ "$(cat "$CALLS")" = "git status --porcelain" ]
: > "$CALLS"
rm "$RUN_ROOT/run.pid"
if REQUIRE_DONE_LOG="$tmp/missing-prerequisite" "$SCRIPTS/run-import.sh"; then
	echo 'Expected prerequisite refusal' >&2
	exit 1
fi
grep -F 'Required log has no ALL DONE entry' "$RUN_ROOT/run.log"

"$SCRIPTS/run-import.sh"
root=$RUN_ROOT/root
manifest=$RUN_ROOT/baseline-manifest.json
cat > "$tmp/expected" <<EXPECTED
sync <--root> <$root> <init>
sync <--root> <$root> <migrate>
sync <--root> <$root> <configure-scope> <--all>
sync <--root> <$root> <adopt> <--manifest> <$manifest> <--input> <$RUN_ROOT/dump with spaces.json.gz>
sync <--root> <$root> <--database-volume> <$RUN_ROOT/..> <--disk-reserve-bytes> <1025> <configure-budget> <--manifest> <$manifest> <--disk-floor-only>
sync <--root> <$root> <--database-volume> <$RUN_ROOT/..> <--disk-reserve-bytes> <1025> <--coverage-detail> <10> <20> <500> <import> <--manifest> <$manifest>
migrate-online
sync <--root> <$root> <--database-volume> <$RUN_ROOT/..> <--disk-reserve-bytes> <1025> <storage-report>
EXPECTED
diff -u "$tmp/expected" "$CALLS"
grep -q ' ALL DONE$' "$RUN_ROOT/run.log"
[ ! -f "$RUN_ROOT/run.pid" ]
[ ! -f "$RUN_ROOT/import.pid" ]

mkdir -p "$root/artifacts"
touch "$root/scope.json" "$root/artifacts/fixture.complete.json" "$root/storage-budget.json"
: > "$CALLS"
"$SCRIPTS/run-import.sh"
sed '1d;4,5d' "$tmp/expected" > "$tmp/resume"
diff -u "$tmp/resume" "$CALLS"
done_count=$(grep -c ' ALL DONE$' "$RUN_ROOT/run.log")
if FAIL_ONLINE=1 "$SCRIPTS/post-import.sh"; then
	echo 'Expected migration failure' >&2
	exit 1
fi
grep -q 'migrate-online exit=1$' "$RUN_ROOT/run.log"
[ "$(grep -c ' ALL DONE$' "$RUN_ROOT/run.log")" -eq "$done_count" ]

sleep 30 &
sleeper=$!
printf '%s\n' "$sleeper" > "$RUN_ROOT/import.pid"
AVAILABLE=1 "$SCRIPTS/watchdog.sh"
wait "$sleeper" 2>/dev/null || :
grep -q 'available_kib=1 db_bytes=24 checkpoint=' "$RUN_ROOT/watchdog.log"
grep -q 'STOP: free space below 2 KiB' "$RUN_ROOT/watchdog.log"
rm "$RUN_ROOT/import.pid"

sleep 30 &
sleeper=$!
printf '%s\n' "$sleeper" > "$RUN_ROOT/run.pid"
"$SCRIPTS/stop.sh"
wait "$sleeper" 2>/dev/null || :
rm "$RUN_ROOT/run.pid"

: > "$CALLS"
COMMIT=aaaaaaaaaaaaaaaa "$SCRIPTS/deploy.sh"
cat > "$tmp/deploy-expected" <<'EXPECTED'
git status --porcelain
git fetch origin
git merge-base --is-ancestor HEAD origin/main
git merge --ff-only origin/main
git rev-parse HEAD
cargo build --locked --release -p edda-galaxy-sync --bin edda-galaxy-sync
cargo build --locked --release -p edda-galaxy --example migrate-online
EXPECTED
diff -u "$tmp/deploy-expected" "$CALLS"
[ "$(cat "$RUN_ROOT/bin/DEPLOYED")" = aaaaaaaaaaaaaaaa ]
[ -x "$RUN_ROOT/bin-unknown/edda-galaxy-sync" ]
printf '%s\n' "$$" > "$RUN_ROOT/run.pid"
COMMIT=bbbbbbbbbbbbbbbb "$SCRIPTS/deploy.sh" --allow-running refs/heads/release
grep -q '^git fetch origin refs/heads/release$' "$CALLS"
[ "$(cat "$RUN_ROOT/bin/DEPLOYED")" = bbbbbbbbbbbbbbbb ]
[ -x "$RUN_ROOT/bin-aaaaaaaaaaaa/edda-galaxy-migrate-online" ]
[ ! -e "$RUN_ROOT/bin-unknown" ]
echo 'Galaxy import dry-run checks passed'
