# Local Rust client launcher

`edda-launch` owns the former shell helpers' configuration and process launch.
It starts only the selected companion client. It does not start/restart the
ingestion server, create/read token values, configure PostgreSQL, register an MCP
host, enable speech, change live settings or connect a cloud tunnel.

From the repository root:

```sh
cargo run --quiet -p edda-launch -- mcp
cargo run --quiet -p edda-launch -- events
```

The default child is `cargo run --quiet -p edda-mcp-server` or
`cargo run --quiet -p edda-events-client`. Its working directory is the verified
Edda workspace selected by `--workspace PATH` (default current directory).
To use explicitly built companion executables instead of invoking Cargo:

```sh
edda-launch --workspace /path/to/edda --bin-dir /path/to/actual/cargo-target/debug mcp
```

The binary directory must already exist and contain the selected companion.
The launcher does not guess the Cargo target directory, download dependencies,
install binaries or build anything in binary-directory mode. In Cargo mode,
ordinary Cargo build behavior applies. Nothing launches until explicitly run.

## Shared connection profile

Copy [`edda.example.toml`](../edda.example.toml) to the gitignored `edda.toml`
in the workspace root and replace the placeholders. Use the sections you need.

| Section | Fields | Consumers |
| --- | --- | --- |
| `[reader]` | `server`, `token_file`, `allow_insecure_http` | MCP, events, catalog CLI commander-center search |
| `[catalog]` | `database`, `user` | MCP's restricted public catalog login |
| `[demand]` | `server`, `token_file`, `namespace`, `allow_loopback_http` | MCP's optional demand endpoint |
| `[management]` | `database` | Catalog CLI's dedicated management database |

Use credential file paths and database/role names. Keep the private-reader,
demand and collector credentials separate. The collector and ingest API use
their own configuration. Relative token paths resolve from the profile's
directory. Unknown sections and keys fail configuration.

Connection settings use this order, from highest to lowest priority.

1. Explicit command-line options, including companion options after the launcher's `--`.
2. `EDDA_READER_TOKEN_FILE`, `EDDA_CATALOG_DATABASE`, `EDDA_CATALOG_USER`, and
   `PGDATABASE` for the catalog CLI. The catalog CLI loads its existing `.env`
   before resolving settings.
3. The companion's local `config.toml`, including one selected with `--config`.
4. The shared profile.
5. Application defaults.

Select a profile with `--profile PATH` or `EDDA_PROFILE`, in that order. The
launcher resolves relative selection paths from `--workspace`. An explicitly
selected file must exist. The default `edda.toml` is optional. Pass
`--no-config` to the companion to skip automatic `config.toml` and profile
selection, including `EDDA_PROFILE`. An explicit `--profile PATH` still loads that file.

Without configured values, the launcher supplies `http://127.0.0.1:8733`,
`.edda/reader.token`, and the HTTP opt-in for that default server. For MCP it
also supplies `edda-dev` and `edda_material_reader`. A configured server uses
its own transport settings. The catalog CLI's `search --center-file` uses the
explicit center file without applying configured private-reader options.

Before connecting an MCP client, check the same resolved reader settings:

```sh
cargo run --quiet -p edda-launch -- mcp-preflight
```

For a directly configured companion, use `edda-mcp-server preflight` followed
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
cargo run --quiet -p edda-launch -- events -- --events Touchdown,Docked
```

Speech remains off unless the user explicitly passes `--speak` to the event
client. The launcher emits no banner/configuration on stdout, which belongs to
MCP JSON-RPC or the selected client. On Unix it replaces its own process so
signals and exit status go directly to the companion. The non-Unix path waits
for the child and propagates its exit code; Windows signal/device acceptance
remains separate.

`start-mcp-bridge.sh` and `start-events-client.sh` remain minimal compatibility
entry points for existing host configurations. They only select their repository
root and delegate to this Rust launcher; defaults/environment behavior lives in
Rust. The old SQL reader-setup script is retired; the checked Rust
`edda-catalog-cli configure-reader` command is the supported maintenance path.
No existing host configuration or running process was changed by this migration.

```sh
cargo test -p edda-launch
```

The Unix process tests launch inert owned probes and verify literal arguments,
reader-only defaults/overrides, working directory, clean stdout and exit status,
no implicit speech and missing-workspace/binary refusal. They do not read a real
credential, contact a server, emit audio or mutate live state.
