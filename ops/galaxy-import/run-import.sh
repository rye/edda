#!/bin/sh
set -efu
umask 077
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
load_database_env
: "${SOURCE_DUMP:?Set SOURCE_DUMP}" "${ARTIFACT_KEY:?Set ARTIFACT_KEY}" "${SCOPE_ARGS:?Set SCOPE_ARGS}"
cd "$RUN_ROOT"
mkdir -p tmp
export TMPDIR="$RUN_ROOT/tmp"
SYNC=$BIN_DIR/edda-galaxy-sync

step() {
	name=$1
	shift
	say "$name start"
	rc=0
	"$@" >> "$RUN_ROOT/run.log" 2>&1 &
	child=$!
	wait "$child" || rc=$?
	child=
	say "$name exit=$rc"
	[ "$rc" -eq 0 ] || exit "$rc"
}

if [ -n "${REQUIRE_DONE_LOG:-}" ] && ! grep -Eq '(^|[[:space:]])ALL DONE$' "$REQUIRE_DONE_LOG" 2>/dev/null; then
	say "Required log has no ALL DONE entry: $REQUIRE_DONE_LOG"
	exit 2
fi

mkdir .bin-transition 2>/dev/null || die "A start or binary swap is in progress"
transition=1
owns_pid=
child=
watchdog=
cleanup() {
	if [ -n "$watchdog" ]; then
		kill -TERM "$watchdog" 2>/dev/null || :
		wait "$watchdog" || :
	fi
	[ -z "$owns_pid" ] || rm -f run.pid import.pid
	[ -z "$transition" ] || rmdir .bin-transition
}
stop() {
	say "stopped by signal"
	if [ -n "$child" ]; then
		kill -TERM "$child" 2>/dev/null || :
		wait "$child" || :
	fi
	exit 143
}
trap cleanup EXIT
trap stop TERM INT
live_pid run.pid && die "An import is already running (PID $pid)"
owns_pid=1
printf '%s\n' "$$" > run.pid
rm -f import.pid
rmdir .bin-transition
transition=

[ -f "$ROOT/scope.json" ] || step init "$SYNC" --root "$ROOT" init
step migrate "$SYNC" --root "$ROOT" migrate
# Intentional whitespace-separated arguments, with globbing disabled.
# shellcheck disable=SC2086
step configure-scope "$SYNC" --root "$ROOT" configure-scope $SCOPE_ARGS
[ -f "$ROOT/artifacts/$ARTIFACT_KEY.complete.json" ] ||
	step adopt "$SYNC" --root "$ROOT" adopt --manifest "$MANIFEST" --input "$SOURCE_DUMP"
[ -f "$ROOT/storage-budget.json" ] ||
	step configure-budget "$SYNC" --root "$ROOT" --database-volume "$DATA_VOLUME" \
		--disk-reserve-bytes "$DISK_RESERVE_BYTES" configure-budget --manifest "$MANIFEST" --disk-floor-only

say "import start"
# shellcheck disable=SC2086
"$SYNC" --root "$ROOT" --database-volume "$DATA_VOLUME" --disk-reserve-bytes "$DISK_RESERVE_BYTES" \
	${TELEMETRY_ARGS:-} import --manifest "$MANIFEST" >> "$RUN_ROOT/run.log" 2>&1 &
child=$!
printf '%s\n' "$child" > import.pid
"$SCRIPT_DIR/watchdog.sh" &
watchdog=$!
rc=0
wait "$child" || rc=$?
child=
rm -f import.pid
say "import exit=$rc"
[ "$rc" -eq 0 ] || exit "$rc"
step post-import "$SCRIPT_DIR/post-import.sh"
