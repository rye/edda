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

## Mac companion with a private tunnel

Keep the API and UI settings above. The `tunnel` component connects a private
ChatGPT workspace to `eddington mcp` through a
[Secure MCP Tunnel](PRIVATE-MCP-TUNNEL.md). That one connection carries every
MCP tool and [event delivery](EVENT-DELIVERY.md). Add the role to the
repository's `eddington.toml` and replace the placeholder ID. Use a trusted local
configuration, because the role runs the tunnel client you specify.

```toml
[roles.mac]
components = ["ingest-api", "ui", "tunnel"]

[roles.mac.tunnel]
tunnel_id = "tunnel_00000000000000000000000000000000"
tunnel_client = ".eddington/bin/tunnel-client"
runtime_key_file = ".eddington/cloud-tunnel/runtime.key"
# reader_token_file = ".eddington/reader.token"
```

Run `cargo run -- run mac` or `eddington run mac` in one foreground terminal.
The role starts the tunnel client once the API and UI are ready. Ctrl+C drains
local services and stops the tunnel client and its MCP server. If the tunnel
fails, the whole role stops. The collector and database run independently. Use the
laptop role for local operation without a tunnel.

Run one client per tunnel ID and stop any other before starting the role. The
role never touches a tunnel client it did not start.

- The role runs its own executable as the MCP server, against its own API
  listener. `HOME` and `PG*` variables pass through so the catalog login works.
- The tunnel client needs the v0.0.18 command and detailed health interface. The
  role passes the tunnel ID and a key file reference, and never creates
  credentials. Point the paths at the files you already use, including the old
  state directory if applicable.
- The API must have a separate reader token and a fixed local HTTP listener on
  loopback or a wildcard address. A collector or cache-interest credential cannot
  substitute for the reader. The runtime key must differ from every API
  credential.
- An authorized event stream means a subscription can receive new events. No
  recent events means none since connection or during the last minute. Check the
  Windows collector separately.
- Upstream connected requires a successful control-plane poll. A 401 or 403
  points to runtime key expiry or tunnel permissions. A rejected reader is
  reported separately. The role stops after 45 seconds without both an authorized
  stream and a connected upstream. These checks cannot prove webhook delivery,
  chat receipt or speech.

For a disposable test, build the CLI and run
`python3 scripts/check-tunnel-role.py /path/to/eddington`. It uses a fake tunnel
client and the real MCP server, without a cloud account. Use
`python3 scripts/check-tunnel-role.py --cargo` to check the workspace command.
