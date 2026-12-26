# Local Rust client launcher

`eddington` owns the former shell helpers' configuration and process launch.
It runs only the selected client, in its own process. It does not start/restart the
ingestion server, create/read token values, configure PostgreSQL, register an MCP
host, enable speech, change live settings or connect a cloud tunnel.

For MCP client configuration, follow the
[local stdio setup](MCP-BRIDGE.md#configure-a-local-stdio-client).

To run the terminal event client during development, use the repository root:

```sh
cargo run --quiet -- --workspace . events
```

`--workspace PATH` selects the Eddington workspace, which becomes the client's
working directory, and applies the launcher's connection defaults. `--bin-dir PATH`
is still accepted for existing host configurations but has no effect, because the
clients are part of `eddington`.

The launcher's options are `--workspace`, `--bin-dir`, `--config` and `--profile`.
Each takes `--option VALUE` or `--option=VALUE`, before or after the client.

| Arguments | Handled by |
| --- | --- |
| `mcp`, `mcp-preflight` or `events`, alone or with only launcher options | Launcher, with development defaults |
| A client with launcher options before it, or with `--workspace`, `--bin-dir` or `--` after it | Launcher |
| A client followed by its own flags, such as `events --config FILE --speak` | The client, with its own defaults |
| Any other command, such as `--config FILE` before a command that is not a client | That command |

### Build only the clients

A machine that runs only the MCP bridge or event client needs neither Bun nor the
dashboard's `node_modules`:

```sh
cargo build --locked -p eddington --no-default-features --features clients
```

`start-mcp-bridge.sh` and `start-events-client.sh` build this way in
`target/clients`, so they do not replace a full `eddington` executable. The first
start after an upgrade compiles the clients.

## Shared configuration

Copy [`eddington.example.toml`](../eddington.example.toml) to the gitignored `eddington.toml`
in the workspace root and replace the placeholders for the apps you run.

| Application table | Example settings |
| --- | --- |
| `[edd-ingest-api]` | API bind address, data directory, collector and reader credential paths, dashboard and galaxy database options |
| `[edd-ui]` | Bun dashboard bind address, upstream origin, reader credential path, trusted-devices mode, and dashboard database settings |
| `[edd-mcp-server]` | Private reader, public catalog, demand, and MCP transport options |
| `[edd-events-client]` | Event selection, state directory, and speech settings |
| `[edd-collector]` | Journal and state directories, collector identity, and upload options |
| `[edd-catalog-cli]` | Management database and private reader options for commander-center search |

Each app reads its own table. The Bun dashboard uses shared tables only.
See the [UI setup guide](../apps/edd-ui/README.md) for its defaults.
For the Rust apps, use the same flat keys as in their legacy files.
For example, `data_dir` maps to `--data-dir`. The settings file is selected in
this order.

1. `--config PATH`, then `EDDINGTON_CONFIG`. The selected file must exist and can
   contain app tables or the legacy flat settings for one app. If it has app
   tables but none for this app, continue to the legacy locations in step 3.
   A flat file applies to every app that selects it, so point `EDDINGTON_CONFIG` at
   a flat file only when a single app inherits it.
2. The nearest `eddington.toml` found by walking up from the working directory.
   Its app table replaces the legacy file for that app, even if the table is
   empty. If the table is absent, continue to the legacy locations.
3. `config.toml` in the working directory, then `<application>/config.toml`
   relative to that directory.

To migrate an app, copy its flat settings under the matching table header in
`eddington.toml`. Rebase relative `_file` and `_dir` values (and the API's
`commander_sql_config`) from the old file's directory to the new file's
directory. Update any `--config` or `EDDINGTON_CONFIG` that points to the old file
if you want to use discovery. Apps can migrate one at a time by leaving out
their tables until ready. Unknown tables fail when the shared file is loaded.
Each app checks keys in its own table against its CLI.

### Upgrade notes

On startup from the workspace root, if config selection reaches the per-app
location, Eddington moves `apps/<application>/config.toml` to
`<application>/config.toml`. It preserves comments and adjusts relative file and
directory settings to keep their existing targets. When both paths resolve to
files, Eddington compares their contents, including through symlinks. A match with
the original or its rewritten text uses the destination and cleans up any
separate regular legacy copy. If the files differ, startup reports both paths
and asks you to merge changes into the destination before removing the old
file. Symlinks stay in place. If there is no usable destination and the move
is blocked, Eddington loads the old file in place and prints a manual move command.
Adjust relative paths and any symlink target for the destination before using
that command.

### Connection defaults

The same file can contain connection defaults shared by the following apps.

| Connection table | Fields | Consumers |
| --- | --- | --- |
| `[reader]` | `server`, `token_file`, `allow_insecure_http`, `commander` ([which to ask about](COMMANDERS.md)) | MCP, events, catalog CLI commander-center search, Bun UI |
| `[catalog]` | `database`, `user` | MCP's restricted public catalog login |
| `[demand]` | `server`, `token_file`, `namespace`, `allow_loopback_http` | MCP's optional demand endpoint |
| `[management]` | `database` | Catalog CLI's dedicated management database |

Use credential file paths and database and role names. Keep private-reader,
demand, and collector credentials separate. The API and collector use their
own app tables for credentials. Relative token paths in connection tables
resolve from the file containing those tables.

Explicit command-line flags override file settings. For connection options
with existing environment overrides, priority is CLI, environment, app
settings, connection defaults, then built-in defaults. Those variables are
`EDDINGTON_READER_TOKEN_FILE`, `EDDINGTON_CATALOG_DATABASE`, `EDDINGTON_CATALOG_USER`, and
`PGDATABASE` for the catalog CLI. The catalog CLI loads its existing `.env`
before resolving settings.

For compatibility, `--profile PATH` and `EDDINGTON_PROFILE` still select the file
for connection defaults only. A legacy flat app file can use connection
defaults from the discovered `eddington.toml`. When selecting a shared file via
`--config` or `EDDINGTON_CONFIG`, its connection tables supply those defaults unless
a separate profile is selected. Pass `--no-config` to skip automatic file
selection, including `EDDINGTON_CONFIG` and `EDDINGTON_PROFILE`. An explicit
`--profile PATH` can still supply connection defaults.

A file selected only by `--profile` or `EDDINGTON_PROFILE` never supplies app
tables. Once `eddington.toml` holds an app table, replace `--profile PATH` with
`--config PATH` in launches that run outside the repository (for example an
MCP host registration), or the app table is ignored there.

The launcher forwards `--config PATH` and `--profile PATH` to the companion
and inherits `EDDINGTON_CONFIG` and `EDDINGTON_PROFILE`. Relative selection paths resolve
from the selected `--workspace`.

Without configured values, the launcher supplies `http://127.0.0.1:8733`,
`.eddington/reader.token`, and the HTTP opt-in for that default server. For MCP it
also supplies `edda-dev` and `edda_material_reader`. A configured server uses
its own transport settings. The catalog CLI's `search --center-file` uses the
explicit center file without applying configured private-reader options.

Before connecting an MCP client, check the same resolved reader settings:

```sh
cargo run --quiet -- --workspace . mcp-preflight
```

For a directly configured companion, use `eddington mcp preflight` followed
by its usual configuration arguments. The check sends an authenticated
`HEAD /health/reader` to the ingestion API (three-second deadline). A successful
response confirms reader authorization and upstream readiness without returning
commander data. An older ingestion API may lack this route. If a catalog is
configured, its existing bounded read-only probe checks the restricted login
and catalog state. An omitted catalog is reported explicitly. Diagnostics go
to stderr and failure returns a nonzero exit status. This command does not open
an MCP transport or exercise optional demand delivery.

Arguments after `--` pass literally to the companion, without shell evaluation:

```sh
cargo run --quiet -- events -- --events Touchdown,Docked
```

Speech remains off unless the user explicitly passes `--speak` to the event
client. The launcher emits no banner/configuration on stdout, which belongs to
MCP JSON-RPC or the selected client. The client runs in the launcher's process,
so signals and exit status need no forwarding. Windows signal/device acceptance
remains separate.

`start-mcp-bridge.sh` and `start-events-client.sh` remain minimal compatibility
entry points for existing host configurations. They only select their repository
root and delegate to this Rust launcher; defaults/environment behavior lives in
Rust. The old SQL reader-setup script is retired; the checked Rust
`eddington catalog configure-reader` command is the supported maintenance path.
No existing host configuration or running process was changed by this migration.

```sh
cargo test -p eddington
```

The command tests compare component flags against the previous executables,
exercise help with no configuration and check fallback diagnostics. The stdio
bridge tests check the actual handshake and tool inventory.

## EDDN capture

Use `eddington galaxy --root PATH listen` for standalone capture, or add
`[edd-ingest-api.eddn]` to the shared `eddington.toml` to host capture in
`eddington ingest-api`. Both use the same SQLite spool and capture lock. Keep the
projection worker pointed at the configured root. See
[Galaxy sync](GALAXY-SYNC.md#api-hosted-capture) for the full configuration.

### Upgrade notes

To switch a spool to API-hosted capture, stop the standalone listener and
wait for `capture_stop` before starting or restarting the API with the table
configured. The existing SQLite spool and worker ACK carry over.
