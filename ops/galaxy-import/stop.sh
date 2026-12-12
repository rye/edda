#!/bin/sh
set -eu
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
if ! live_pid "$RUN_ROOT/run.pid"; then
	printf '%s\n' "No importer is running"
	exit 0
fi
target=$pid
kill -TERM "$target"
while kill -0 "$target" 2>/dev/null; do
	sleep 1
done
printf 'Importer PID %s stopped\n' "$target"
