# Private access to the configured stdio server

Use a second [Secure MCP Tunnel](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels)
for the [normal MCP server](MCP-BRIDGE.md). The managed client starts the
same stdio command used by the local catalog check. It polls outbound over
HTTPS. Only its health UI listens on loopback. Leave the journal tunnel and its
subscriptions on their own tunnel ID.

The [Mac role](NAMED-ROLES.md#mac-companion-with-private-tunnels) can run this
tunnel as its `full-mcp` component, next to the API, the UI and the journal
tunnel, with one foreground command. Use that, or the managed runtime below,
but never both on the same tunnel ID. The setup steps and checks below apply
to either way of running it.

## Prepare the Mac

For an existing installation with only `.edda/`, substitute `.edda/` for
`.eddington/` and `edda-full` for `edd-full` throughout. The script warns and
uses the existing directory and runtime name. Rebuild and install the new
executable there before reconnecting. Keep the existing tunnel ID, reader token
and runtime key. Skip the ID and credential setup steps. Creating an empty
`.eddington/` disables the legacy directory fallback.

1. In [Platform Tunnels](https://platform.openai.com/settings/organization/tunnels),
   create a dedicated tunnel in the intended organization and associate only
   the authorized private workspace. The creator needs Tunnels Read and Manage.
   The runtime principal and the person selecting the tunnel need Read and Use.
   Anyone authorized to call this server can query one commander's private data.
   Keep the connector private to that reader. Do not publish it.
2. Install the official macOS tunnel client at `.eddington/bin/tunnel-client`
   (commands below use v0.0.18). Use a checkout path containing only letters,
   digits, slashes, dots, underscores and hyphens. From the checkout root,
   install the executable and save the **new tunnel ID** in the ignored state
   directory. Substitute the ID below. Never use the journal tunnel's ID.

   ```sh
   cargo build --locked --target-dir target/clients -p eddington --no-default-features --features clients
   mkdir -p .eddington/bin/full-mcp .eddington/cloud-tunnel
   chmod 700 .eddington/cloud-tunnel
   cp target/clients/debug/eddington .eddington/bin/full-mcp/
   printf '%s\n' 'tunnel_REPLACE_ME' > .eddington/cloud-tunnel/full.id
   ```

3. Reuse the file reference to the existing authorized runtime credential.
   For a first installation only, run `python3 scripts/configure-cloud-tunnel.py`
   in your own terminal and enter the runtime key at the hidden prompt. This
   replaces the **shared** runtime file. Do not rotate a working journal key
   to add a tunnel. Never supply a key in arguments, logs, YAML or chat.
4. Use your normal stdio configuration with the private reader in
   `.eddington/reader.token` and the restricted [catalog login](MCP-BRIDGE.md).
   Leave HTTP serving disabled. Keep any configured demand credential separate.
   Never use collector, database owner or admin credentials. No database port,
   public proxy, inbound firewall change or schema change is needed.

## Check each layer

Run these independently. The first starts a short-lived stdio child and prints
only discovered names. The second probes authenticated upstream dependencies.
The third validates client settings and loopback binding. None proves remote
access.

```sh
python3 scripts/check-mcp-catalog.py
sh scripts/full-mcp-tunnel.sh mcp-preflight
sh scripts/full-mcp-tunnel.sh doctor
```

Start the managed runtime, then check its status.

```sh
sh scripts/full-mcp-tunnel.sh connect
.eddington/bin/tunnel-client runtimes status edd-full
```

Use the reported loopback UI or `/health?details=true`. Look for a recent
successful control-plane poll. A ready process can still have a failing poll.
Check MCP initialization and tool discovery separately after the client connects.
Keep tracing and raw HTTP logging off.

In the private ChatGPT workspace add a custom MCP server, choose **Tunnel**,
select the new tunnel and use **No authentication** only within this private
single-reader boundary. The stdio server has no additional OAuth layer.
Keep tool approval controls in place. Discovery grants no permission to execute.

1. Refresh the connector. On the Mac, use the loopback port from the managed
   runtime status to compare the complete list returned through that tunnel
   with a fresh stdio discovery. The checker reads the health response from
   stdin and prints only names and comparison results.

   ```sh
   curl -fsS --noproxy '*' --max-time 5 'http://127.0.0.1:PORT/health?details=true' |
     python3 scripts/check-mcp-catalog.py --health
   ```

   This checks what the tunnel returned. A client can still filter the result.
   Enumerate every page of the connector's actual tools, excluding other
   connectors. Save the unprefixed names as a JSON string array in the ignored
   `.eddington/cloud-tunnel/remote.json` and run
   `python3 scripts/check-mcp-catalog.py --compare .eddington/cloud-tunnel/remote.json`.
   Require zero missing, extra or duplicate names. Repeat after changing the
   build or optional capabilities.
2. Through that connector call `get_commander_context` with `{}`. Check the
   last confirmed system and observation time. Then call `galaxy_markets`
   with the following arguments, substituting the confirmed system and a
   catalog commodity. Repeat with `"side":"sell"`.

   ```json
   {
     "near_system": "SYSTEM",
     "radius_ly": 100,
     "limit": 3,
     "filter": {"commodity": "COMMODITY", "order": "distance", "side": "buy"}
   }
   ```

   On buy, report station supply and buy price. On sell, report station demand
   and sell price. Use `market_at` for age. These reads need no writes or
   hydration. A partial catalog or stale observation cannot guarantee stock.
3. On the independent event connector, call `get_event_bridge_status`. Check
   that the stream is connected and the sequence advances for a new game
   event observed after startup. A saved location alone cannot prove this.

## Offline and recovery

If the Mac is offline or polling fails, report the full connection as offline.
Do not present cached discovery, an old location or a successful journal call
as a live query. A 401 or 403 on polling calls for checking runtime-key validity
and tunnel grants. A failed reader preflight calls for checking the local API
and reader setup. Fix that layer and repeat the checks.

To disconnect only the full runtime, use
`.eddington/bin/tunnel-client runtimes stop edd-full`. Reconnect with the same
`connect` command. Avoid concurrent clients on one tunnel ID. Stop that runtime
before moving the tunnel into a role, and press Ctrl+C in the role's terminal
to stop a role-owned tunnel.
