#!/bin/sh
# Managed companion to the separate journal tunnel.
set -eu
umask 077
cd "$(dirname "$0")/.."
bin="$PWD/.edda/bin/full-mcp"
state="$PWD/.edda/cloud-tunnel"
client="$PWD/.edda/bin/tunnel-client"

case "${1:-}" in
	stdio|mcp-preflight)
		mode=mcp
		if [ "$1" = mcp-preflight ]; then mode=mcp-preflight; fi
		exec "$bin/edda-launch" --workspace "$PWD" --bin-dir "$bin" \
			"$mode" -- --token-file .edda/reader.token
		;;
	doctor|connect) ;;
	*) echo 'Usage: sh scripts/full-mcp-tunnel.sh {stdio|mcp-preflight|doctor|connect}' >&2; exit 2 ;;
esac

if [ -f "$state/rotate-required.sha256" ] || [ ! -s "$state/runtime.key" ]; then
	echo 'Runtime key missing or revoked. Run python3 scripts/configure-cloud-tunnel.py locally.' >&2
	exit 1
fi
if [ ! -s "$state/full.id" ]; then
	echo 'Offline. Save the separate tunnel ID in .edda/cloud-tunnel/full.id first.' >&2
	exit 1
fi
id=$(cat "$state/full.id")
if ! printf '%s' "$id" | LC_ALL=C grep -Eq '^tunnel_([a-z0-9]{4}_)?[a-z0-9]{32}$' ||
	[ "$(printf '%s' "$id" | wc -l)" -ne 0 ]; then
	echo 'Expected one tunnel ID.' >&2
	exit 1
fi
events="$state/profiles/edda-events.yaml"
if [ -f "$events" ] && grep -Fq -- "$id" "$events"; then
	echo 'Refusing to share the journal tunnel. Choose a separate tunnel ID.' >&2
	exit 1
fi

# The managed runtime can launch the child outside this checkout.
case "$PWD" in
	*[!a-zA-Z0-9_./-]*) echo 'Use a simple checkout path for the tunnel command.' >&2; exit 1 ;;
esac
command="/bin/sh $PWD/scripts/full-mcp-tunnel.sh stdio"
export MCP_STDIO_SEND_INITIALIZED_NOTIFICATION=true
export LOG_HTTP_RAW_UNSAFE=false TRACING_ENABLED=false
if [ "$1" = doctor ]; then
	exec "$client" doctor --control-plane.tunnel-id "$id" \
		--control-plane.api-key "file:$state/runtime.key" \
		--mcp.command "command=$command,channel=main" --health.listen-addr 127.0.0.1:0
fi
exec "$client" runtimes connect --alias edda-full --tunnel-id "$id" \
	--profile edda-full --profile-dir "$state/profiles" \
	--runtime-api-key "file:$state/runtime.key" --mcp-command "$command"
