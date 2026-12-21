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

## Mac companion with private event delivery

Keep the API and UI settings above. To opt in, add this role in the
repository's `eddington.toml` and replace the placeholder tunnel ID with
the ID for the **journal** tunnel. Use a trusted local configuration.
The role runs the executable you specify.

```toml
[roles.mac]
components = ["ingest-api", "ui", "cloud-events"]

[roles.mac.cloud_events]
tunnel_id = "tunnel_00000000000000000000000000000000"
tunnel_client = ".eddington/bin/tunnel-client"
runtime_key_file = ".eddington/cloud-tunnel/runtime.key"
# reader_token_file = ".eddington/reader.token"
```

Run `cargo run -- run mac` or `eddington run mac` in one foreground terminal.
Ctrl+C drains local services and stops the owned tunnel and its stdio bridge.
The collector and database run independently. Use the laptop role for local
operation without the tunnel. Only run one owner of the journal bridge at
a time. Leave any separately configured full-catalog MCP tunnel alone.

- Keep `scripts/edd-cloud-events.py` and `scripts/state_root.py` next to the
  configuration under `scripts/`. Supply Python 3.10+ and an existing tunnel
  client with the v0.0.18 command and detailed health interface. The role passes
  the tunnel ID and a key file reference directly, leaving stored profiles
  intact. It never provisions credentials. Set the paths to the files you
  already use, including the old state directory if applicable.
- The API must have a separate reader token and a fixed local HTTP listener
  on loopback or a wildcard address. The bridge connects over loopback on
  that port. The API reader file is used unless overridden above. A collector
  or cache-interest credential cannot substitute for the reader. The tunnel
  needs its own runtime key with permission to use the selected tunnel.
- The role waits for its own API and UI listeners before checking API
  readiness and reader access. The tunnel launches the existing stdio
  event bridge. A ready stream means a subscription can receive new events.
  No recent events means none observed since connection or during the last
  minute. Check the Windows collector separately.
- Upstream connected requires a successful control-plane poll. A 401 or
  403 calls for checking runtime key expiry and tunnel permissions. A missing
  reader or incorrect audience is reported separately. Startup or sustained
  health failure stops the role. Connection checks cannot prove webhook
  delivery, chat receipt or speech.

For a disposable test, build the CLI and run
`python3 scripts/check-cloud-role.py /path/to/eddington`. It uses a fake
runtime and real local event bridge, without a cloud account. Use
`python3 scripts/check-cloud-role.py --cargo` to check the workspace command.
