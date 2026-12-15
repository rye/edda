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
	if [ -z "$allow_running" ] && maintain_live_pid; then
		die "Maintenance PID $pid is running. Run $BIN_DIR/stop-maintain.sh or, for launchd, sudo launchctl bootout system/org.example.edda.galaxy-maintain before deploying."
	fi
	if [ -z "$allow_running" ] && live_pid "$RUN_ROOT/run.pid" run-import.sh; then
		die "Importer PID $pid is running. Run $BIN_DIR/stop.sh before deploying."
	fi
}

cd "$SCRIPT_DIR/../.."
mkdir -p "$RUN_ROOT"
lock=
target_lock=
clone_lock=
transition=
fallback=
stage=
build_root=
checkout=
cleanup() {
	if [ -n "$fallback" ] && [ ! -e "$BIN_DIR" ] && [ -d "$fallback" ]; then
		mv "$fallback" "$BIN_DIR" || :
	fi
	if [ -n "$checkout" ]; then
		git worktree remove --force "$checkout" || :
	fi
	[ -z "$build_root" ] || rm -rf "$build_root"
	[ -z "$stage" ] || rm -rf "$stage"
	[ -z "$transition" ] || rmdir "$transition"
	[ -z "$target_lock" ] || rmdir "$target_lock"
	[ -z "$clone_lock" ] || rmdir "$clone_lock"
	[ -z "$lock" ] || rmdir "$lock"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

mkdir "$RUN_ROOT/.bin-transition" 2>/dev/null || die "An importer start or deploy is in progress"
transition=$RUN_ROOT/.bin-transition
mkdir "$RUN_ROOT/.deploy-lock" 2>/dev/null || die "Another deploy holds $RUN_ROOT/.deploy-lock. If stale, remove that directory."
lock=$RUN_ROOT/.deploy-lock
refuse_running
rmdir "$transition"
transition=
git_common_dir=$(git rev-parse --git-common-dir)
clone_lock_path=$git_common_dir/galaxy-deploy.lock
mkdir "$clone_lock_path" 2>/dev/null ||
	die "Another deploy holds $clone_lock_path. If stale, remove that directory."
clone_lock=$clone_lock_path
mkdir -p "$CARGO_TARGET_DIR"
mkdir "$CARGO_TARGET_DIR/.galaxy-deploy-lock" 2>/dev/null || die "Another deploy holds $CARGO_TARGET_DIR/.galaxy-deploy-lock. If stale, remove that directory."
target_lock=$CARGO_TARGET_DIR/.galaxy-deploy-lock
status=$(git status --porcelain)
[ -z "$status" ] || die "Refusing to deploy from a dirty tree"

if [ -n "$ref" ]; then
	git fetch origin "$ref"
	target=FETCH_HEAD
else
	git fetch origin
	target=origin/main
fi
git merge-base --is-ancestor HEAD "$target" || die "Refusing a non-fast-forward deploy"
commit=$(git rev-parse --verify "$target^{commit}")
case "$commit" in ''|*[!0-9a-f]*) die "Invalid target commit";; esac
fallback_path=
if [ -e "$BIN_DIR" ]; then
	old=unknown
	if [ -f "$BIN_DIR/DEPLOYED" ]; then
		old_commit=$(cat "$BIN_DIR/DEPLOYED")
		case "$old_commit" in
			''|*[!0-9a-f]*) die "Invalid commit in bin/DEPLOYED";;
		esac
		if [ "$old_commit" = "$commit" ] && [ -x "$BIN_DIR/edda-galaxy-sync" ] &&
			[ -x "$BIN_DIR/edda-galaxy-migrate-online" ] && [ -x "$BIN_DIR/run-import.sh" ] &&
			[ -x "$BIN_DIR/run-maintain.sh" ] && [ -x "$BIN_DIR/stop-maintain.sh" ]; then
			git merge --ff-only "$commit"
			printf 'Already deployed %s\n' "$commit"
			exit 0
		fi
		old=$(printf '%.12s' "$old_commit")
	fi
	fallback_path=$RUN_ROOT/bin-$old
	[ ! -e "$fallback_path" ] || die "Fallback already exists: $fallback_path"
fi
target_fallback=$RUN_ROOT/bin-$(printf '%.12s' "$commit")
[ ! -e "$target_fallback" ] || die "Target already exists as a fallback: $target_fallback. Move it outside the fallback names before deploying."

build_root=$(mktemp -d "$CARGO_TARGET_DIR/.deploy-source.XXXXXX")
git worktree add --detach "$build_root/source" "$commit"
checkout=$build_root/source
(
	cd "$checkout"
	if command -v taskpolicy >/dev/null 2>&1; then
		set -- nice -n 10 taskpolicy -c utility cargo
	else
		set -- cargo
	fi
	"$@" build --locked --release -p edda-galaxy-sync --bin edda-galaxy-sync
	"$@" build --locked --release -p edda-galaxy-store --bin edda-galaxy-store
	"$@" build --locked --release -p edda-galaxy --example migrate-online
)
stage=$(mktemp -d "$RUN_ROOT/.deploy-stage.XXXXXX")
install -m 755 "$CARGO_TARGET_DIR/release/edda-galaxy-sync" "$stage/edda-galaxy-sync"
install -m 755 "$CARGO_TARGET_DIR/release/edda-galaxy-store" "$stage/edda-galaxy-store"
install -m 755 "$CARGO_TARGET_DIR/release/examples/migrate-online" "$stage/edda-galaxy-migrate-online"
for script in run-import.sh watchdog.sh post-import.sh stop.sh run-maintain.sh stop-maintain.sh; do
	install -m 755 "$checkout/ops/galaxy-import/$script" "$stage/$script"
done
install -m 644 "$checkout/ops/galaxy-import/common.sh" "$stage/common.sh"
printf '%s\n' "$commit" > "$stage/DEPLOYED"

refuse_running
status=$(git status --porcelain)
[ -z "$status" ] || die "Refusing to deploy from a dirty tree"
git merge --ff-only "$commit"
if [ -n "$fallback_path" ]; then
	fallback=$fallback_path
	mv "$BIN_DIR" "$fallback"
	touch "$fallback"
fi
mv "$stage" "$BIN_DIR"
stage=

# Remove the fallback directory named $1 unless a running process uses it. macOS
# denies file access to a process when the path of its executable does not
# resolve. ps shows the path from before bin/ was renamed, so $open_files has the
# current paths of all files that processes have open or mapped. Compare paths
# and not inodes: a binary that was put back for a running process is another
# file. This script holds bin/DEPLOYED open, so a list without it is unusable.
remove_fallback() {
	case "$open_files" in
		*"
n$open_root/$1/"*|*"
n$open_root/$1
"*)
			printf 'Keeping fallback %s: a running process uses it\n' "$RUN_ROOT/$1"
			;;
		*"
n$open_root/bin/DEPLOYED
"*)
			printf 'Removing fallback %s\n' "$RUN_ROOT/$1"
			rm -rf "./$1"
			;;
		*)
			printf 'Keeping fallback %s: cannot check for running processes with lsof\n' "$RUN_ROOT/$1"
			;;
	esac
}

# Sort safe, generated directory names by when they were made fallbacks.
(
	cd "$RUN_ROOT"
	exec 9< bin/DEPLOYED
	open_root=$(pwd -P)
	# The last line keeps the newline that ends each path. A failed lsof can have
	# printed a part of the list.
	open_files=$(lsof -nP -Fn 2>/dev/null && echo end) || open_files=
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
			remove_fallback "${fallback##*/}"
		else
			keep=$((keep - 1))
		fi
	fi
	if [ "$#" -gt 0 ]; then
		# Only the generated directory names validated above are passed to ls.
		# shellcheck disable=SC2012
		ls -dt "$@" | awk -v keep="$keep" 'NR > keep' |
			while IFS= read -r entry; do
				remove_fallback "$entry"
			done
	fi
)
printf 'Deployed %s into %s\n' "$commit" "$BIN_DIR"
printf 'Stop with %s/stop.sh\nStart with %s/run-import.sh\n' "$BIN_DIR" "$BIN_DIR"
printf 'Maintenance stop: %s/stop-maintain.sh\nMaintenance start: %s/run-maintain.sh\n' "$BIN_DIR" "$BIN_DIR"
# Show a command for the operator to run with the server's PGDATA.
# shellcheck disable=SC2016
printf '%s\n' 'For a planned PostgreSQL restart, run:' \
	'  pg_ctl -D "$PGDATA" stop' \
	'  mkdir -p "$PGDATA/log"' \
	'  LC_ALL=en_US.UTF-8 pg_ctl -D "$PGDATA" -l "$PGDATA/log/startup.log" start'
