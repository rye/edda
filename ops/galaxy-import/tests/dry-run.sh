#!/bin/sh
set -eu
SCRIPTS=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
children=
cleanup() {
	for child in $children; do
		kill -TERM "$child" 2>/dev/null || :
		wait "$child" 2>/dev/null || :
	done
	rm -rf "$tmp"
}
trap cleanup EXIT
export SCRIPTS
fixture="$tmp/fixture's directory"
export HOME="$tmp/home"
export CALLS="$tmp/calls"
export RUN_ROOT="$fixture/run"
export EDDINGTON_IMPORT_ENV="$tmp/import.env"
export CARGO_HOME="$fixture/cargo"
export CARGO_TARGET_DIR="$fixture/target"
export DATABASE_URL='postgresql:///fixture?host=/tmp&port=5432&user=fixture'
mkdir -p "$HOME" "$tmp/stubs" "$RUN_ROOT/bin" "$RUN_ROOT/root/imports"
export PATH="$tmp/stubs:$PATH"
cat > "$EDDINGTON_IMPORT_ENV" <<'ENV'
EDDINGTON_ROLE=import
DATA_VOLUME="$RUN_ROOT/.."
DISK_RESERVE_BYTES=1025
SOURCE_DUMP="$RUN_ROOT/dump with spaces.json.gz"
ARTIFACT_KEY=fixture
SCOPE_ARGS='--all'
TELEMETRY_ARGS='--coverage-detail 10 20 500'
ENV
cat > "$RUN_ROOT/bin/eddington" <<'STUB'
#!/bin/sh
set -eu
[ -n "$DATABASE_URL" ]
[ "$1" = galaxy ]
shift
if [ "$*" = "maintain --help" ]; then
	[ -n "${OLD_BINARY:-}" ] || printf '  --bootstrap <MODE>\n  --retain-completed-per-tier <N>\n  --fill-gaps\n'
	exit 0
fi
printf 'sync' >> "$CALLS"
printf ' <%s>' "$@" >> "$CALLS"
printf '\n' >> "$CALLS"
case " $* " in
	*' migrate '*)
		if [ -n "${CHECK_DB:-}" ] && [ ! -f "$RUN_ROOT/db-back" ]; then
			[ -z "${LONG_RUN:-}" ] || printf '1600\n' > "$RUN_ROOT/clock"
			exit 20
		fi
		;;
	*' maintain '*)
		[ -z "${FAIL_MAINTAIN:-}" ] || exit 2
		if [ -n "${HOLD_MAINTAIN:-}" ]; then
			trap 'exit 130' TERM
			printf 'ready\n' > "$RUN_ROOT/child-ready-$$"
			while :; do sleep 1; done
		fi
		;;
	*' storage-report '*) exit "${FAIL_REPORT:-0}";;
	*' import '*)
		if [ -n "${HOLD_IMPORT:-}" ]; then
			trap 'if [ -n "${COMPLETE_ON_TERM:-}" ]; then
				printf "%s\n" "{\"complete\": true}" > "$RUN_ROOT/root/imports/fixture-scope.json"
				exit 0
			fi
			exit 130' TERM
			printf 'ready\n' > "$RUN_ROOT/child-ready-$$"
			while :; do sleep 1; done
		fi
		printf '{"complete": true}\n' > "$RUN_ROOT/root/imports/fixture-scope.json"
		;;
esac
STUB
cat > "$tmp/stubs/psql" <<'STUB'
#!/bin/sh
set -eu
[ "$PGCONNECT_TIMEOUT" = 10 ]
[ "$PGOPTIONS" = '-c statement_timeout=15000' ]
printf '%s\n' "$$" > "$RUN_ROOT/probed"
if [ -n "${HANG_PROBE:-}" ]; then exec sleep 30; fi
echo 24
STUB
cat > "$tmp/stubs/df" <<'STUB'
#!/bin/sh
echo 'Filesystem 1024-blocks Used Available Capacity Mounted on'
available=${AVAILABLE:-$(cat "$RUN_ROOT/available" 2>/dev/null || echo 80)}
echo "fixture 100 20 $available 20% /"
STUB
cat > "$tmp/stubs/git" <<'STUB'
#!/bin/sh
set -eu
if [ "$*" = "rev-parse --git-common-dir" ]; then
	printf '%s\n' "$GIT_COMMON_FIXTURE"
	exit 0
fi
case "$1 ${2:-}" in
	"worktree add") printf 'git worktree add --detach %s\n' "$5" >> "$CALLS";;
	"worktree remove") echo 'git worktree remove --force' >> "$CALLS";;
	*) printf 'git %s\n' "$*" >> "$CALLS";;
esac
case "$1" in
	status) printf '%s' "${DIRTY:-}";;
	merge-base) [ -z "${DIVERGED:-}" ];;
	rev-parse) printf '%s\n' "${COMMIT:?}";;
	worktree)
		if [ "$2" = add ]; then
			mkdir -p "$4/ops" "$4/apps/edd-ui"
			cp -R "$SCRIPTS" "$4/ops/galaxy-import"
		else
			rm -rf "$4"
		fi
		;;
esac
STUB
cat > "$tmp/stubs/bun" <<'STUB'
#!/bin/sh
[ "$*" = "install --frozen-lockfile" ] || exit 1
echo 'bun install --frozen-lockfile' >> "$CALLS"
STUB
cat > "$tmp/stubs/cargo" <<'STUB'
#!/bin/sh
set -eu
[ -n "$CARGO_HOME" ] && [ "$CARGO_BUILD_JOBS" -eq 4 ]
case "$PWD" in "$CARGO_TARGET_DIR"/.deploy-source.*/source) ;; *) exit 1;; esac
[ -d "$RUN_ROOT/.deploy-lock" ]
if [ -n "${FAIL_BUILD:-}" ]; then exit 20; fi
printf 'cargo %s\n' "$*" >> "$CALLS"
mkdir -p "$CARGO_TARGET_DIR/release"
printf '#!/bin/sh\n' > "$CARGO_TARGET_DIR/release/eddington"
STUB
cat > "$tmp/stubs/taskpolicy" <<'STUB'
#!/bin/sh
set -eu
[ "$1" = -c ] && [ "$2" = utility ]
shift 2
exec "$@"
STUB
cat > "$tmp/stubs/ssh" <<'STUB'
#!/bin/sh
set -eu
for command do :; done
if IFS= read -r incoming; then
	[ "$incoming" = 'fixture:pass\word' ]
	case "$command" in *"$incoming"*) exit 99;; esac
	printf '%s\n' "$incoming" | sh -c "$command"
else
	sh -c "$command" </dev/null
fi
STUB
cat > "$tmp/stubs/id" <<'STUB'
#!/bin/sh
[ "$1" = -u ] || exit 1
echo "${TEST_UID:-501}"
STUB
export GIT_COMMON_FIXTURE="$tmp/git-common"
mkdir "$GIT_COMMON_FIXTURE"
cat > "$tmp/stubs/date" <<'STUB'
#!/bin/sh
if [ "$*" = +%s ] && [ -n "${LONG_RUN:-}" ]; then
	cat "$RUN_ROOT/clock"
else
	exec /bin/date "$@"
fi
STUB
cat > "$tmp/stubs/sleep" <<'STUB'
#!/bin/sh
case "${STUB_BACKOFF:-}:$*" in
	1:60|1:120|1:240|1:480|1:960|1:1920|1:3600)
		printf '%s\n' "$1" >> "$RUN_ROOT/delays"
		[ -z "${HOLD_BACKOFF:-}" ] || exec /bin/sleep "$1"
		;;
	*) exec /bin/sleep "$@";;
esac
STUB
chmod +x "$RUN_ROOT/bin/"* "$tmp/stubs/"*

refuses() {
	expected=$1
	shift
	if "$@" > "$tmp/refusal" 2>&1; then
		echo "Expected failure: $*" >&2
		exit 1
	fi
	if ! grep -Fq "$expected" "$tmp/refusal"; then
		cat "$tmp/refusal" >&2
		exit 1
	fi
}

refuses 'Cannot read' env EDDINGTON_IMPORT_ENV="$tmp/missing" "$SCRIPTS/run-import.sh"
refuses 'Cannot read' env EDDINGTON_IMPORT_ENV="$tmp/missing" "$SCRIPTS/deploy.sh"
refuses 'dirty tree' env DIRTY=changed "$SCRIPTS/deploy.sh"
refuses 'non-fast-forward' env DIVERGED=1 "$SCRIPTS/deploy.sh"
: > "$CALLS"
await_file() {
	for _ in 1 2 3 4 5; do
		[ ! -s "$1" ] || return 0
		sleep 1
	done
	echo "Timed out waiting for $1" >&2
	return 1
}
mkdir -p "$fixture/clone/ops"
ln -s "$SCRIPTS" "$fixture/clone/ops/galaxy-import"
export EDDINGTON_IMPORT_HOST=db-host EDDINGTON_IMPORT_CLONE="$fixture/clone"
export EDDINGTON_IMPORT_REMOTE_ENV="$EDDINGTON_IMPORT_ENV"
export PGPASS_PORT=5432 PGPASS_DATABASE=fixture PGPASS_USER=fixture

: > "$HOME/.pgpass"
refuses 'No matching password' "$SCRIPTS/start-remote.sh"
printf '%s\n' 'db-host:5432:fixture:fixture:fixture\:pass\\word' > "$HOME/.pgpass"

sleep 30 &
unrelated=$!
children=$unrelated
printf '%s\n' "$unrelated" > "$RUN_ROOT/run.pid"
"$SCRIPTS/stop.sh" | grep -q 'No importer is running'
kill -0 "$unrelated"
printf '%s\n' "$unrelated" > "$RUN_ROOT/import.pid"
AVAILABLE=1 "$SCRIPTS/watchdog.sh"
kill -0 "$unrelated"
kill -TERM "$unrelated"
wait "$unrelated" 2>/dev/null || :
children=

mkdir "$RUN_ROOT/.deploy-lock"
refuses 'deploy is in progress' "$SCRIPTS/run-import.sh"
refuses 'deploy is in progress' sh -x "$SCRIPTS/start-remote.sh"
if grep -Fq 'fixture:pass' "$tmp/refusal"; then
	echo 'Password appeared in launcher trace' >&2
	exit 1
fi
rmdir "$RUN_ROOT/.deploy-lock"
refuses 'Required log does not end with ALL DONE' env REQUIRE_DONE_LOG="$tmp/missing-prerequisite" "$SCRIPTS/run-import.sh"
printf '%s\n' 'ALL DONE' 'a new run started' > "$tmp/previous.log"
refuses 'Required log does not end with ALL DONE' env REQUIRE_DONE_LOG="$tmp/previous.log" "$SCRIPTS/run-import.sh"
refuses 'Could not confirm importer startup' env REQUIRE_DONE_LOG="$tmp/previous.log" "$SCRIPTS/start-remote.sh"
grep -q 'Required log does not end with ALL DONE' "$tmp/refusal"

# Without explicit paths, the old default locations work until the new ones exist.
# Each environment file names itself in the error, which shows the file that was read.
: > "$CALLS"
new_env=$HOME/.config/eddington/galaxy-import.env
old_env=$HOME/.config/edda/galaxy-import.env
used() {
	if "$@" > "$tmp/defaults" 2>&1; then
		echo "Expected failure: $*" >&2
		exit 1
	fi
	grep '^Required log' "$tmp/defaults" | sed 's/.*: //'
}
import_defaults() {
	used env -u EDDINGTON_IMPORT_ENV "$@" "$SCRIPTS/run-import.sh"
}
remote_defaults() {
	used env -u EDDINGTON_IMPORT_ENV -u EDDINGTON_IMPORT_REMOTE_ENV -u EDDINGTON_IMPORT_CLONE \
		"$@" "$SCRIPTS/start-remote.sh"
}
mark() {
	mkdir -p "${1%/*}"
	cp "$EDDINGTON_IMPORT_ENV" "$1"
	printf 'REQUIRE_DONE_LOG=%s\n' "$2" >> "$1"
}
mark "$old_env" old
mark "$tmp/explicit.env" explicit
ln -s "$fixture/clone" "$HOME/edda"
[ "$(import_defaults)" = old ]
grep -Fq "$old_env is deprecated, use $new_env" "$tmp/defaults"
[ "$(remote_defaults)" = old ]
grep -Fq "$old_env is deprecated, use $new_env" "$tmp/defaults"
grep -Fq "$HOME/edda is deprecated, use $HOME/eddington" "$tmp/defaults"
[ "$(import_defaults EDDINGTON_IMPORT_ENV="$tmp/explicit.env")" = explicit ]
# The new locations win when both exist. The empty clone cannot start a runner.
mark "$new_env" new
mv "$HOME/edda" "$HOME/eddington"
mkdir "$HOME/edda"
[ "$(import_defaults)" = new ]
[ "$(remote_defaults)" = new ]
if grep -q deprecated "$tmp/defaults"; then
	echo 'Warned about an unused old default' >&2
	exit 1
fi
rm "$HOME/eddington"
mkdir "$HOME/eddington"
[ "$(remote_defaults EDDINGTON_IMPORT_CLONE="$fixture/clone" \
	EDDINGTON_IMPORT_REMOTE_ENV="$tmp/explicit.env")" = explicit ]
rm -r "$HOME/.config" "$HOME/edda" "$HOME/eddington"
[ ! -s "$CALLS" ]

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
if FAIL_REPORT=1 "$SCRIPTS/post-import.sh"; then
	echo 'Expected a failed storage report' >&2
	exit 1
fi
grep -q 'storage-report exit=1$' "$RUN_ROOT/run.log"
[ "$(grep -c ' ALL DONE$' "$RUN_ROOT/run.log")" -eq "$done_count" ]

rm -f "$RUN_ROOT/probed"
HOLD_IMPORT=1 HANG_PROBE=1 "$SCRIPTS/run-import.sh" &
runner=$!
children=$runner
await_file "$RUN_ROOT/import.pid"
IFS= read -r importer < "$RUN_ROOT/import.pid"
# The probe starts with the expected timeouts. Stop must also cancel a hung client.
await_file "$RUN_ROOT/probed"
IFS= read -r probe < "$RUN_ROOT/probed"
refuses 'already running' "$SCRIPTS/run-import.sh"
refuses 'is running' "$SCRIPTS/deploy.sh"
refuses 'already running' "$SCRIPTS/start-remote.sh"
cp "$RUN_ROOT/run.pid" "$tmp/prerequisite.pid"
mv "$RUN_ROOT/run.pid" "$tmp/runner.pid"
refuses 'Prerequisite importer is still running' env REQUIRE_IDLE_PID_FILE="$tmp/prerequisite.pid" "$SCRIPTS/start-remote.sh"
mv "$tmp/runner.pid" "$RUN_ROOT/run.pid"
# A directory at the log path forces append failure even when the test runs as root.
mv "$RUN_ROOT/run.log" "$RUN_ROOT/run.saved"
mkdir "$RUN_ROOT/run.log"
"$SCRIPTS/stop.sh"
rc=0
wait "$runner" || rc=$?
children=
[ "$rc" -eq 143 ]
if kill -0 "$importer" 2>/dev/null; then
	echo 'Importer survived runner stop' >&2
	exit 1
fi
if kill -0 "$probe" 2>/dev/null; then
	echo 'Telemetry probe survived runner stop' >&2
	exit 1
fi
[ ! -e "$RUN_ROOT/run.pid" ]
[ ! -e "$RUN_ROOT/import.pid" ]
rmdir "$RUN_ROOT/run.log"
mv "$RUN_ROOT/run.saved" "$RUN_ROOT/run.log"

rm -f "$RUN_ROOT/watchdog.log"
mkdir "$RUN_ROOT/watchdog.log"
HOLD_IMPORT=1 "$RUN_ROOT/bin/eddington" galaxy import &
importer=$!
children=$importer
await_file "$RUN_ROOT/child-ready-$importer"
printf '%s\n' "$importer" > "$RUN_ROOT/import.pid"
rm -f "$RUN_ROOT/probed"
AVAILABLE=1 "$SCRIPTS/watchdog.sh"
rc=0
wait "$importer" || rc=$?
children=
[ "$rc" -eq 130 ]
[ ! -e "$RUN_ROOT/probed" ]
rm "$RUN_ROOT/import.pid"
rmdir "$RUN_ROOT/watchdog.log"

# A hung telemetry probe must not block the next disk-floor check.
HOLD_IMPORT=1 "$RUN_ROOT/bin/eddington" galaxy import &
importer=$!
children=$importer
await_file "$RUN_ROOT/child-ready-$importer"
printf '%s\n' "$importer" > "$RUN_ROOT/import.pid"
rm -f "$RUN_ROOT/probed" "$RUN_ROOT/available"
HANG_PROBE=1 PROBE_TIMEOUT_SECONDS=1 WATCHDOG_INTERVAL_SECONDS=1 "$SCRIPTS/watchdog.sh" &
watchdog=$!
(sleep 20; kill -KILL "$importer") 2>/dev/null &
guard=$!
children="$importer $watchdog $guard"
await_file "$RUN_ROOT/probed"
echo 1 > "$RUN_ROOT/available"
rc=0
wait "$importer" || rc=$?
wait "$watchdog" || :
kill "$guard" 2>/dev/null || :
wait "$guard" 2>/dev/null || :
children=
rm -f "$RUN_ROOT/available" "$RUN_ROOT/import.pid"
if [ "$rc" -ne 130 ]; then
	echo "Hung probe blocked the disk floor (importer exit $rc)" >&2
	exit 1
fi

# A successful import exit after the watchdog signals must not start the post-import steps.
: > "$CALLS"
HOLD_IMPORT=1 COMPLETE_ON_TERM=1 WATCHDOG_INTERVAL_SECONDS=1 "$SCRIPTS/run-import.sh" &
runner=$!
children=$runner
await_file "$RUN_ROOT/import.pid"
IFS= read -r importer < "$RUN_ROOT/import.pid"
await_file "$RUN_ROOT/child-ready-$importer"
printf '%s\n' 1 > "$RUN_ROOT/available"
rc=0
wait "$runner" || rc=$?
children=
[ "$rc" -eq 1 ]
grep -q "SIGTERM $importer$" "$RUN_ROOT/watchdog.log"
tail -n 1 "$RUN_ROOT/run.log" | grep -q ' import exit=0$'
if grep -q '<storage-report>$' "$CALLS"; then
	echo 'Post-import ran below the disk floor' >&2
	exit 1
fi
rm "$RUN_ROOT/available"

# Maintenance uses a separate state directory and a metadata-only budget anchor.
import_env=$EDDINGTON_IMPORT_ENV
export EDDINGTON_IMPORT_ENV="$tmp/maintain.env"
sed 's/^EDDINGTON_ROLE=import$/EDDINGTON_ROLE=maintain/' "$import_env" > "$EDDINGTON_IMPORT_ENV"
export EDDINGTON_IMPORT_REMOTE_ENV="$EDDINGTON_IMPORT_ENV"
export RUN_ROOT="$fixture/maintenance" STUB_BACKOFF=1
mkdir -p "$RUN_ROOT/bin" "$RUN_ROOT/root"
cp "$fixture/run/bin/eddington" "$RUN_ROOT/bin/"
touch "$RUN_ROOT/baseline-manifest.json"
refuses 'Cannot read' env EDDINGTON_IMPORT_ENV="$tmp/missing" "$SCRIPTS/run-maintain.sh"
refuses 'Remote import environment is missing' env EDDINGTON_IMPORT_REMOTE_ENV="$tmp/missing" "$SCRIPTS/start-remote-maintain.sh"
mkdir "$RUN_ROOT/.deploy-lock"
refuses 'deploy is in progress' "$SCRIPTS/run-maintain.sh"
refuses 'deploy is in progress' "$SCRIPTS/start-remote-maintain.sh"
rmdir "$RUN_ROOT/.deploy-lock"
: > "$CALLS"
refuses 'Refusing to run as root' env TEST_UID=0 "$SCRIPTS/run-maintain.sh"
refuses 'Refusing to run as root' env TEST_UID=0 "$SCRIPTS/deploy.sh"
refuses 'Set EDDINGTON_ROLE=maintain' env EDDINGTON_IMPORT_ENV="$import_env" "$SCRIPTS/run-maintain.sh"
refuses 'Set EDDINGTON_ROLE=import' "$SCRIPTS/run-import.sh"
refuses 'requires a binary supporting maintain --bootstrap' env OLD_BINARY=1 MAINTAIN_BOOTSTRAP=month "$SCRIPTS/run-maintain.sh"
refuses 'Could not confirm maintenance startup' env OLD_BINARY=1 MAINTAIN_BOOTSTRAP=month "$SCRIPTS/start-remote-maintain.sh"
refuses 'must be at least 1' env MAINTAIN_RETAIN_COMPLETED_PER_TIER=0 "$SCRIPTS/run-maintain.sh"
refuses 'requires a binary supporting maintain --retain-completed-per-tier' env OLD_BINARY=1 MAINTAIN_RETAIN_COMPLETED_PER_TIER=2 "$SCRIPTS/run-maintain.sh"
refuses 'must be 0 or 1' env MAINTAIN_FILL_GAPS=yes "$SCRIPTS/run-maintain.sh"
refuses 'requires a binary supporting maintain --fill-gaps' env OLD_BINARY=1 MAINTAIN_FILL_GAPS=1 "$SCRIPTS/run-maintain.sh"
[ ! -s "$CALLS" ]
[ ! -e "$RUN_ROOT/run.pid" ]
AVAILABLE=1 "$SCRIPTS/run-maintain.sh" 2> "$tmp/floor"
grep -q 'Disk reserve breached' "$tmp/floor"
[ -f "$RUN_ROOT/disk-floor.stop" ]
"$SCRIPTS/run-maintain.sh" 2> "$tmp/floor"
grep -q 'Disk-floor stop is active' "$tmp/floor"
[ ! -s "$CALLS" ]
rm "$RUN_ROOT/disk-floor.stop"
refuses 'Could not confirm maintenance startup' env FAIL_MAINTAIN=1 "$SCRIPTS/start-remote-maintain.sh"
: > "$CALLS"
MAINTAIN_BOOTSTRAP=month MAINTAIN_INTERVAL_SECONDS=3600 MAINTAIN_RETAIN_COMPLETED_PER_TIER=2 MAINTAIN_FILL_GAPS=1 "$SCRIPTS/run-maintain.sh"
root=$RUN_ROOT/root
cat > "$tmp/maintain-expected" <<EXPECTED
sync <--root> <$root> <init>
sync <--root> <$root> <migrate>
sync <--root> <$root> <configure-scope> <--all>
sync <--root> <$root> <--database-volume> <$RUN_ROOT/..> <--disk-reserve-bytes> <1025> <configure-budget> <--manifest> <$RUN_ROOT/baseline-manifest.json> <--disk-floor-only>
sync <--root> <$root> <--database-volume> <$RUN_ROOT/..> <--disk-reserve-bytes> <1025> <maintain> <--reserve-bytes> <1025> <--interval-seconds> <3600> <--bootstrap> <month> <--retain-completed-per-tier> <2> <--fill-gaps>
EXPECTED
diff -u "$tmp/maintain-expected" "$CALLS"

HOLD_MAINTAIN=1 "$SCRIPTS/run-maintain.sh" "$RUN_ROOT" &
runner=$!
children=$runner
await_file "$RUN_ROOT/import.pid"
IFS= read -r maintainer < "$RUN_ROOT/import.pid"
await_file "$RUN_ROOT/child-ready-$maintainer"
refuses 'already running' "$SCRIPTS/run-maintain.sh"
refuses 'already running' "$SCRIPTS/start-remote-maintain.sh"
refuses 'is running' "$SCRIPTS/deploy.sh"
mkdir "$fixture/other"
printf '%s\n' "$runner" > "$fixture/other/run.pid"
RUN_ROOT="$fixture/other" "$SCRIPTS/stop-maintain.sh" | grep -q 'No maintenance runner'
kill -0 "$runner"
"$SCRIPTS/stop-maintain.sh"
rc=0
wait "$runner" || rc=$?
children=
[ "$rc" -eq 143 ]
grep -q 'maintain exit=130$' "$RUN_ROOT/run.log"
if kill -0 "$maintainer" 2>/dev/null; then
	echo "Maintenance process survived runner stop" >&2
	exit 1
fi
[ ! -e "$RUN_ROOT/run.pid" ]
[ ! -e "$RUN_ROOT/import.pid" ]
HOLD_MAINTAIN=1 WATCHDOG_INTERVAL_SECONDS=1 "$SCRIPTS/run-maintain.sh" &
runner=$!
children=$runner
await_file "$RUN_ROOT/import.pid"
IFS= read -r maintainer < "$RUN_ROOT/import.pid"
await_file "$RUN_ROOT/child-ready-$maintainer"
echo 1 > "$RUN_ROOT/available"
wait "$runner"
children=
[ -f "$RUN_ROOT/disk-floor.stop" ]
grep -q 'STOP: free space below 2 KiB' "$RUN_ROOT/watchdog.log"
rm "$RUN_ROOT/disk-floor.stop" "$RUN_ROOT/available"
HOLD_MAINTAIN=1 "$SCRIPTS/start-remote-maintain.sh"
IFS= read -r maintainer < "$RUN_ROOT/import.pid"
await_file "$RUN_ROOT/child-ready-$maintainer"
"$SCRIPTS/stop-maintain.sh"
# Early failures keep retrying through the cap, and startup recovers when DB returns.
: > "$RUN_ROOT/restart.count"
: > "$RUN_ROOT/delays"
for _ in 1 2 3 4 5 6 7 8; do
	rc=0
	CHECK_DB=1 "$SCRIPTS/run-maintain.sh" || rc=$?
	[ "$rc" -eq 20 ]
done
printf '%s\n' 60 120 240 480 960 1920 3600 > "$tmp/expected-delays"
diff -u "$tmp/expected-delays" "$RUN_ROOT/delays"
: > "$RUN_ROOT/delays"
HOLD_BACKOFF=1 CHECK_DB=1 "$SCRIPTS/run-maintain.sh" &
runner=$!
children=$runner
await_file "$RUN_ROOT/delays"
[ ! -e "$RUN_ROOT/run.pid" ]
[ ! -d "$RUN_ROOT/.bin-transition" ]
kill -TERM "$runner"
rc=0
wait "$runner" || rc=$?
children=
[ "$rc" -eq 143 ]
touch "$RUN_ROOT/db-back"
CHECK_DB=1 "$SCRIPTS/run-maintain.sh"
[ ! -e "$RUN_ROOT/restart.count" ]
rm "$RUN_ROOT/db-back"

# A long failed run clears the previous short-failure streak.
printf '3\n' > "$RUN_ROOT/restart.count"
printf '1000\n' > "$RUN_ROOT/clock"
rc=0
LONG_RUN=1 CHECK_DB=1 "$SCRIPTS/run-maintain.sh" || rc=$?
[ "$rc" -eq 20 ]
[ ! -e "$RUN_ROOT/restart.count" ]
: > "$RUN_ROOT/delays"
rc=0
CHECK_DB=1 "$SCRIPTS/run-maintain.sh" || rc=$?
[ "$rc" -eq 20 ]
[ ! -s "$RUN_ROOT/delays" ]
[ "$(cat "$RUN_ROOT/restart.count")" -eq 1 ]

export RUN_ROOT="$fixture/run" EDDINGTON_IMPORT_ENV="$import_env" EDDINGTON_IMPORT_REMOTE_ENV="$import_env"
mkdir -p "$CARGO_TARGET_DIR/.galaxy-deploy-lock"
refuses "$CARGO_TARGET_DIR/.galaxy-deploy-lock" "$SCRIPTS/deploy.sh"
rmdir "$CARGO_TARGET_DIR/.galaxy-deploy-lock"
mkdir "$GIT_COMMON_FIXTURE/galaxy-deploy.lock"
refuses "$GIT_COMMON_FIXTURE/galaxy-deploy.lock" "$SCRIPTS/deploy.sh"
rmdir "$GIT_COMMON_FIXTURE/galaxy-deploy.lock"

: > "$CALLS"
if COMMIT=aaaaaaaaaaaaaaaa FAIL_BUILD=1 "$SCRIPTS/deploy.sh"; then
	echo 'Expected build failure' >&2
	exit 1
fi
[ ! -e "$RUN_ROOT/bin/DEPLOYED" ]
if grep -q '^git merge --ff-only' "$CALLS"; then
	echo 'Clone changed before build completed' >&2
	exit 1
fi
: > "$CALLS"
COMMIT=aaaaaaaaaaaaaaaa "$SCRIPTS/deploy.sh"
cat > "$tmp/deploy-expected" <<'EXPECTED'
git status --porcelain
git fetch origin
git merge-base --is-ancestor HEAD origin/main
git rev-parse --verify origin/main^{commit}
git worktree add --detach aaaaaaaaaaaaaaaa
bun install --frozen-lockfile
cargo build --locked --release -p eddington
git status --porcelain
git merge --ff-only aaaaaaaaaaaaaaaa
git worktree remove --force
EXPECTED
diff -u "$tmp/deploy-expected" "$CALLS"
[ "$(cat "$RUN_ROOT/bin/DEPLOYED")" = aaaaaaaaaaaaaaaa ]
[ -x "$RUN_ROOT/bin-unknown/eddington" ]
[ -x "$RUN_ROOT/bin/run-import.sh" ]
[ -x "$RUN_ROOT/bin/run-maintain.sh" ]
[ -x "$RUN_ROOT/bin/stop-maintain.sh" ]
[ -r "$RUN_ROOT/bin/common.sh" ]
refuses 'to use the deployed scripts' "$SCRIPTS/run-import.sh"
COMMIT=bbbbbbbbbbbbbbbb "$SCRIPTS/deploy.sh" --allow-running refs/heads/release > "$tmp/deploy"
grep -q '^git fetch origin refs/heads/release$' "$CALLS"
grep -q 'Removing fallback .*bin-unknown$' "$tmp/deploy"
[ "$(cat "$RUN_ROOT/bin/DEPLOYED")" = bbbbbbbbbbbbbbbb ]
[ -x "$RUN_ROOT/bin-aaaaaaaaaaaa/eddington" ]
[ -x "$RUN_ROOT/bin-aaaaaaaaaaaa/run-import.sh" ]
[ ! -e "$RUN_ROOT/bin-unknown" ]
: > "$CALLS"
refuses 'Target already exists as a fallback' env COMMIT=aaaaaaaaaaaaaaaa "$SCRIPTS/deploy.sh"
if grep -q '^cargo ' "$CALLS"; then
	echo 'Built a target that already exists as a fallback' >&2
	exit 1
fi

# A fallback stays while a process runs from it, under the path it had as bin/.
deploy() {
	commit=$1
	shift
	env COMMIT="$commit" "$@" "$SCRIPTS/deploy.sh" --allow-running > "$tmp/deploy"
}
cp /bin/sleep "$RUN_ROOT/bin/eddington"
# macOS does not run a copy of a system binary with the original signature.
if command -v codesign >/dev/null 2>&1; then
	codesign --force --sign - "$RUN_ROOT/bin/eddington" 2>/dev/null
fi
"$RUN_ROOT/bin/eddington" 300 &
running=$!
# Another process only has its working directory there.
(cd "$RUN_ROOT/bin" && exec /bin/sleep 300) &
visiting=$!
children="$running $visiting"
deploy cccccccccccccccc
grep -q 'Removing fallback .*bin-aaaaaaaaaaaa$' "$tmp/deploy"
kill -0 "$running"
deploy dddddddddddddddd
grep -q 'Keeping fallback .*bin-bbbbbbbbbbbb: a running process uses it$' "$tmp/deploy"
[ -x "$RUN_ROOT/bin-bbbbbbbbbbbb/eddington" ]
deploy eeeeeeeeeeeeeeee KEEP_FALLBACKS=0
grep -q 'Removing fallback .*bin-dddddddddddd$' "$tmp/deploy"
grep -q 'Removing fallback .*bin-cccccccccccc$' "$tmp/deploy"
[ -x "$RUN_ROOT/bin-bbbbbbbbbbbb/eddington" ]
# A removed directory can be put back for a process that still runs from it.
cp "$RUN_ROOT/bin-bbbbbbbbbbbb/eddington" "$tmp/same-binary"
rm -rf "$RUN_ROOT/bin-bbbbbbbbbbbb"
mkdir "$RUN_ROOT/bin-bbbbbbbbbbbb"
cp "$tmp/same-binary" "$RUN_ROOT/bin-bbbbbbbbbbbb/eddington"
kill -TERM "$visiting"
wait "$visiting" 2>/dev/null || :
children=$running
deploy 1212121212121212 KEEP_FALLBACKS=0
grep -q 'Keeping fallback .*bin-bbbbbbbbbbbb: a running process uses it$' "$tmp/deploy"
grep -q 'Removing fallback .*bin-eeeeeeeeeeee$' "$tmp/deploy"
kill -TERM "$running"
wait "$running" 2>/dev/null || :
children=
# A working directory alone also keeps a fallback.
(cd "$RUN_ROOT/bin-bbbbbbbbbbbb" && exec /bin/sleep 300) &
visiting=$!
children=$visiting
deploy 3434343434343434 KEEP_FALLBACKS=0
grep -q 'Keeping fallback .*bin-bbbbbbbbbbbb: a running process uses it$' "$tmp/deploy"
grep -q 'Removing fallback .*bin-121212121212$' "$tmp/deploy"
kill -TERM "$visiting"
wait "$visiting" 2>/dev/null || :
children=
# Nothing is removed if lsof fails, even after it printed a part of the list, or
# if the list misses the file that deploy holds open.
real_root=$(CDPATH='' cd -- "$RUN_ROOT" && pwd -P)
cat > "$tmp/stubs/lsof" <<STUB
#!/bin/sh
printf 'p1\nn/dev/null\n'
[ -z "\${LSOF_FAILS:-}" ] || printf 'p2\nn%s\np3\n' "$real_root/bin/DEPLOYED"
exit "\${LSOF_FAILS:-0}"
STUB
chmod +x "$tmp/stubs/lsof"
deploy ffffffffffffffff KEEP_FALLBACKS=0
[ "$(grep -c 'Keeping fallback .*: cannot check for running processes with lsof$' "$tmp/deploy")" -eq 2 ]
deploy 5656565656565656 KEEP_FALLBACKS=0 LSOF_FAILS=1
[ "$(grep -c 'Keeping fallback .*: cannot check for running processes with lsof$' "$tmp/deploy")" -eq 3 ]
for kept in bbbbbbbbbbbb 343434343434 ffffffffffff; do
	[ -d "$RUN_ROOT/bin-$kept" ]
done
rm "$tmp/stubs/lsof"
# A later deploy removes what earlier ones kept.
deploy abababababababab KEEP_FALLBACKS=0
for kept in bbbbbbbbbbbb 343434343434 ffffffffffff 565656565656; do
	[ ! -e "$RUN_ROOT/bin-$kept" ]
done
echo 'Galaxy import dry-run checks passed'
