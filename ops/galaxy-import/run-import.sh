#!/bin/sh
set -efu
umask 077
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
require_role import
load_database_env
: "${SOURCE_DUMP:?Set SOURCE_DUMP}" "${ARTIFACT_KEY:?Set ARTIFACT_KEY}" "${SCOPE_ARGS:?Set SCOPE_ARGS}"
cd "$RUN_ROOT"
mkdir -p tmp
export TMPDIR="$RUN_ROOT/tmp"
EDDINGTON=$BIN_DIR/eddington

step() {
	name=$1
	shift
	say "$name start"
	rc=0
	"$@" >> "$RUN_ROOT/run.log" 2>&1 &
	child=$!
	wait "$child" || rc=$?
	child=
	if [ "$name" != post-import ] || [ "$rc" -ne 0 ]; then
		say "$name exit=$rc"
	fi
	[ "$rc" -eq 0 ] || exit "$rc"
}

mkdir .bin-transition 2>/dev/null || die "A start or binary swap is in progress"
transition=1
owns_pid=
child=
watchdog=
stop_child() {
	if [ -n "$child" ]; then
		kill -TERM "$child" 2>/dev/null || :
		stop_rc=0
		wait "$child" || stop_rc=$?
		child=
		say "import exit=$stop_rc" || :
	fi
}
cleanup() {
	stop_child
	if [ -n "$watchdog" ]; then
		kill -TERM "$watchdog" 2>/dev/null || :
		wait "$watchdog" || :
	fi
	[ -z "$owns_pid" ] || rm -f run.pid import.pid
	[ -z "$transition" ] || rmdir .bin-transition
}
stop() {
	stop_child
	say "stopped by signal" || :
	exit 143
}
trap cleanup EXIT
trap stop TERM INT HUP
[ ! -d .deploy-lock ] || die "A deploy is in progress"
if [ -x "$BIN_DIR/run-import.sh" ] && [ "$SCRIPT_DIR" != "$(CDPATH='' cd -- "$BIN_DIR" && pwd)" ]; then
	die "Run $BIN_DIR/run-import.sh to use the deployed scripts"
fi
maintain_live_pid && die "Maintenance is already running in this root (PID $pid)"
live_pid run.pid run-import.sh && die "An import is already running (PID $pid)"
if [ -n "${REQUIRE_IDLE_PID_FILE:-}" ] && live_pid "$REQUIRE_IDLE_PID_FILE" run-import.sh; then
	die "Prerequisite importer is still running (PID $pid)"
fi
if [ -n "${REQUIRE_DONE_LOG:-}" ]; then
	last_status=$(awk 'NF {line=$0} END {print line}' "$REQUIRE_DONE_LOG" 2>/dev/null) || last_status=
	if ! printf '%s\n' "$last_status" | grep -Eq '(^|[[:space:]])ALL DONE$'; then
		die "Required log does not end with ALL DONE: $REQUIRE_DONE_LOG"
	fi
fi
owns_pid=1
printf '%s\n' "$$" > run.pid
rm -f import.pid
rmdir .bin-transition
transition=

[ -f "$ROOT/scope.json" ] || step init "$EDDINGTON" galaxy --root "$ROOT" init
step migrate "$EDDINGTON" galaxy --root "$ROOT" migrate
# Intentional whitespace-separated arguments, with globbing disabled.
# shellcheck disable=SC2086
step configure-scope "$EDDINGTON" galaxy --root "$ROOT" configure-scope $SCOPE_ARGS
[ -f "$ROOT/artifacts/$ARTIFACT_KEY.complete.json" ] ||
	step adopt "$EDDINGTON" galaxy --root "$ROOT" adopt --manifest "$MANIFEST" --input "$SOURCE_DUMP"
[ -f "$ROOT/storage-budget.json" ] ||
	step configure-budget "$EDDINGTON" galaxy --root "$ROOT" --database-volume "$DATA_VOLUME" \
		--disk-reserve-bytes "$DISK_RESERVE_BYTES" configure-budget --manifest "$MANIFEST" --disk-floor-only

say "import start"
# shellcheck disable=SC2086
"$EDDINGTON" galaxy --root "$ROOT" --database-volume "$DATA_VOLUME" --disk-reserve-bytes "$DISK_RESERVE_BYTES" \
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
floor_status=0
disk_floor "$DATA_VOLUME" || floor_status=$?
case "$floor_status" in
	1) die "Skipping post-import because free space on $DATA_VOLUME is below the disk reserve";;
	2) die "Cannot measure free space on $DATA_VOLUME before post-import";;
esac
step post-import "$SCRIPT_DIR/post-import.sh"
