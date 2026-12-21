#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
state=.eddington
profile=edd-events
if [ ! -e "$state" ] && [ -d .edda ]; then
	echo 'warning: .edda/ is deprecated, use .eddington/' >&2
	state=.edda
	profile=edda-events
fi
if [ -f "$state"/cloud-tunnel/rotate-required.sha256 ]; then
    echo 'The previous runtime key was revoked. Save a new key with scripts/configure-cloud-tunnel.py first.' >&2
    exit 1
fi
if [ ! -s "$state"/cloud-tunnel/runtime.key ]; then
    echo 'First run: python3 scripts/configure-cloud-tunnel.py' >&2
    exit 1
fi
exec "$state"/bin/tunnel-client run --profile "$profile" --profile-dir "$state"/cloud-tunnel/profiles \
    --health.url-file "$state"/cloud-tunnel/health.url --pid.file "$state"/cloud-tunnel/runtime.pid \
    --log.file "$state"/cloud-tunnel/tunnel.log
