#!/bin/sh
set -eu
umask 077
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
require_role import
load_database_env
: "${ARTIFACT_KEY:?Set ARTIFACT_KEY}"

# A run root belongs to one manifest/import.
if ! grep -q '"complete"[[:space:]]*:[[:space:]]*true' "$ROOT"/imports/"$ARTIFACT_KEY"-*.json 2>/dev/null; then
	say "import incomplete; skipping post-import"
	exit 1
fi

child=
trap 'if [ -n "$child" ]; then kill -TERM "$child" 2>/dev/null || :; wait "$child" || :; fi; exit 143' TERM INT HUP
"$BIN_DIR/edda-galaxy-migrate-online" >> "$RUN_ROOT/run.log" 2>&1 &
child=$!
rc=0
wait "$child" || rc=$?
say "migrate-online exit=$rc"
[ "$rc" -eq 0 ] || exit "$rc"

"$BIN_DIR/edda-galaxy-sync" --root "$ROOT" --database-volume "$DATA_VOLUME" \
	--disk-reserve-bytes "$DISK_RESERVE_BYTES" storage-report > "$RUN_ROOT/storage-report.json" 2>> "$RUN_ROOT/run.log" &
child=$!
wait "$child" || rc=$?
say "storage-report exit=$rc"
[ "$rc" -eq 0 ] || exit "$rc"
say "ALL DONE"
