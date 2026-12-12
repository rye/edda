#!/bin/sh
set -eu
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
load_database_env
LOG=$RUN_ROOT/watchdog.log
PSQL=${PSQL:-psql}
interval=${WATCHDOG_INTERVAL_SECONDS:-300}
require_uint "$interval" WATCHDOG_INTERVAL_SECONDS
# Round up to a whole KiB for df -k.
minimum_kib=$(awk -v bytes="$DISK_RESERVE_BYTES" 'BEGIN {n=bytes/1024; printf "%.0f\n", int(n)+(n>int(n))}')
probe_file=$(mktemp "$RUN_ROOT/.watchdog-probe.XXXXXX") || probe_file=
identity=edda-galaxy-sync
if [ "${1:-}" = --maintain ]; then
	identity="edda-galaxy-sync --root $ROOT"
fi
active=
cleanup() {
	if [ -n "$active" ]; then
		kill -TERM "$active" 2>/dev/null || :
		wait "$active" || :
	fi
	[ -z "$probe_file" ] || rm -f "$probe_file"
}
trap cleanup EXIT
trap 'exit 0' TERM INT HUP

# Give the background command time to exec before inspecting its identity.
sleep 1 &
active=$!
wait "$active"
active=

while live_pid "$RUN_ROOT/import.pid" "$identity"; do
	import_pid=$pid
	available=$(df -Pk "$DATA_VOLUME" | awk 'NR==2 {print $4}') || available=
	case "$available" in
		''|*[!0-9]*) ;;
		*)
			if [ "$available" -lt "$minimum_kib" ] &&
				live_pid "$RUN_ROOT/import.pid" "$identity" && [ "$pid" = "$import_pid" ]; then
				kill -TERM "$pid" 2>/dev/null || :
				printf 'STOP: free space below %s KiB; SIGTERM %s\n' "$minimum_kib" "$pid" >> "$LOG" || :
				exit 0
			fi
			;;
	esac

	db=
	if [ -n "$probe_file" ]; then
		PGCONNECT_TIMEOUT=10 PGOPTIONS="${PGOPTIONS:+$PGOPTIONS }-c statement_timeout=15000" \
			"$PSQL" -w "$DATABASE_URL" -XAtq -c 'select pg_database_size(current_database())' > "$probe_file" 2>/dev/null &
		active=$!
		# The libpq timeouts bound connecting and the statement, not a stalled
		# backend or socket; never let the probe block the next disk check.
		(sleep "${PROBE_TIMEOUT_SECONDS:-30}"; kill "$active" 2>/dev/null) &
		probe_killer=$!
		if wait "$active"; then
			db=$(cat "$probe_file") || db=
		fi
		kill "$probe_killer" 2>/dev/null || :
		wait "$probe_killer" 2>/dev/null || :
		active=
	fi
	checkpoint=$(cat "$ROOT"/imports/*.json 2>/dev/null) || :
	printf '%s available_kib=%s db_bytes=%s checkpoint=%s\n' \
		"$(date -u '+%Y-%m-%dT%H:%M:%SZ')" "${available:-unknown}" "${db:-unknown}" "${checkpoint:-none}" >> "$LOG" || :
	sleep "$interval" &
	active=$!
	wait "$active"
	active=
done
