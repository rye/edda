# Run the separate Mac event client

The Windows collector still uploads unchanged journal lines. The Mac server persists/reduces them and exposes a private event hub. A separate Mac client subscribes and prints or speaks selected events. Neither the server nor the collector now owns native audio.

## Server terminal

For a new or explicitly planned deployment, run the Mac server with separate
collector/private-reader files and without the old speech flag. These setup
instructions do not require restarting an already-running service for a code
review or test:

```sh
cargo run -- ingest-api --bind 0.0.0.0:8733 --data-dir .eddington/server --token-file .eddington/collector.token --reader-token-file .eddington/reader.token --collector-id game-pc
```

Leave the Windows collector running. Keep all state and token files. The old `--speak-exploration` flag is replaced by the separate client; it now prints a clear migration error rather than starting a second voice process.

## Another Mac terminal

```sh
cargo run -- events --server http://127.0.0.1:8733 --token-file .eddington/reader.token --allow-insecure-http --speak
```

The client announces its first successful connection once per process when speech is enabled. It prints connection/sequence status and periodic received-count/last-event information. Omit `--speak` for terminal-only diagnostics. All automated checks keep real audio off.

Run `cargo run --quiet -- events -- --speak` to use the shared
connection profile with local fallback settings. [Rust local launcher](LOCAL-LAUNCH.md)

The shell compatibility entry point delegates configuration to Rust. Audio
remains opt-in, and the launcher works with an already-running server.

Defaults cover bounty awards, incurred crime penalties, surface landing, docking, jumps, ordinary scans, discovery/body signals, all-bodies-found, DSS completion and organic sampling. FSS and geological confirmations do not require biological signals. For planetary mining locations, specify a material target such as `--material polonium`. The existing biological-DSS suggestions run separately and carry evidence/uncertainty.

If the server has [several commanders](COMMANDERS.md), name one with `--commander ID`.

For a quieter selection:

```sh
cargo run -- events --server http://127.0.0.1:8733 --token-file .eddington/reader.token --allow-insecure-http --speak --events Bounty,CommitCrime,Touchdown,Docked
```

`--no-exploration` disables derived DSS suggestions and [first-footfall alerts](EXPLORATION-ALERTS.md#first-footfall-voice-alerts). `--no-footfall` mutes only the latter. `--min-speech-seconds` defaults to 0 and `--max-age-seconds` to 120. The bounded queue favors recent events; excessive activity can omit confirmations, which are best-effort feedback rather than accounting. The server archive remains authoritative.

The feed begins live at connection. Old kills/landings/scans are not replayed aloud. Reconnect clears stale derived eligibility and begins at a fresh watermark; it does not guarantee every offline event is narrated. An initial connection greeting plus terminal statuses distinguish an idle game from an unconnected client. Mac volume/output devices still control audibility.

The local sample PostgreSQL query is independent and remains available in `edda-dev`. This event client does not download galaxy dumps, write catalog facts or change collector checkpoints.

## Verification

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test -p edd-ingest-api --test journal_process -- --ignored
```

The ignored Rust process test uses the real `eddington` binary built above with
temporary synthetic data and no speech flag. It checks event confirmations,
auth/filtering, private payload handling, replay/reconnect behavior and
exploration-state cancellation. It verifies graceful server shutdown with an
active SSE client and waits for the new live watermark before testing reconnect.
The signal-based process proof runs on Unix; Windows crash acceptance remains
separate. See the [hub spec](../specs/events/SPEC.md) and
[client details](../edd-events-client/README.md).
