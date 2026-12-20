#!/bin/sh
set -eu
if [ "${EDDINGTON_IMPORT_HOST+set}" != set ]; then
	if [ "${EDD_IMPORT_HOST+set}" = set ]; then
		EDDINGTON_IMPORT_HOST=$EDD_IMPORT_HOST
	elif [ "${EDDA_IMPORT_HOST+set}" = set ]; then
		echo "EDDA_IMPORT_HOST is deprecated, use EDDINGTON_IMPORT_HOST" >&2
		EDDINGTON_IMPORT_HOST=$EDDA_IMPORT_HOST
	fi
fi
if [ "${EDDINGTON_IMPORT_CLONE+set}" != set ]; then
	if [ "${EDD_IMPORT_CLONE+set}" = set ]; then
		EDDINGTON_IMPORT_CLONE=$EDD_IMPORT_CLONE
	elif [ "${EDDA_IMPORT_CLONE+set}" = set ]; then
		echo "EDDA_IMPORT_CLONE is deprecated, use EDDINGTON_IMPORT_CLONE" >&2
		EDDINGTON_IMPORT_CLONE=$EDDA_IMPORT_CLONE
	fi
fi
if [ "${EDDINGTON_IMPORT_REMOTE_ENV+set}" != set ]; then
	if [ "${EDD_IMPORT_REMOTE_ENV+set}" = set ]; then
		EDDINGTON_IMPORT_REMOTE_ENV=$EDD_IMPORT_REMOTE_ENV
	elif [ "${EDDA_IMPORT_REMOTE_ENV+set}" = set ]; then
		echo "EDDA_IMPORT_REMOTE_ENV is deprecated, use EDDINGTON_IMPORT_REMOTE_ENV" >&2
		EDDINGTON_IMPORT_REMOTE_ENV=$EDDA_IMPORT_REMOTE_ENV
	fi
fi
: "${EDDINGTON_IMPORT_HOST:?Set EDDINGTON_IMPORT_HOST}"
: "${RUN_ROOT:?Set RUN_ROOT to the remote run root}"
: "${PGPASS_PORT:?Set PGPASS_PORT}"
: "${PGPASS_DATABASE:?Set PGPASS_DATABASE}"
: "${PGPASS_USER:?Set PGPASS_USER}"
runner_name=run-import.sh
case "${1:-}" in
	--maintain) runner_name=run-maintain.sh;;
	'') ;;
	*) echo "Usage: start-remote.sh [--maintain]" >&2; exit 1;;
esac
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
	runner_name=$4
	runner_identity=$runner_name
	identity_match=
	if [ "$runner_name" = run-maintain.sh ]; then
		runner_identity="$runner_name $run_root"
		identity_match=suffix
	fi
	clone=$2
	if [ -z "$clone" ]; then
		clone=$HOME/eddington
		if [ ! -e "$clone" ] && [ -d "$HOME/edda" ]; then
			echo "$HOME/edda is deprecated, use $clone" >&2
			clone=$HOME/edda
		fi
	fi
	EDDINGTON_IMPORT_ENV=$3
	if [ -z "$EDDINGTON_IMPORT_ENV" ]; then
		EDDINGTON_IMPORT_ENV=$HOME/.config/eddington/galaxy-import.env
		if [ ! -e "$EDDINGTON_IMPORT_ENV" ] && [ -e "$HOME/.config/edda/galaxy-import.env" ]; then
			echo "$HOME/.config/edda/galaxy-import.env is deprecated, use $EDDINGTON_IMPORT_ENV" >&2
			EDDINGTON_IMPORT_ENV=$HOME/.config/edda/galaxy-import.env
		fi
	fi
	# Scripts deployed before the rename read only the old variable.
	EDDA_IMPORT_ENV=$EDDINGTON_IMPORT_ENV
	export EDDINGTON_IMPORT_ENV EDDA_IMPORT_ENV
	[ -d "$run_root" ] || { echo "Remote run root is missing" >&2; exit 1; }
	[ -r "$EDDINGTON_IMPORT_ENV" ] || { echo "Remote import environment is missing" >&2; exit 1; }
	IFS= read -r PGPASSWORD && [ -n "$PGPASSWORD" ] ||
		{ echo "No matching password in workstation ~/.pgpass" >&2; exit 1; }
	export PGPASSWORD
	if [ -r "$run_root/bin/common.sh" ]; then
		. "$run_root/bin/common.sh"
	else
		. "$clone/ops/galaxy-import/common.sh"
	fi
	load_env
	if [ "$runner_name" = run-maintain.sh ]; then
		require_role maintain
	else
		require_role import
	fi
	[ "$RUN_ROOT" = "$run_root" ] || die "Remote RUN_ROOT does not match workstation RUN_ROOT"
	[ ! -d "$RUN_ROOT/.deploy-lock" ] || die "A deploy is in progress"
	live_pid "$RUN_ROOT/run.pid" "$runner_identity" "$identity_match" && die "Runner is already running (PID $pid)"
	if [ -n "${REQUIRE_IDLE_PID_FILE:-}" ] && live_pid "$REQUIRE_IDLE_PID_FILE" run-import.sh; then
		die "Prerequisite importer is still running (PID $pid)"
	fi
	runner=$BIN_DIR/$runner_name
	[ -x "$runner" ] || runner=$clone/ops/galaxy-import/$runner_name
	launch_log=$RUN_ROOT/launch.log
	touch "$launch_log"
	first_line=$(wc -l < "$launch_log")
	set --
	if [ "$runner_name" = run-maintain.sh ]; then
		set -- "$RUN_ROOT"
	fi
	nohup "$runner" "$@" </dev/null >> "$launch_log" 2>&1 &
	launched=$!
	attempt=0
	while [ "$attempt" -lt 30 ]; do
		attempt=$((attempt + 1))
		if live_pid "$RUN_ROOT/run.pid" "$runner_identity" "$identity_match" && [ "$pid" = "$launched" ]; then
			if [ "$runner_name" = run-maintain.sh ]; then
				# A restored fallback can still hold the former executable.
				if ! live_pid "$RUN_ROOT/import.pid" "eddington galaxy --root $ROOT" &&
					! live_pid "$RUN_ROOT/import.pid" "edd-galaxy-sync --root $ROOT" &&
					! live_pid "$RUN_ROOT/import.pid" "edda-galaxy-sync --root $ROOT"; then
					sleep 1
					continue
				fi
				sleep 1
				kill -0 "$launched" 2>/dev/null || break
			fi
			printf "Started runner PID %s. See %s/run.log.\n" "$launched" "$RUN_ROOT"
			exit 0
		fi
		if ! kill -0 "$launched" 2>/dev/null; then
			if wait "$launched" && [ "$runner_name" = run-import.sh ]; then
				printf "Runner completed during startup. See %s/run.log.\n" "$RUN_ROOT"
				exit 0
			fi
			break
		fi
		sleep 1
	done
	tail -n "+$((first_line + 1))" "$launch_log" >&2
	if [ "$runner_name" = run-maintain.sh ]; then
		die "Could not confirm maintenance startup. See $launch_log and $RUN_ROOT/run.log"
	fi
	die "Could not confirm importer startup. See $launch_log and $RUN_ROOT/run.log"
'
# Match the first applicable .pgpass entry, including escaped colons and backslashes.
export PGPASS_MATCH_HOST="${PGPASS_HOST:-$EDDINGTON_IMPORT_HOST}" PGPASS_PORT PGPASS_DATABASE PGPASS_USER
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
	ssh -T -o BatchMode=yes -- "$EDDINGTON_IMPORT_HOST" "sh -c $(quote "$remote") sh $(quote "$RUN_ROOT") $(quote "${EDDINGTON_IMPORT_CLONE:-}") $(quote "${EDDINGTON_IMPORT_REMOTE_ENV:-}") $(quote "$runner_name")"
