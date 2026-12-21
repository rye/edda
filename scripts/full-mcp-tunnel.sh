#!/bin/sh
# Managed companion to the separate journal tunnel.
set -eu
umask 077
cd "$(dirname "$0")/.."
root=.eddington
profile=edd-full
if [ ! -e "$root" ] && [ -d .edda ]; then
	echo 'warning: .edda/ is deprecated, use .eddington/' >&2
	root=.edda
	profile=edda-full
fi
bin="$PWD/$root/bin/full-mcp"
state="$PWD/$root/cloud-tunnel"
client="$PWD/$root/bin/tunnel-client"

case "${1:-}" in
	stdio|mcp-preflight)
		mode=mcp
		if [ "$1" = mcp-preflight ]; then mode=mcp-preflight; fi
		if [ ! -x "$bin/eddington" ]; then
			echo "Install the Eddington build in $root/bin/full-mcp (see docs/PRIVATE-MCP-TUNNEL.md)." >&2
			exit 1
		fi
		exec "$bin/eddington" --workspace "$PWD" --bin-dir "$bin" \
			"$mode" -- --token-file "$root/reader.token"
		;;
	doctor|connect) ;;
	*) echo 'Usage: sh scripts/full-mcp-tunnel.sh {stdio|mcp-preflight|doctor|connect}' >&2; exit 2 ;;
esac

if [ -f "$state/rotate-required.sha256" ] || [ ! -s "$state/runtime.key" ]; then
	echo 'Runtime key missing or revoked. Run python3 scripts/configure-cloud-tunnel.py locally.' >&2
	exit 1
fi
if [ ! -s "$state/full.id" ]; then
	echo 'Offline. Save the separate tunnel ID in the selected cloud-tunnel/full.id first.' >&2
	exit 1
fi
id=$(cat "$state/full.id")
if ! printf '%s' "$id" | LC_ALL=C grep -Eq '^tunnel_([a-z0-9]{4}_)?[a-z0-9]{32}$' ||
	[ "$(printf '%s' "$id" | wc -l)" -ne 0 ]; then
	echo 'Expected one tunnel ID.' >&2
	exit 1
fi
for events in "$state/profiles/edd-events.yaml" "$state/profiles/edda-events.yaml"; do
	if [ -f "$events" ] && grep -Fq -- "$id" "$events"; then
		echo 'Refusing to share the journal tunnel. Choose a separate tunnel ID.' >&2
		exit 1
	fi
done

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
exec "$client" runtimes connect --alias "$profile" --tunnel-id "$id" \
	--profile "$profile" --profile-dir "$state/profiles" \
	--runtime-api-key "file:$state/runtime.key" --mcp-command "$command"
