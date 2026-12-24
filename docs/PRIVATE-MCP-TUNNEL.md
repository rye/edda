# Private access through a tunnel

A [Secure MCP Tunnel](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels)
connects a private ChatGPT workspace to the [MCP server](MCP-BRIDGE.md) on your
Mac. One tunnel and one connector carry every tool and the
[event subscriptions](EVENT-DELIVERY.md). The tunnel client polls outbound over
HTTPS and opens no public port.

The [Mac role](NAMED-ROLES.md#mac-companion-with-a-private-tunnel) starts the
tunnel client with the API and the dashboard.

## Set up

For an existing installation with only `.edda/`, use `.edda/` instead of
`.eddington/` below. Creating an empty `.eddington/` turns off that fallback.

1. In [Platform Tunnels](https://platform.openai.com/settings/organization/tunnels),
   create a tunnel and associate only the authorized private workspace. The
   creator needs Tunnels Read and Manage. The runtime principal and the person
   selecting the tunnel need Read and Use. Anyone who can call the connector can
   query one commander's private data, so do not publish it.
2. Install the official macOS tunnel client at `.eddington/bin/tunnel-client`.
   The role is tested against the v0.0.18 command and health interface.
3. In [Platform API keys](https://platform.openai.com/settings/organization/api-keys),
   create a runtime key with Tunnels Read and Use. Do not use an admin key. Run
   `python3 scripts/configure-cloud-tunnel.py` in your own terminal and enter the
   key at the hidden prompt. Never put it in arguments, logs or chat.
4. Add the `tunnel` component to a role with the tunnel ID and these paths, as in
   the [example](NAMED-ROLES.md#mac-companion-with-a-private-tunnel). The API needs
   a private reader token. Never use a collector, database owner or admin
   credential.
5. Run `eddington run mac`.
6. In the ChatGPT workspace, add a custom MCP server, choose **Tunnel** and select
   the tunnel. Use **No authentication** only within this private single-reader
   boundary. Keep tool approval controls in place.

## Check each layer

- **Local dependencies:** `eddington mcp-preflight` checks the reader and the
  configured catalog.
- **Tunnel:** the role prints `event stream authorized` and
  `tunnel upstream connected`.
- **Tools:** save the connector's unprefixed tool names as a JSON array and
  compare them with the local server. Expect no missing or extra names.

  ```sh
  python3 scripts/check-mcp-catalog.py --eddington /path/to/eddington --compare names.json
  ```

- **Data:** call `get_commander_context` with `{}` through the connector and check
  the last confirmed system and its time.
- **Events:** subscribe to an event with `max_events` 1, trigger it in the game and
  check `get_event_bridge_status` for one accepted delivery.

## Offline and recovery

When the Mac is offline or polling fails, the whole connection is offline. Cached
discovery or an old location is not a live answer. A 401 or 403 on polling points
to the runtime key or tunnel permissions. A rejected reader points to the local
API and its reader token.

Run one client per tunnel ID. Press Ctrl+C in the role's terminal to disconnect.
