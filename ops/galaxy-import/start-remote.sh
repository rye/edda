#!/bin/sh
set -eu
: "${EDDA_IMPORT_HOST:?Set EDDA_IMPORT_HOST}"
: "${RUN_ROOT:?Set RUN_ROOT to the remote run root}"
: "${PGPASS_PORT:?Set PGPASS_PORT}"
: "${PGPASS_DATABASE:?Set PGPASS_DATABASE}"
: "${PGPASS_USER:?Set PGPASS_USER}"
case "$RUN_ROOT" in /*) ;; *) echo "RUN_ROOT must be absolute" >&2; exit 1;; esac

quote() {
	printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

# The remote shell expands these variables.
# shellcheck disable=SC2016
remote='
	set -eu
	umask 077
	run_root=$1
	clone=${2:-"$HOME/edda"}
	EDDA_IMPORT_ENV=${3:-"$HOME/.config/edda/galaxy-import.env"}
	export EDDA_IMPORT_ENV
	[ -d "$run_root" ] || { echo "Remote run root is missing" >&2; exit 1; }
	[ -r "$EDDA_IMPORT_ENV" ] || { echo "Remote import environment is missing" >&2; exit 1; }
	IFS= read -r PGPASSWORD && [ -n "$PGPASSWORD" ] ||
		{ echo "No matching password in workstation ~/.pgpass" >&2; exit 1; }
	export PGPASSWORD
	if [ -r "$run_root/bin/common.sh" ]; then
		. "$run_root/bin/common.sh"
	else
		. "$clone/ops/galaxy-import/common.sh"
	fi
	load_env
	[ "$RUN_ROOT" = "$run_root" ] || die "Remote RUN_ROOT does not match workstation RUN_ROOT"
	[ ! -d "$RUN_ROOT/.deploy-lock" ] || die "A deploy is in progress"
	live_pid "$RUN_ROOT/run.pid" run-import.sh && die "An import is already running (PID $pid)"
	if [ -n "${REQUIRE_IDLE_PID_FILE:-}" ] && live_pid "$REQUIRE_IDLE_PID_FILE" run-import.sh; then
		die "Prerequisite importer is still running (PID $pid)"
	fi
	runner=$BIN_DIR/run-import.sh
	[ -x "$runner" ] || runner=$clone/ops/galaxy-import/run-import.sh
	launch_log=$RUN_ROOT/launch.log
	touch "$launch_log"
	first_line=$(wc -l < "$launch_log")
	nohup "$runner" </dev/null >> "$launch_log" 2>&1 &
	launched=$!
	for attempt in 1 2 3 4 5; do
		if live_pid "$RUN_ROOT/run.pid" run-import.sh && [ "$pid" = "$launched" ]; then
			printf "Started importer PID %s. See %s/run.log.\n" "$pid" "$RUN_ROOT"
			exit 0
		fi
		if ! kill -0 "$launched" 2>/dev/null; then
			if wait "$launched"; then
				printf "Importer completed during startup. See %s/run.log.\n" "$RUN_ROOT"
				exit 0
			fi
			break
		fi
		sleep 1
	done
	tail -n "+$((first_line + 1))" "$launch_log" >&2
	die "Could not confirm importer startup. See $launch_log and $RUN_ROOT/run.log"
'
# Match the first applicable .pgpass entry, including escaped colons and backslashes.
export PGPASS_MATCH_HOST="${PGPASS_HOST:-$EDDA_IMPORT_HOST}" PGPASS_PORT PGPASS_DATABASE PGPASS_USER
awk '
	BEGIN {
		want[1] = ENVIRON["PGPASS_MATCH_HOST"]
		want[2] = ENVIRON["PGPASS_PORT"]
		want[3] = ENVIRON["PGPASS_DATABASE"]
		want[4] = ENVIRON["PGPASS_USER"]
	}
	/^#/ {next}
	{
		for (i in field) delete field[i]
		n = 1
		for (i = 1; i <= length($0); i++) {
			c = substr($0, i, 1)
			if (c == "\\" && i < length($0)) field[n] = field[n] substr($0, ++i, 1)
			else if (c == ":") n++
			else field[n] = field[n] c
		}
		if (n != 5) next
		for (i = 1; i <= 4; i++) if (field[i] != "*" && field[i] != want[i]) break
		if (i == 5) {print field[5]; exit}
	}
' "$HOME/.pgpass" |
	ssh -T -o BatchMode=yes -- "$EDDA_IMPORT_HOST" "sh -c $(quote "$remote") sh $(quote "$RUN_ROOT") $(quote "${EDDA_IMPORT_CLONE:-}") $(quote "${EDDA_IMPORT_REMOTE_ENV:-}")"
