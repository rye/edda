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
sleeper=
trap 'if [ -n "$sleeper" ]; then kill -TERM "$sleeper" 2>/dev/null || :; wait "$sleeper" || :; fi; exit 0' TERM INT

while live_pid "$RUN_ROOT/import.pid"; do
	import_pid=$pid
	available=$(df -Pk "$DATA_VOLUME" | awk 'NR==2 {print $4}') || available=
	db=$("$PSQL" -w "$DATABASE_URL" -XAtq -c 'select pg_database_size(current_database())' 2>/dev/null) || db=
	checkpoint=$(cat "$ROOT"/imports/*.json 2>/dev/null) || :
	printf '%s available_kib=%s db_bytes=%s checkpoint=%s\n' \
		"$(date -u '+%Y-%m-%dT%H:%M:%SZ')" "${available:-unknown}" "${db:-unknown}" "${checkpoint:-none}" >> "$LOG"
	case "$available" in
		''|*[!0-9]*) ;;
		*)
			if [ "$available" -lt "$minimum_kib" ] &&
				live_pid "$RUN_ROOT/import.pid" && [ "$pid" = "$import_pid" ]; then
				printf 'STOP: free space below %s KiB; SIGTERM %s\n' "$minimum_kib" "$pid" >> "$LOG"
				kill -TERM "$pid"
				exit 0
			fi
			;;
	esac
	sleep "$interval" &
	sleeper=$!
	wait "$sleeper"
	sleeper=
done
