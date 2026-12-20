#!/bin/sh
set -eu
if [ "${EDDINGTON_IMPORT_REMOTE_ENV+set}" != set ]; then
	if [ "${EDD_IMPORT_REMOTE_ENV+set}" = set ]; then
		EDDINGTON_IMPORT_REMOTE_ENV=$EDD_IMPORT_REMOTE_ENV
	elif [ "${EDDA_IMPORT_REMOTE_ENV+set}" = set ]; then
		echo "EDDA_IMPORT_REMOTE_ENV is deprecated, use EDDINGTON_IMPORT_REMOTE_ENV" >&2
		EDDINGTON_IMPORT_REMOTE_ENV=$EDDA_IMPORT_REMOTE_ENV
	fi
fi
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
: "${EDDINGTON_IMPORT_REMOTE_ENV:?Set EDDINGTON_IMPORT_REMOTE_ENV to the absolute maintenance environment path on the database host}"
exec "$SCRIPT_DIR/start-remote.sh" --maintain
