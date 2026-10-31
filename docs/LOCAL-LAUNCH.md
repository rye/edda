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

Both clients receive loopback `http://127.0.0.1:8733`, an explicit development
HTTP opt-in and the independent private-reader file `.edda/reader.token`.
`EDDA_READER_TOKEN_FILE` overrides that path. MCP additionally receives catalog
`edda-dev` and public reader `edda_material_reader`; `EDDA_CATALOG_DATABASE` and
`EDDA_CATALOG_USER` override them. These convenience defaults are for an already
configured local environment. The companion validates credentials and access;
there is no fallback to a collector token or privileged database role.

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
