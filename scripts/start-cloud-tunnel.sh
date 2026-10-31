#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
if [ -f .edda/cloud-tunnel/rotate-required.sha256 ]; then
    echo 'The previous runtime key was revoked. Save a new key with scripts/configure-cloud-tunnel.py first.' >&2
    exit 1
fi
if [ ! -s .edda/cloud-tunnel/runtime.key ]; then
    echo 'First run: python3 scripts/configure-cloud-tunnel.py' >&2
    exit 1
fi
exec .edda/bin/tunnel-client run --profile edda-events --profile-dir .edda/cloud-tunnel/profiles \
    --health.url-file .edda/cloud-tunnel/health.url --pid.file .edda/cloud-tunnel/runtime.pid \
    --log.file .edda/cloud-tunnel/tunnel.log
