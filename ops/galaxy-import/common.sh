# shellcheck shell=sh
# Sourced by scripts that use different subsets of these variables.
# shellcheck disable=SC2034
# Shared setup for the database-host scripts.

die() {
	printf '%s\n' "$*" >&2
	exit 1
}

load_env() {
	[ "$(id -u)" -ne 0 ] || die "Refusing to run as root"
	unset EDDINGTON_ROLE EDD_ROLE EDDA_ROLE
	if [ "${EDDINGTON_IMPORT_ENV+set}" != set ]; then
		if [ "${EDD_IMPORT_ENV+set}" = set ]; then
			EDDINGTON_IMPORT_ENV=$EDD_IMPORT_ENV
		elif [ "${EDDA_IMPORT_ENV+set}" = set ]; then
			echo "EDDA_IMPORT_ENV is deprecated, use EDDINGTON_IMPORT_ENV" >&2
			EDDINGTON_IMPORT_ENV=$EDDA_IMPORT_ENV
		fi
	fi
	if [ -z "${EDDINGTON_IMPORT_ENV:-}" ]; then
		EDDINGTON_IMPORT_ENV=$HOME/.config/eddington/galaxy-import.env
		if [ ! -e "$EDDINGTON_IMPORT_ENV" ] && [ -e "$HOME/.config/edda/galaxy-import.env" ]; then
			echo "$HOME/.config/edda/galaxy-import.env is deprecated, use $EDDINGTON_IMPORT_ENV" >&2
			EDDINGTON_IMPORT_ENV=$HOME/.config/edda/galaxy-import.env
		fi
	fi
	case "$EDDINGTON_IMPORT_ENV" in /*) ;; *) die "EDDINGTON_IMPORT_ENV must be absolute";; esac
	[ -r "$EDDINGTON_IMPORT_ENV" ] || die "Cannot read $EDDINGTON_IMPORT_ENV"
	# shellcheck source=/dev/null
	. "$EDDINGTON_IMPORT_ENV"
	if [ "${EDDINGTON_ROLE+set}" != set ]; then
		if [ "${EDD_ROLE+set}" = set ]; then
			EDDINGTON_ROLE=$EDD_ROLE
		elif [ "${EDDA_ROLE+set}" = set ]; then
			echo "EDDA_ROLE is deprecated, use EDDINGTON_ROLE" >&2
			EDDINGTON_ROLE=$EDDA_ROLE
		fi
	fi
	: "${RUN_ROOT:?Set RUN_ROOT in the import environment}"
	case "$RUN_ROOT" in /*) ;; *) die "RUN_ROOT must be absolute";; esac
	BIN_DIR=${BIN_DIR:-"$RUN_ROOT/bin"}
	ROOT=$RUN_ROOT/root
	MANIFEST=$RUN_ROOT/baseline-manifest.json
}

require_role() {
	[ "${EDDINGTON_ROLE:-}" = "$1" ] || die "Set EDDINGTON_ROLE=$1 in $EDDINGTON_IMPORT_ENV"
}

# Return 1 below the floor and 2 if free space cannot be measured.
disk_floor() {
	available=$(df -Pk "$1" | awk 'NR==2 {print $4}')
	case "$available" in ''|*[!0-9]*) return 2;; esac
	minimum_kib=$(awk -v bytes="$DISK_RESERVE_BYTES" 'BEGIN {n=bytes/1024; printf "%.0f\n", int(n)+(n>int(n))}')
	[ "$available" -ge "$minimum_kib" ]
}

load_database_env() {
	: "${DATABASE_URL:?Set DATABASE_URL in the import environment}"
	: "${DATA_VOLUME:?Set DATA_VOLUME in the import environment}"
	require_uint "${DISK_RESERVE_BYTES:-}" DISK_RESERVE_BYTES
	export DATABASE_URL
}

require_uint() {
	case "$1" in ''|*[!0-9]*) die "$2 must be an unsigned integer";; esac
}

say() {
	printf '%s %s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')" "$*" >> "$RUN_ROOT/run.log"
}

live_pid() {
	[ -f "$1" ] && IFS= read -r pid < "$1" || return 1
	case "$pid" in ''|0*|1|*[!0-9]*) return 1;; esac
	pid_matches "$pid" "$2" "${3:-}"
}

pid_matches() {
	command_line=$(ps -ww -p "$1" -o command= 2>/dev/null) || return 1
	if [ "${3:-}" = suffix ]; then
		case "$command_line" in
			*"/$2"|*" $2"|"$2") return 0;;
			*) return 1;;
		esac
	fi
	case "$command_line" in
		*" $2"|*"/$2"|*" $2 "*|*"/$2 "*|"$2"|"$2 "*) return 0;;
		*) return 1;;
	esac
}

# The runner puts its absolute run root last in its process arguments.
maintain_live_pid() {
	live_pid "$RUN_ROOT/run.pid" "run-maintain.sh $RUN_ROOT" suffix
}
