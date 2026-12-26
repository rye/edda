# Search the sample catalog from the latest confirmed position

The sample query CLI can obtain its center from the authenticated local journal API. This uses the last confirmed location—even when the collector/session has stopped—and reports observation age separately from receipt age. A plotted target is not a confirmed location.

With the journal server running on the Mac:

```sh
cargo run -- catalog --database edda-dev search \
  --commander-server http://127.0.0.1:8733 \
  --token-file .eddington/reader.token --allow-insecure-http \
  --radius-ly 150 --material polonium
```

`--commander-server` and the existing `--center-file` are mutually exclusive. `--commander ID` picks one of [several commanders](COMMANDERS.md). Use the latter for reproducible saved-reference queries. The API mode uses the server's private-reader credential, independent of the collector transport credential. HTTPS is the normal transport, and plain HTTP needs explicit trusted-LAN development opt-in. The CLI does not follow redirects with the credential, log private response payloads, or fall back to Sol/a target if confirmed coordinates are missing.

The HTTP request takes a current snapshot at invocation; the query does not continually move its center while SQL executes. Source observation time, receipt time, their ages/status and the location sequence appear in `center_context`. Unknown/future timestamps are labeled rather than converted into a false fresh age. Old confirmed location is accepted by policy with its age visible.

## Read the coverage before interpreting an empty result

The database currently contains a small public sample, not a complete catalog around every place the commander may travel. Moving away from the sampled reference can correctly produce zero results. That is not evidence that the surrounding systems have no Polonium.

`coverage` remains partial and reports:

- Retained systems and systems with body observations inside the requested exact sphere.
- Public source provenance and declared completion metadata, capped with a truncation indicator; private selection labels/centers/radii are excluded.
- Known source-body observation-time bounds.
- Source-tier retained-state counts and the consistent catalog generation.
- An empty-result reason distinguishing no retained systems, no retained body observations, or no matching retained material bodies.

Declared extraction scope and successful source EOF do not establish complete galaxy knowledge. Results still describe planetary composition, not confirmed farming sites, expected yield, travel time or a jump route.

Source-system field coverage now distinguishes unhydrated, partial, complete and
evicted tiers. Complete rows certify only their declared source/system fields.
They do not establish a complete sphere by union. An empty material query with
evicted composition reports that missing detail explicitly. Source observation
time remains independent of import, coverage completion and rehydration time.

The catalog search remains a repeatable-read, read-only SQL transaction. Fetching a private center does not insert it into public system identities/coordinates. The optional PostgreSQL [private journal mirror](PRIVATE-JOURNAL-PROJECTION.md) is a separate workflow; this CLI's API mode does not read raw SQL journal facts or require that mirror to be enabled.

## Integration coverage

`cargo test -p edd-mcp-server --test commander_catalog -- --ignored` builds an
isolated synthetic setup with the real journal server, catalog CLI and MCP
binary. Build the `eddington` binary first as described
in [Rust verification](RUST-VERIFICATION.md). The proof checks an old confirmed
location with recent receipt, ignored planned target, newly confirmed movement,
explicit partial/empty coverage, missing/explicit centers, separate credentials
and private API/catalog unavailability. It never reads live journal archives or
emits audio.
