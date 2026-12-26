# Dashboard server

The `edd-ui` crate serves the [dashboard](../apps/edd-ui/README.md) from Rust. It
runs inside the calling process and needs neither Bun nor the source tree at run
time. The React bundle, styles, service worker and legacy dashboard are compiled
in.

## Build

`edd-ui/build.rs` bundles `apps/edd-ui/src/next.tsx` with Bun. Use the Bun version
in `mise.toml` and install the dependencies once, before any Cargo build, test or
Clippy run that includes the crate:

```sh
cd apps/edd-ui
bun install --frozen-lockfile
```

The Cargo build uses no network for this and stops with that command if the
dependencies are missing.

## Options

Options come from the command line, then `[edd-ui]` in `eddington.toml`.

| Option | Default and behavior |
| --- | --- |
| `--bind` | `127.0.0.1:8740`. An IP address and port. |
| `--upstream` | `[reader].server`. The API's HTTP(S) origin. Without one, proxied routes return 502. |
| `--allow-insecure-http` | `[reader].allow_insecure_http`. Needed for plain HTTP to another machine. |
| `--reader-token-file` | `EDDINGTON_READER_TOKEN_FILE`, then `[edd-ui]`, then `[reader].token_file`. |
| `--dashboard-trusted-devices[=BOOL]` | On when `--bind` is a loopback address, unless accounts are on. `--no-dashboard-trusted-devices` is the same as `=false`. |
| `--accounts` | On when the selected file has `[edd-ingest-api.accounts]`. People [sign in with a passkey](ACCOUNTS.md). |
| `--dashboard-dir` | The built-in legacy dashboard. A directory replaces it, for development. |
| `--dashboard-database`, `--dashboard-maintenance-user`, `--dashboard-database-host`, `--dashboard-database-port` | The same keys in `[edd-ingest-api]`, when none is set here. |

`--config PATH` selects a configuration file and `--no-config` disables it. Files
that were not selected have no effect. Without an `[edd-ui]` table in the selected
file, the server uses `config.toml` or `edd-ui/config.toml`.

[Access modes](../apps/edd-ui/README.md#auth-and-route-ownership) work as in the Bun
server: trusted mode sends the server's own reader token on dashboard routes, and
token mode requires the caller's. With [accounts](ACCOUNTS.md), the browser's
session cookie goes to the API, which decides. Put TLS in front of the server for access from
other machines.

## Differences from the Bun server

- It reads the database only for `eddn-status`, `explorer` and the explorer's
  tiles. The API answers `imports`, `coverage`, `write-timing` and
  `query-performance`, so it needs its own dashboard database settings.
- `dashboard_sync_dir` is accepted and ignored with a warning. The API scans the
  directory in its own configuration.
- It supports [accounts](ACCOUNTS.md). The Bun server refuses to start with them.
- A `/v1` path with dot segments returns 400.
- It ignores proxy settings in the environment, so that a proxy never sees the
  reader token.

### Upgrade notes

Before replacing the Bun server, put the settings for the feeds that moved to the
API in `[edd-ingest-api]`: `dashboard_database`, `dashboard_maintenance_user` and,
if needed, `dashboard_database_host` and `dashboard_database_port`, plus
`dashboard_sync_dir` for local sync files. Restart the API with them first. Values
set only in `[edd-ui]` do not reach the API, and those feeds stay unconfigured.

On shutdown the server stops accepting connections, ends event streams and web
sockets, and gives other requests up to five seconds to finish.
