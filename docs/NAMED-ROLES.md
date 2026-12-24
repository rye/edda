# Named service roles

Use the [shared example](../eddington.example.toml) as a starting point. Set
the API storage and credential paths, give the reader and collector different
credentials, and enable the role tables at the end. The CLI reads an explicit
`--config PATH` first, then `EDDINGTON_CONFIG`, `EDD_CONFIG`, or deprecated
`EDDA_CONFIG`, then searches upward for `eddington.toml` or the legacy
`edda.toml`. File paths in component tables are relative to the file.

```toml
[roles]
default = "laptop"

[roles.laptop]
components = ["ingest-api", "ui"]
api_bind = "127.0.0.1:8733"
ui_bind = "127.0.0.1:8740"

[roles.host]
components = ["ingest-api"]
galaxy_profile = "public"

[databases.public]
database = "example_galaxy_db"
user = "example_galaxy_reader"
```

```sh
cargo run -- roles list
cargo run -- run laptop
eddington --config /path/to/host.toml run host
```

Bare `eddington` requires an explicit default. Role names are only resolved
after `run`, so naming a role `ui` leaves `eddington ui` unchanged. Direct
commands use their own flags and need no role definitions.

The local components are `ingest-api` and `ui`. For optional event delivery see the Mac role below. Listener overrides
apply to that role alone. Set `[edd-ui].upstream` or `[reader].server` explicitly
to the API origin, including the correct port if you override its listener.
The [dashboard access settings](UI-CLI.md) still apply. A profile supplies
galaxy reader connection options to the API. Keep passwords in PostgreSQL's
credential facilities. The role never creates a database or starts PostgreSQL.

The CLI validates both sets of arguments and rejects duplicate listeners
before starting either service. A service failure or a shutdown signal
requests shutdown of the whole role and waits for both services to return.
Already written application state is retained. On Unix, run the synthetic
lifecycle check with `python3 scripts/check-roles.py /path/to/eddington`
after building the CLI. It owns temporary files and loopback listeners.

## Mac companion with private tunnels

Keep the API and UI settings above. A Mac role can own two private
[Secure MCP Tunnels](PRIVATE-MCP-TUNNEL.md). `cloud-events` carries the
journal-event bridge, and `full-mcp` carries the configured stdio MCP server
with its whole tool catalog. Select either or both. Each needs its own tunnel
ID, and the role refuses to start if both use the same one. Add the role to the
repository's `eddington.toml` and replace the placeholder IDs. Use a trusted
local configuration. The role runs the executables you specify.

```toml
[roles.mac]
components = ["ingest-api", "ui", "cloud-events", "full-mcp"]

[roles.mac.cloud_events]
tunnel_id = "tunnel_00000000000000000000000000000000"
tunnel_client = ".eddington/bin/tunnel-client"
runtime_key_file = ".eddington/cloud-tunnel/runtime.key"
# reader_token_file = ".eddington/reader.token"

[roles.mac.full_mcp]
tunnel_id = "tunnel_11111111111111111111111111111111"
tunnel_client = ".eddington/bin/tunnel-client"
runtime_key_file = ".eddington/cloud-tunnel/runtime.key"
# reader_token_file = ".eddington/reader.token"
# Defaults to the running eddington executable.
# mcp_executable = ".eddington/bin/full-mcp/eddington"
```

Run `cargo run -- run mac` or `eddington run mac` in one foreground terminal.
The CLI starts each `tunnel-client` itself, in its own process group, once the
API and UI are ready. Ctrl+C drains local services and stops both tunnel
clients and their stdio children. If either tunnel fails, the whole role
stops. The collector and database run independently. Use the laptop role for
local operation without tunnels.

Run only one client per tunnel ID. Before using a tunnel from the role, stop
anything else serving it. That includes `scripts/start-cloud-tunnel.sh` and a
managed runtime started by `scripts/full-mcp-tunnel.sh connect`
(`tunnel-client runtimes stop ALIAS`). The role never touches runtimes it did
not start.

- `cloud-events` needs Python 3.10+ on `PATH` for `scripts/edd-cloud-events.py`.
  Keep that script and `scripts/state_root.py` next to the configuration under
  `scripts/`. `full-mcp` runs `eddington mcp` for the configuration's directory,
  from the running executable unless `mcp_executable` is set. It passes `HOME`
  and `PG*` variables through so the catalog login works.
- Supply an existing tunnel client with the v0.0.18 command and detailed health
  interface. The role passes the tunnel ID and a key file reference directly,
  leaving stored profiles intact. It never provisions credentials. Set the paths
  to the files you already use, including the old state directory if
  applicable. Both tunnels may share one runtime key that can use both tunnels.
- The API must have a separate reader token and a fixed local HTTP listener
  on loopback or a wildcard address. The tunnels reach it over loopback on that
  port, using the API reader file unless overridden. A collector or
  cache-interest credential cannot substitute for the reader. The runtime key
  must differ from every API credential.
- Each tunnel checks API readiness and reader access before it starts, then
  reports its own state with a `cloud-events:` or `full-mcp:` prefix. For
  events, a ready stream means a subscription can receive new events. No recent
  events means none observed since connection or during the last minute. Check
  the Windows collector separately. For the full tunnel, a connected upstream
  does not prove tool discovery. Check that from the client.
- Upstream connected requires a successful control-plane poll. A 401 or
  403 calls for checking runtime key expiry and tunnel permissions. A missing
  reader or incorrect audience is reported separately. Startup failure, or 45
  seconds without a healthy upstream, stops the role. Connection checks cannot
  prove webhook delivery, chat receipt or speech.

For a disposable test, build the CLI and run
`python3 scripts/check-cloud-role.py /path/to/eddington`. It uses a fake
runtime, an inert MCP stand-in and the real local event bridge, without a cloud
account. Use `python3 scripts/check-cloud-role.py --cargo` to check the
workspace command.
