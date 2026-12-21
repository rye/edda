# Eddington journal collector

For normal use, copy `config.toml.example` to ignored `config.toml` in this
directory, set the Mac address and existing Windows paths, then run from the
repository root:

```powershell
cargo run --release -p eddington --no-default-features --features collector -- collector
```

The collector also captures the game's companion JSON files, including market
prices, cargo and cockpit status. See [configuration, snapshot semantics and
Gaspra updates](../docs/COMPANION-FILES.md). Upgrade the API before enabling
snapshot uploads; older APIs require `--no-companion-files` temporarily.

The collector forwards complete source lines without parsing game events. It has no catalog, database, source-dump, or spatial-index dependencies. Journal JSON is carried unchanged inside a versioned transport envelope shared with the server.

Build on the Windows PC with Rust installed:

```powershell
cargo build --release -p eddington --no-default-features --features collector
.\target\release\eddington.exe collector `
  --server https://YOUR-LAPTOP-CERTIFICATE-NAME:8733 `
  --collector-id game-pc `
  --journal-dir "$env:USERPROFILE\Saved Games\Frontier Developments\Elite Dangerous" `
  --state-dir "$env:LOCALAPPDATA\Eddington\collector" `
  --token-file "$env:LOCALAPPDATA\Eddington\collector.token"
```

Configure the server with the same collector ID and token and [direct TLS or a separately managed proxy](../docs/DIRECT-TLS.md). HTTPS is the default requirement; its URL must match the trusted server certificate. Optional `--ca-file` adds a bounded public PEM CA bundle to this client's existing default roots for a private LAN, without changing OS trust or disabling hostname verification. Plain HTTP requires `--allow-insecure-http` and sends the bearer and journals without encryption. Use `--once` to backfill all complete lines and exit after delivery. Capture yields to delivery after at most 256 records, so first-run backfill does not wait for the whole spool to fill. Continuous mode polls every two seconds by default and retries transient delivery errors with bounded exponential backoff.

Keep the state directory across testing and restarts. It holds stable collector/stream identity, checkpoints and unacknowledged lines; deleting it creates a new stream and requires server enrollment/reconciliation. Do not copy one active state directory to multiple PCs. The OS lock prevents two local processes sharing the same state directory.

Transient retries now use capped exponential jitter. A per-record server
rejection persists one bounded diagnostic report and blocks capture/upload
until an explicit matching retry; raw records remain in the spool. The Rust
`eddington collector-admin` provides offline status and retry without changing bytes
or sequences. It also provides durable offline `pause` and `resume`: stop the
collector first, then pause its existing state. A paused startup exits without
reading credentials, capturing lines or sending HTTP; resume does not clear
rejection blocks. See [collector recovery](../docs/COLLECTOR-RECOVERY.md).
One current report adds at most 64 KiB to the normal captured snapshot bound.
Captured snapshots support 2–64 MiB budgets, default 16 MiB. Latest snapshot reads
and encoding are bounded; oversize/corrupt latest generations fail without
falling back or deleting them. Directory/history limits are documented in the
recovery guide.
New Unix state directories/files are private; existing permissions remain an
explicit deployment concern. Credentials are bounded before new state creation
and network use; initialized state is checked under its lock for a durable pause
before credentials are read.
Credential inputs must be bounded regular files; final symlinks and special files
are refused. Unix opens use no-follow/nonblocking flags and verify file identity
and metadata through the read. Keep the credential and its parent directory private.

`--max-spool-bytes` caps the encoded state snapshot (16 MiB by default). Disk usage can temporarily include two committed generations plus one in-progress snapshot, so allow roughly three times that cap. Individual source lines are capped at 1 MiB, serialized batches at 4 MiB and 256 records. Capture stops advancing when the spool fills and resumes after delivery. Oversized or non-UTF-8 lines stop with an error and preserve the prior cursor. No records are silently truncated or skipped.

Complete records and cursor advances are committed together to a synced new snapshot once per bounded capture burst before upload. Previously queued records drain before new capture, and each outgoing batch logs progress before its HTTP request. Only matching server accepted/duplicate receipts remove pending records. Partial final lines wait for completion, including during initial backfill. File-length shrinkage, first-line changes or changed content at the last committed line create a new file generation while preserving pending data.

Prototype limitations: polling is used without file watchers; snapshot rewriting favors simple crash recovery over high-throughput capture. Replacement detection does not hash all old contents on each poll, so a rewrite that preserves file length, first line and last committed line may be missed. Checkpoints are never pruned automatically. If unprocessed source journals are deleted while the spool is full, the missing data cannot be recovered. Windows compilation and live LAN upload have been confirmed; automated tests run on the development host. Windows crash/power-loss durability and full-history throughput still require validation.
