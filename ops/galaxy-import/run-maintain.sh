#!/bin/sh
set -efu
umask 077
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
load_database_env
export EDDA_IMPORT_ENV
if [ "$#" -eq 0 ]; then
	exec "$SCRIPT_DIR/run-maintain.sh" "$RUN_ROOT"
fi
[ "$#" -eq 1 ] && [ "$1" = "$RUN_ROOT" ] || die "Maintenance RUN_ROOT mismatch"
SCOPE_ARGS=${SCOPE_ARGS:---all}
interval=${MAINTAIN_INTERVAL_SECONDS:-21600}
require_uint "$interval" MAINTAIN_INTERVAL_SECONDS
[ "$interval" -ge 3600 ] && [ "$interval" -le 604800 ] ||
	die "MAINTAIN_INTERVAL_SECONDS must be 3600 through 604800"
set --
if [ -n "${MAINTAIN_BOOTSTRAP:-}" ]; then
	set -- --bootstrap "$MAINTAIN_BOOTSTRAP"
fi
[ -r "${MAINTAIN_BUDGET_MANIFEST:-$MANIFEST}" ] || die "A full compressed dump manifest is required for configure-budget"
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

mkdir .bin-transition 2>/dev/null || die "A start or binary swap is in progress"
transition=1
owns_pid=
child=
watchdog=
# Called by a signal or EXIT trap.
# shellcheck disable=SC2329
stop_child() {
	if [ -n "$child" ]; then
		kill -TERM "$child" 2>/dev/null || :
		wait "$child" || :
		child=
	fi
}
# Called by a signal or EXIT trap.
# shellcheck disable=SC2329
cleanup() {
	stop_child
	if [ -n "$watchdog" ]; then
		kill -TERM "$watchdog" 2>/dev/null || :
		wait "$watchdog" || :
	fi
	[ -z "$owns_pid" ] || rm -f run.pid import.pid
	[ -z "$transition" ] || rmdir .bin-transition
}
# Called by a signal or EXIT trap.
# shellcheck disable=SC2329
stop() {
	stop_child
	say "stopped by signal" || :
	exit 143
}
trap cleanup EXIT
trap stop TERM INT HUP
[ ! -d .deploy-lock ] || die "A deploy is in progress"
if [ -x "$BIN_DIR/run-maintain.sh" ] && [ "$SCRIPT_DIR" != "$(CDPATH='' cd -- "$BIN_DIR" && pwd)" ]; then
	die "Run $BIN_DIR/run-maintain.sh to use the deployed scripts"
fi
live_pid run.pid run-import.sh && die "An import is already running in this root (PID $pid)"
maintain_live_pid && die "Maintenance is already running (PID $pid)"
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
step configure-budget "$SYNC" --root "$ROOT" --database-volume "$DATA_VOLUME" \
	--disk-reserve-bytes "$DISK_RESERVE_BYTES" configure-budget \
	--manifest "${MAINTAIN_BUDGET_MANIFEST:-$MANIFEST}" --disk-floor-only

say "maintain start"
"$SYNC" --root "$ROOT" --database-volume "$DATA_VOLUME" --disk-reserve-bytes "$DISK_RESERVE_BYTES" \
	maintain --reserve-bytes "$DISK_RESERVE_BYTES" --interval-seconds "$interval" "$@" >> "$RUN_ROOT/run.log" 2>&1 &
child=$!
printf '%s\n' "$child" > import.pid
"$SCRIPT_DIR/watchdog.sh" --maintain &
watchdog=$!
rc=0
wait "$child" || rc=$?
child=
say "maintain exit=$rc"
exit "$rc"
