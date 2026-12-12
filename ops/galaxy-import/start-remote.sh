#!/bin/sh
set -eu
: "${EDDA_IMPORT_HOST:?Set EDDA_IMPORT_HOST}"
: "${RUN_ROOT:?Set RUN_ROOT to the remote run root}"
: "${PGPASS_PORT:?Set PGPASS_PORT}"
: "${PGPASS_DATABASE:?Set PGPASS_DATABASE}"
: "${PGPASS_USER:?Set PGPASS_USER}"
case "$RUN_ROOT" in /*) ;; *) echo "RUN_ROOT must be absolute" >&2; exit 1;; esac

# Match the first applicable .pgpass entry, including escaped colons and backslashes.
export PGPASS_MATCH_HOST="${PGPASS_HOST:-$EDDA_IMPORT_HOST}" PGPASS_PORT PGPASS_DATABASE PGPASS_USER
password=$(awk '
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
' "$HOME/.pgpass")
[ -n "$password" ] || { echo "No matching password in ~/.pgpass" >&2; exit 1; }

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
	. "$clone/ops/galaxy-import/common.sh"
	load_env
	[ "$RUN_ROOT" = "$run_root" ] || die "Remote RUN_ROOT does not match workstation RUN_ROOT"
	live_pid "$RUN_ROOT/run.pid" && die "An import is already running (PID $pid)"
	IFS= read -r PGPASSWORD
	export PGPASSWORD
	nohup "$clone/ops/galaxy-import/run-import.sh" </dev/null >> "$RUN_ROOT/launch.log" 2>&1 &
	printf "Launched importer PID %s. See %s/launch.log and run.log.\n" "$!" "$RUN_ROOT"
'
printf '%s\n' "$password" |
	ssh -T -o BatchMode=yes -- "$EDDA_IMPORT_HOST" "sh -c $(quote "$remote") sh $(quote "$RUN_ROOT") $(quote "${EDDA_IMPORT_CLONE:-}") $(quote "${EDDA_IMPORT_REMOTE_ENV:-}")"
