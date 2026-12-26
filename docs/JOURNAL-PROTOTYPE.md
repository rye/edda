# Run the journal prototype across your LAN

The laptop runs `eddington ingest-api`. The Windows game PC runs `eddington collector`. Both use the shared transport crate. No public galaxy dump or PostgreSQL instance is required for this first slice.

The server now has [bounded authenticated HTTP ingress](API-HTTP-BOUNDS.md):
authentication precedes upload buffering, slow input expires, and physical
connections and persistence work have finite capacities. Optional
[direct TLS](DIRECT-TLS.md) now protects this transport with an explicitly
configured certificate/key pair. Existing live services are unchanged.

## Laptop server

For a new deployment, build and create two independent private token files:

```sh
cargo build
cargo run --quiet -- admin create-token .eddington/collector.token
cargo run --quiet -- admin create-token .eddington/reader.token
cargo run -- ingest-api \
  --bind 0.0.0.0:8733 \
  --data-dir .eddington/server \
  --token-file .eddington/collector.token \
  --reader-token-file .eddington/reader.token \
  --collector-id game-pc
```

Use the laptop's LAN address on the collector; `localhost` on the game PC refers to the game PC itself. The example above preserves the existing plaintext development launch. For protected transport, add `--tls-cert-file` and `--tls-key-file` as described in [direct TLS](DIRECT-TLS.md), or use a separately managed reverse proxy. The collector's HTTPS hostname/address must match the certificate; optional `--ca-file` adds explicit private-LAN CA trust without changing OS trust. Plain HTTP with its explicit collector development flag sends private raw journals and the bearer without encryption. No firewall or public Internet setup is performed by this prototype.

These commands describe setup; the credential split does not create files,
restart an existing server or change a running client's registration. Existing
files must not be overwritten as an ordinary upgrade step. The token-creation
helper is retained compatibility tooling pending its Rust migration.

## Credential audiences

| Server option | Authorized endpoints | Client |
|---|---|---|
| `--token-file` | `POST /v1/collector/events` and its durable transport receipt | Windows collector |
| `--reader-token-file` | Context, inventory, body context, opportunities and private event SSE | MCP and event/read clients |
| Optional `--interest-token-file` | `GET /internal/v1/commander-interest` only | Cache controller |

All configured secrets must differ. Collector credentials cannot read private
state or events; reader credentials cannot submit raw batches; neither can read
minimum interest. The interest credential cannot perform collector or reader
operations. Health endpoints reveal no private state and require no credential.
The collector and interest credentials belong to one commander, and the reader
credential reads [every commander](COMMANDERS.md) of the installation. Explicit
[bounded HTTP credential overlap](HTTP-CREDENTIAL-ROTATION.md) now supports
rotation without changing enrollment or retained history.

New server startup requires the separate reader file and validates bounded
24–4096-byte credentials before opening the journal store. Files are read only;
secrets are never printed. An explicit
`--allow-shared-credentials-for-development` permits the historical shared
collector/reader bearer for isolated loopback fixtures only. A non-loopback bind
with that flag is rejected, and interest remains independent even in that mode.
The default path does not silently fall back to the collector credential.

## Windows collector

Make the same checkout available on the game PC, with a Rust toolchain and its native build prerequisites. Copy only the collector token privately to `%LOCALAPPDATA%\Eddington\collector.token`; use the same collector-token contents and collector ID on both machines. Reader and interest files stay with their authorized clients. From PowerShell in the checkout:

```powershell
cargo build --release -p eddington --no-default-features --features collector
cargo run --release -p eddington --no-default-features --features collector -- collector `
  --server http://YOUR-LAPTOP-LAN-IP:8733 `
  --collector-id game-pc `
  --journal-dir "$env:USERPROFILE\Saved Games\Frontier Developments\Elite Dangerous" `
  --state-dir "$env:LOCALAPPDATA\Eddington\collector" `
  --token-file "$env:LOCALAPPDATA\Eddington\collector.token" `
  --allow-insecure-http
```

The collector backfills all available complete lines, then polls for new ones. Add `--once` for one backfill-and-exit run. Override the journal path if Windows Saved Games is redirected. No dump, database or galaxy index is placed on the game PC.

Keep collector state and server data across test restarts. Local checkpoints avoid re-upload; server raw records support reprocessing with no expiry initially. Stop using Ctrl-C. Do not erase either directory as a routine restart step. A new collector stream is not automatically allowed to replace the old one. Loss of the server archive requires explicit recovery/backfill because acknowledged local records may already have left the spool.

Explicit server record rejections now stop capture/upload with a bounded durable
report. [Collector recovery](COLLECTOR-RECOVERY.md) documents the offline Rust
status and exact-report retry commands. They preserve all rejected bytes and
transport identities; restarting alone does not bypass the block.

New immutable enrollment/batch publication on macOS/Linux refuses existing
targets atomically, including files/symlinks appearing after an earlier check.
Only disposable processing metadata uses replace mode. Windows persistence
acceptance remains separate.

## Inspect the received position

On the laptop:

```sh
cargo run --quiet -- admin read-commander --server http://127.0.0.1:8733 \
  --token-file .eddington/reader.token --allow-insecure-http
```

The result includes confirmed system name, lossless decimal-string address, Cartesian position in light-years, source event timestamp, receipt time, sequence and parser diagnostics. `StartJump` is not a confirmed position. The last confirmed position remains usable when the session ends; inspect its source timestamp rather than treating recent receipt as recent gameplay. The prototype exposes source timestamps but does not yet calculate a stale threshold or derived age field.

Inventory is available with `--inventory`. Unknown events are retained and conservatively invalidate inventory completeness until a later authoritative snapshot, so counts can be useful while completeness is false. No raw journals are exposed through these read endpoints.

The inventory endpoint's [read schema 2](INVENTORY-PROVENANCE.md) preserves
existing count fields and adds separate source/receipt evidence and ages for each
category. Its legacy top-level observation time is the latest inventory event
across categories. Missing source evidence and stale-policy decisions stay
unknown; recent receipt cannot redate an old observation.

## Verify before live use

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test -p edd-ingest-api --test credential_audiences
cargo test -p edd-ingest-api --test journal_process -- --ignored
```

The Rust integration test starts the real collector, server and event-client
commands on loopback using temporary synthetic data and distinct collector/reader
files. It verifies raw byte preservation, unsigned IDs, authentication, confirmed versus target position,
snapshot/delta, unknown events, duplicate delivery, restart recovery, legacy
archive upgrade, partial-line completion, pending-first delivery and offline
spool delivery. It also checks private biology evidence, DSS suppression and
live-only event reconnect. Speech is disabled. The process proof uses Unix
signals; Windows crash/power-loss acceptance remains separate. It does not
contact public data providers or use real journals. The ignored test requires
the `eddington` binary built by `cargo build --workspace` above.
The audience process proof additionally checks required/distinct files, all
endpoint denials, isolated legacy-sharing behavior and restart durability. Direct
router tests verify the same capability matrix.

Synthetic integration is validated on the macOS development host. The collector has also compiled and run on Windows, and a live Windows-to-Mac LAN upload has delivered real journal records with no reported transport gaps. Full-history catch-up, Windows crash/power-loss durability and broader real-event reducer coverage still require validation. The filesystem server is intentionally an initial sample-scale implementation: legacy per-record files plus new durable batch files and in-memory receipt indexes; the collector commits bounded capture snapshots. Neither is yet a throughput claim for very large journal histories. See the [collector](../edd-collector/README.md) and [server](../edd-ingest-api/README.md) limitations.

## Next slice

Once the live connection provides your reference position, implement a streaming public-dump reader and extract a sample satisfying `dx² + dy² + dz² <= 150²`. Measure sample size, parsing cost and coverage before deciding between indexed upstream gzip and geographic compressed blocks. No full public dump has been acquired and no compressed storage layout is selected by this milestone.
