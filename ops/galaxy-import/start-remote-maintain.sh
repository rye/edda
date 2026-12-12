#!/bin/sh
set -eu
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
: "${EDDA_IMPORT_REMOTE_ENV:?Set EDDA_IMPORT_REMOTE_ENV to the absolute maintenance environment path on the database host}"
exec "$SCRIPT_DIR/start-remote.sh" --maintain
