#!/bin/sh
set -efu
umask 077
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
require_role maintain
export EDDINGTON_IMPORT_ENV
if [ "$#" -eq 0 ]; then
	exec "$SCRIPT_DIR/run-maintain.sh" "$RUN_ROOT"
fi
[ "$#" -eq 1 ] && [ "$1" = "$RUN_ROOT" ] || die "Maintenance RUN_ROOT mismatch"
cd "$RUN_ROOT"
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
	say "$name exit=$rc"
	[ "$rc" -eq 0 ] || exit "$rc"
}

transition=
restart_tmp=
started=
owns_pid=
child=
watchdog=
# Called by a signal or EXIT trap.
# shellcheck disable=SC2329
stop_child() {
	if [ -n "$child" ]; then
		kill -TERM "$child" 2>/dev/null || :
		stop_rc=0
		wait "$child" || stop_rc=$?
		child=
		say "maintain exit=$stop_rc" || :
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
	if [ -n "$started" ] && [ "$(($(date +%s) - started))" -ge 600 ]; then
		rm -f restart.count
	fi
	[ -z "$restart_tmp" ] || rm -f "$restart_tmp"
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
check_start() {
	[ ! -d .deploy-lock ] || die "A deploy is in progress"
	if [ -x "$BIN_DIR/run-maintain.sh" ] && [ "$SCRIPT_DIR" != "$(CDPATH='' cd -- "$BIN_DIR" && pwd)" ]; then
		die "Run $BIN_DIR/run-maintain.sh to use the deployed scripts"
	fi
	live_pid run.pid run-import.sh && die "An import is already running in this root (PID $pid)"
	maintain_live_pid && die "Maintenance is already running (PID $pid)"
	if [ -e disk-floor.stop ]; then
		printf '%s\n' "Disk-floor stop is active. Restore free space and remove $RUN_ROOT/disk-floor.stop." >&2
		exit 0
	fi
}
check_start

attempts=0
if [ -f restart.count ] && IFS= read -r saved_attempts 2>/dev/null < restart.count; then
	# Match the bounded counter format. Incomplete and legacy records start fresh.
	case "$saved_attempts" in
		[1-7]) attempts=$saved_attempts;;
	esac
fi
if [ "$attempts" -gt 0 ]; then
	delay=$((60 << (attempts - 1)))
	[ "$delay" -le 3600 ] || delay=3600
	say "Restart backoff: waiting $delay seconds after $attempts consecutive short starts"
	sleep "$delay" &
	child=$!
	wait "$child"
	child=
fi

mkdir .bin-transition 2>/dev/null || die "A start or binary swap is in progress"
transition=1
check_start

# Persist only when this invocation owns the startup transition.
[ "$attempts" -ge 7 ] || attempts=$((attempts + 1))
restart_tmp=$(mktemp "$RUN_ROOT/.restart.count.XXXXXX")
printf '%s\n' "$attempts" > "$restart_tmp"
mv -f "$restart_tmp" restart.count
restart_tmp=
started=$(date +%s)

load_database_env
floor_status=0
disk_floor "$DATA_VOLUME" || floor_status=$?
case "$floor_status" in
	1)
		touch disk-floor.stop
		rm -f restart.count
		printf '%s\n' "Disk reserve breached. Restore free space and remove $RUN_ROOT/disk-floor.stop." >&2
		exit 0
		;;
	2) die "Cannot measure free space on $DATA_VOLUME";;
esac
SCOPE_ARGS=${SCOPE_ARGS:---all}
interval=${MAINTAIN_INTERVAL_SECONDS:-21600}
require_uint "$interval" MAINTAIN_INTERVAL_SECONDS
[ "$interval" -ge 3600 ] && [ "$interval" -le 604800 ] ||
	die "MAINTAIN_INTERVAL_SECONDS must be 3600 through 604800"
set --
if [ -n "${MAINTAIN_BOOTSTRAP:-}" ]; then
	set -- --bootstrap "$MAINTAIN_BOOTSTRAP"
fi
if [ -n "${MAINTAIN_RETAIN_COMPLETED_PER_TIER:-}" ]; then
	require_uint "$MAINTAIN_RETAIN_COMPLETED_PER_TIER" MAINTAIN_RETAIN_COMPLETED_PER_TIER
	[ "$MAINTAIN_RETAIN_COMPLETED_PER_TIER" -ge 1 ] ||
		die "MAINTAIN_RETAIN_COMPLETED_PER_TIER must be at least 1"
	set -- "$@" --retain-completed-per-tier "$MAINTAIN_RETAIN_COMPLETED_PER_TIER"
fi
case "${MAINTAIN_FILL_GAPS:-0}" in
	0) MAINTAIN_FILL_GAPS=;;
	1) set -- "$@" --fill-gaps;;
	*) die "MAINTAIN_FILL_GAPS must be 0 or 1";;
esac
[ -r "${MAINTAIN_BUDGET_MANIFEST:-$MANIFEST}" ] || die "A full compressed dump manifest is required for configure-budget"
if [ -n "${MAINTAIN_BOOTSTRAP:-}${MAINTAIN_RETAIN_COMPLETED_PER_TIER:-}$MAINTAIN_FILL_GAPS" ]; then
	help=$("$EDDINGTON" galaxy maintain --help) || die "Cannot read maintain help from $EDDINGTON"
fi
if [ -n "${MAINTAIN_BOOTSTRAP:-}" ]; then
	printf '%s\n' "$help" | grep -Eq '(^|[[:space:]])--bootstrap([[:space:]=]|$)' ||
		die "MAINTAIN_BOOTSTRAP requires a binary supporting maintain --bootstrap"
fi
if [ -n "${MAINTAIN_RETAIN_COMPLETED_PER_TIER:-}" ]; then
	printf '%s\n' "$help" | grep -Eq '(^|[[:space:]])--retain-completed-per-tier([[:space:]=]|$)' ||
		die "MAINTAIN_RETAIN_COMPLETED_PER_TIER requires a binary supporting maintain --retain-completed-per-tier"
fi
if [ -n "$MAINTAIN_FILL_GAPS" ]; then
	printf '%s\n' "$help" | grep -Eq '(^|[[:space:]])--fill-gaps([[:space:]=]|$)' ||
		die "MAINTAIN_FILL_GAPS requires a binary supporting maintain --fill-gaps"
fi
mkdir -p tmp
export TMPDIR="$RUN_ROOT/tmp"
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
step configure-budget "$EDDINGTON" galaxy --root "$ROOT" --database-volume "$DATA_VOLUME" \
	--disk-reserve-bytes "$DISK_RESERVE_BYTES" configure-budget \
	--manifest "${MAINTAIN_BUDGET_MANIFEST:-$MANIFEST}" --disk-floor-only

say "maintain start"
"$EDDINGTON" galaxy --root "$ROOT" --database-volume "$DATA_VOLUME" --disk-reserve-bytes "$DISK_RESERVE_BYTES" \
	maintain --reserve-bytes "$DISK_RESERVE_BYTES" --interval-seconds "$interval" "$@" >> "$RUN_ROOT/run.log" 2>&1 &
child=$!
printf '%s\n' "$child" > import.pid
"$SCRIPT_DIR/watchdog.sh" --maintain &
watchdog=$!
rc=0
wait "$child" || rc=$?
child=
say "maintain exit=$rc"
if [ -e disk-floor.stop ] || [ "$rc" -eq 0 ]; then
	rm -f restart.count
	exit 0
fi
exit "$rc"
