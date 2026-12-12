#!/bin/sh
set -eu
umask 077
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
# shellcheck source=ops/galaxy-import/common.sh
. "$SCRIPT_DIR/common.sh"
load_env
: "${CARGO_HOME:?Set CARGO_HOME}" "${CARGO_TARGET_DIR:?Set CARGO_TARGET_DIR}"
for path in "$CARGO_HOME" "$CARGO_TARGET_DIR"; do
	case "$path" in /*) ;; *) die "Cargo paths must be absolute";; esac
done
export CARGO_HOME CARGO_TARGET_DIR
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
keep=${KEEP_FALLBACKS:-1}
require_uint "$keep" KEEP_FALLBACKS
keep=$(printf '%s\n' "$keep" | sed 's/^0*//')
keep=${keep:-0}
[ "$BIN_DIR" = "$RUN_ROOT/bin" ] || die "Deploy requires BIN_DIR to be RUN_ROOT/bin"

allow_running=
ref=
for arg do
	case "$arg" in
		--allow-running) allow_running=1;;
		-*) die "Usage: deploy.sh [--allow-running] [ref]";;
		*) [ -z "$ref" ] || die "Specify at most one ref"; ref=$arg;;
	esac
done

refuse_running() {
	if [ -z "$allow_running" ] && live_pid "$RUN_ROOT/run.pid"; then
		die "Importer PID $pid is running. Run $SCRIPT_DIR/stop.sh before deploying."
	fi
}

cd "$SCRIPT_DIR/../.."
status=$(git status --porcelain)
[ -z "$status" ] || die "Refusing to deploy from a dirty tree"
refuse_running
mkdir -p "$RUN_ROOT"
lock=$RUN_ROOT/.deploy-lock
mkdir "$lock" 2>/dev/null || die "Another deploy is in progress"
transition=
fallback=
stage=
cleanup() {
	if [ -n "$fallback" ] && [ ! -e "$BIN_DIR" ] && [ -d "$fallback" ]; then
		mv "$fallback" "$BIN_DIR"
	fi
	[ -z "$stage" ] || rm -rf "$stage"
	[ -z "$transition" ] || rmdir "$transition"
	rmdir "$lock"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [ -n "$ref" ]; then
	git fetch origin "$ref"
	target=FETCH_HEAD
else
	git fetch origin
	target=origin/main
fi
git merge-base --is-ancestor HEAD "$target" || die "Refusing a non-fast-forward deploy"
git merge --ff-only "$target"
commit=$(git rev-parse HEAD)
if [ -f "$BIN_DIR/DEPLOYED" ] && [ "$(cat "$BIN_DIR/DEPLOYED")" = "$commit" ] &&
	[ -x "$BIN_DIR/edda-galaxy-sync" ] && [ -x "$BIN_DIR/edda-galaxy-migrate-online" ]; then
	printf 'Already deployed %s\n' "$commit"
	exit 0
fi

cargo build --locked --release -p edda-galaxy-sync --bin edda-galaxy-sync
cargo build --locked --release -p edda-galaxy --example migrate-online
stage=$(mktemp -d "$RUN_ROOT/.deploy-stage.XXXXXX")
install -m 755 "$CARGO_TARGET_DIR/release/edda-galaxy-sync" "$stage/edda-galaxy-sync"
install -m 755 "$CARGO_TARGET_DIR/release/examples/migrate-online" "$stage/edda-galaxy-migrate-online"
printf '%s\n' "$commit" > "$stage/DEPLOYED"

mkdir "$RUN_ROOT/.bin-transition" 2>/dev/null || die "An importer start is in progress"
transition=$RUN_ROOT/.bin-transition
refuse_running
if [ -e "$BIN_DIR" ]; then
	old=unknown
	if [ -f "$BIN_DIR/DEPLOYED" ]; then
		old_commit=$(cat "$BIN_DIR/DEPLOYED")
		case "$old_commit" in
			''|*[!0-9a-f]*) die "Invalid commit in bin/DEPLOYED";;
		esac
		old=$(printf '%.12s' "$old_commit")
	fi
	fallback_path=$RUN_ROOT/bin-$old
	[ ! -e "$fallback_path" ] || die "Fallback already exists: $fallback_path"
	fallback=$fallback_path
	mv "$BIN_DIR" "$fallback"
	touch "$fallback"
fi
mv "$stage" "$BIN_DIR"
stage=
rmdir "$transition"
transition=

# Sort safe, generated directory names by when they were made fallbacks.
(
	cd "$RUN_ROOT"
	set --
	for entry in bin-*; do
		[ -d "$entry" ] && [ ! -L "$entry" ] || continue
		case "${entry#bin-}" in
			unknown) ;;
			''|*[!0-9a-f]*) continue;;
			*) [ "${#entry}" -eq 16 ] || continue;;
		esac
		[ "$RUN_ROOT/$entry" = "$fallback" ] || set -- "$@" "$entry"
	done
	if [ -n "$fallback" ]; then
		if [ "$keep" -eq 0 ]; then
			rm -rf "$fallback"
		else
			keep=$((keep - 1))
		fi
	fi
	if [ "$#" -gt 0 ]; then
		# Only the generated directory names validated above are passed to ls.
		# shellcheck disable=SC2012
		ls -dt "$@" | awk -v keep="$keep" 'NR > keep' |
			while IFS= read -r entry; do rm -rf "./$entry"; done
	fi
)
printf 'Deployed %s into %s\n' "$commit" "$BIN_DIR"
printf '%s\n' 'From the clone, stop with ops/galaxy-import/stop.sh' \
	'Start with ops/galaxy-import/run-import.sh'
# Show a command for the operator to run with the server's PGDATA.
# shellcheck disable=SC2016
printf '%s\n' 'For a planned PostgreSQL restart, run:' \
	'  pg_ctl -D "$PGDATA" stop' \
	'  LC_ALL=en_US.UTF-8 pg_ctl -D "$PGDATA" start'
