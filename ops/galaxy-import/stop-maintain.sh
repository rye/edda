#!/bin/sh
set -eu
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
require_role maintain
printf '%s\n' 'For a launchd-managed job, stop with sudo launchctl bootout system/org.example.eddington.galaxy-maintain'
if ! maintain_live_pid; then
	printf '%s\n' "No maintenance runner is running"
	exit 0
fi
target=$pid
kill -TERM "$target"
while pid_matches "$target" "run-maintain.sh $RUN_ROOT" suffix; do
	sleep 1
done
printf 'Maintenance PID %s stopped\n' "$target"
