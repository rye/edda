# Extracted crate boundaries

Shared seams are implemented in separate workspace crates. Existing component
entry points retain compatibility reexports where callers already use them.
Each component continues to own its SQL, authorization and operational policy.

| Crate | Owns | Principal consumers |
|---|---|---|
| [edd-galaxy-model](../edd-galaxy-model/Cargo.toml) | Eddington's own types for the galaxy: system addresses, generated names, vocabularies, and one report that Spansh records and EDDN messages are read into. No storage | Galaxy store |
| [edd-galaxy-store](../edd-galaxy-store/Cargo.toml) | The typed `galaxy` schema: its installation, the first load of a complete dump, and the only writer that merges reports into it | Its own command; galaxy sync, which follows both sources; see [galaxy storage](design/GALAXY-STORAGE.md) |
| [edd-galaxy-search](../edd-galaxy-search/Cargo.toml) | Searches and reads in the typed `galaxy` schema. It never writes | The API routes and, for the types of requests, the MCP server; see the [search guide](GALAXY-SEARCH.md) |
| [edd-accounts](../edd-accounts/Cargo.toml) | People who sign in to the dashboard: their passkeys, sessions and enrollment links, and the `/v1/account` routes | Ingest API; its own command; see [accounts](ACCOUNTS.md) |
| [edd-pg-session](../edd-pg-session/Cargo.toml) | Read-only PostgreSQL backend/virtual-transaction checks for idle-only and SQLx-owned-or-idle composition; error descriptions without private text | Commander, runtime, ingestion, catalog, cache, search, ingest API, cache controller |
| [edd-prepared-source](../edd-prepared-source/Cargo.toml) | Prepared manifest/JSONL format, bounded readers/inspection, hashes, revision compatibility and encoding | Importer, ingestion, catalog |
| [edd-commander-state](../edd-commander-state/Cargo.toml) | One `Commander` that journal events update, the `Journal` that owns the position it was read to, parser/reducer versions and the bounded checkpoint codec | Commander; existing API imports through commander |
| [edd-journal-archive](../edd-journal-archive/Cargo.toml) | Stored-record/batch values, versioned format, capped codecs, canonical artifact filenames and generic bounded reads | Commander state, commander storage, ingest API, optional private mirror |
| [edd-controller](../edd-controller/Cargo.toml) | Generic bounded command mailbox, waiting or fail-fast admission, and individually typed replies | EDDN capture controller and SQL commander writer |
| [edd-http](../edd-http/Cargo.toml) | Explicit TCP bind, optional direct TLS and bounded HTTP/1 connection/header/shutdown mechanics | Ingest API and MCP HTTP server |
| [edd-reader-client](../edd-reader-client/Cargo.toml) | Private-reader URL validation, bounded bearer-file loading and redirect-free HTTP client builder | Catalog CLI, MCP server and events client |

```mermaid
flowchart TD
  Runtime[Runtime] --> PG[PostgreSQL session guards]
  Ingestion[Ingestion] --> PG
  Catalog[Catalog] --> PG
  Cache[Cache] --> PG
  Search[Search] --> PG
  Commander[Commander storage/recovery] --> PG
  Ingestion --> Prepared[Prepared-source format]
  Catalog --> Prepared
  Importer[Importer] --> Prepared
  Commander --> State[Commander state]
  Commander --> Archive[Journal archive format]
  State --> Archive
  Mirror[Optional private mirror] --> Archive
  API[Ingest API] --> Archive
  Capture[EDDN capture] --> Control[Bounded controller transport]
  API --> Control
  API --> HTTP[HTTP serving]
  MCP[MCP server] --> HTTP
```

The archive crate uses generic `Read` inputs; callers choose files, permissions,
locks, physical authority and publication/recovery order. It has no database or
game parser dependency. The state crate has no SQL, HTTP, runtime or filesystem
authority. The thin Windows collector still depends only on its transport and
file primitives; these server-side extractions add no server requirements to it.

Session helpers set no timeouts, GUCs, advisory locks or role policy. Those stay
with the owning workflows. Independent review reproduced an extraction error
where renewable acquisition lost its one-second idle-probe timeout. The
ingestion-owned bound was restored and an owned-cluster lock-contention
regression verifies both creation and renewal refuse promptly without changing
the reservation/observation.

Prepared-source SQL registration stays in ingestion; catalog identity/tier and
public manifest privacy checks remain independent SQL boundaries. Provider
normalization remains in `edd-sources`. BroadScan retains its capped producer
serializer and frozen execution/admission logic. See
[prepared-source format](PREPARED-SOURCE-FORMAT.md).

Application HTTP routers retain bearer audiences, Host/Origin checks, request
body policy and worker permits that survive request cancellation. The shared
server preserves the different ingest/MCP connection limits, lifetimes and
shutdown policies. See [HTTP serving](HTTP-SERVING.md).

The controller transport does not choose command or lifecycle states, spawn a
worker, or own shutdown policy. Capture maintains a latest-state watch and
waits for control admission; the commander writer refuses a full queue and
keeps readiness, availability and persistence permits local. A queued command
is not canceled by an abandoned reply. Components define whether a reply
means acceptance or completed work.

## Compatibility evidence

The application refactoring keeps these crates and adds module boundaries rather
than another layer of packages:

- Ingestion's binary calls a library startup entry point. `application` owns
  authority selection, receipt/read operations and readiness; `routes` owns
  HTTP/SSE translation. `legacy` and `sql_backend` retain their independent
  durability/recovery algorithms. Worker permits live in `work` and survive
  request cancellation. Application failures carry safe categories/codes; only
  the route adapter maps them to HTTP. Legacy store conflict/restart failures
  are downcast by type, never classified from diagnostic text.
- The ingest API's `database` module holds its SQL, connection pools and login
  checks. Each type there is one database as one login sees it: `GalaxyReader`,
  `DashboardDatabase` and `CommanderDatabase`. Their functions return plain
  values, and routes turn `Cause` into an HTTP response. The queries that several
  crates share stay in `edd-galaxy-search`.
- The galaxy sync's `database` module holds its SQL: the maintenance lease, import
  progress, explorer tiles and what the query performance collector reads and
  stores. Merging into the `galaxy` tables stays in `edd-galaxy-store`. Callers
  tell database failures apart by its `Cause`.
- `event_presentation` builds events/snapshots without publishing them. Legacy
  and SQL callers retain their existing replay cutoffs, commit ordering and
  differing incomplete-snapshot fields. Shared private read dispatch avoids
  cloning the legacy projection out of its bounded worker; typed context and
  inventory envelopes preserve schema2 JSON.
- MCP has separate startup/configuration, tool handlers, argument schemas,
  private HTTP reads, event waits, safe views and search orchestration. Tool
  cancellation budgets and annotations remain in the protocol adapter.
- Search separates request/cursor and typed page/coverage/center evidence from
  its PostgreSQL adapter. Rows, generation and coverage still share a read
  transaction. Existing JSON APIs remain compatibility adapters. Only typed
  continuation errors are exposed by MCP; database diagnostics remain withheld.
- Cache storage is grouped into policy, interest, demand, controller and
  retention workflows. Resource observations and acquisition/renewal are
  separate ingestion modules. Each existing transaction remains with its owner.
  Importer preparation and immutable publication are separate modules.
- Collector persistence, rejection recovery, opaque capture and receipt delivery
  are separate modules with the same public API. Runtime parser-upgrade CLI
  parsing is separate from authorized operator operations.

`scripts/verify.py` checks package dependency rules and exposes the verification
lanes documented in [Rust verification](RUST-VERIFICATION.md). These changes do
not alter migration SQL, persisted versions, privileges, TLS modes or deployment.

Archive proofs cover direct and historical Value-based batch byte ordering,
opaque NUL/CRLF content, unsigned values, strict versus compatible top-level
extension fields, 256-record decoding and limit-plus-one reads. State proofs
cover legacy checkpoint bytes/hashes, unknown-field refusal, inventory counts
and encoder/decoder bounds. Existing archive, receipt/retry, process-crash,
backup/rebind and five-cycle lifecycle recovery tests run through the extracted
types and existing public reexports.

```sh
cargo test --workspace --offline
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test -p edd-runtime --test operator_transaction_review --test acquisition_renewal_review --test commander_online --test commander_online_review --test backup_rebind --test backup_lifecycle -- --include-ignored
cargo test -p edd-catalog -p edd-ingestion -p edd-cache -p edd-search --tests -- --include-ignored
cargo test -p edd-ingest-api --test credential_audiences --test ingress --test journal_process --test sql_process -- --include-ignored
cargo test -p edd-mcp-server --test http_transport -- --include-ignored
```

These changes introduce no new schema migration, live credential, backend
selection or service activation. The separate optional lifecycle migration30
and EDSM revision3 retain their own acceptance records. The Windows build
environment still lacks a Windows target and linker; no collector executable
or deployment package has been claimed. See
[Windows build evidence](WINDOWS-COLLECTOR-BUILD.md).
