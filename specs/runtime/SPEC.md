# Runtime, deployment and operational boundary

Status: shared `edda-runtime` now composes checksummed migrations, scoped SQL
owners/capabilities and restricted cache/importer startup. Real-login isolation,
leased public merge, controller/worker process recovery, bounded local-volume
resource admission and isolated database restart/crash proofs pass. Private
commander SQL authority now has explicit-only bounded receipt/async API and
quarantined backup/physical-rebind proofs. Scoped SQL login enrollment is a
separate Rust operator action. Representative resource pressure, credential
handover/rotation, deployment and complete backup/restore acceptance remain
unfinished. The combined warm workload and optional MCP HTTP
readiness now have isolated process acceptance. See
[service roles](../../docs/SERVICE-ROLES.md). The remaining
sections are the full contract, not a claim of completed deployment.

## Process layout and names

```text
edda/
  Cargo.toml
  crates/
    edda-domain/  edda-catalog/  edda-sources/  edda-prepared-source/
    edda-ingestion/  edda-cache/  edda-journal-protocol/
    edda-journal-archive/  edda-commander-state/  edda-commander/
    edda-search/  edda-pg-session/  edda-http/  edda-runtime/
  apps/
    edda-importer/  edda-cache-controller/  edda-collector/
    edda-ingest-api/  edda-mcp-server/
  migrations/
  fixtures/
  specs/<component>/SPEC.md
```

This shows selected current workspace packages, not a complete inventory or a
deployment activation. Shared format, state, session and HTTP crates add no
independent service or credential. Owning components retain SQL, authorization,
timeouts, locks and publication policy; see the
[crate boundary map](../../docs/CRATE-BOUNDARIES.md). Initial deployment runs
server components on the user’s laptop and accepts connections over the local
area network; public Internet exposure and remote-client tunnels are outside the
initial hosting plan. Keep endpoint authentication even on LAN.

The five binaries deploy independently; all server processes may share a Linux host and PostgreSQL. The collector is a thin Windows user process and can run on the game PC while PostgreSQL, import/preparation, cache controller, ingestion API and MCP run on another machine. It requires only the journal directory, bounded local raw-line spool/checkpoints and outbound HTTPS; never dumps, spatial archives, PostgreSQL or server-side binaries. Ingestion API and MCP remain separate processes even on one machine. No Kubernetes, message broker or per-component database is required.

## SQL ownership and credentials

A single migration order records component ownership and cross-component references explicitly. Catalog, private commander, ingestion jobs and cache policy/demand use logical schemas or equivalently restricted relations. SQL repositories remain inside owning components. Cross-owner transactions are explicit ports, not permission to write arbitrary tables.

| Principal | Allowed capability |
|---|---|
| Migrator | Schema/role changes; unavailable to request handlers |
| Importer | Artifact/job/staging writes and catalog mutation ports |
| Ingest API | Private event/state/enrollment/interest writes; catalog identity lookup only |
| Cache controller | Policy/demand writes, job admission and bounded catalog detail eviction; no permanent identity deletion |
| MCP | Restricted public reads and configured-commander private views; no SQL demand writes |
| Windows collector | HTTPS raw-journal transport scope only; no DB credentials |
| Developer analytics | Restricted read-only views; admin access separately configured |

Database grants, restricted functions/views and component ports must enforce protected identity and private-data boundaries. A shared host does not justify shared superuser credentials. Cross-owner protected mutations may use narrowly granted functions; security-definer functions require fixed search path and explicit argument checks.

## Communications and failure isolation

Collector connects outbound to HTTPS ingestion; no server connection back to Windows. MCP uses a private authenticated demand endpoint on cache controller; bind it to loopback/private network, with an independent credential even on one host. Controller/importer coordinate through durable SQL jobs. Controller observes persisted commander-interest revisions, so lost in-memory notifications cannot lose a location update.

Provide minimal `/health/live` and `/health/ready` per network service. Readiness checks local required dependencies; MCP can be ready for queries while demand admission is degraded. Expose authenticated catalog status separately from operator-only queue/storage/retention diagnostics. Importer is an operator CLI/worker, not an unrestricted public HTTP job launcher.

## Budgets and operations

Target laptop operation with 8–16 GB RAM available to Edda as a whole, including its PostgreSQL use. This is Edda’s allowance, not total machine memory or a per-process allowance. The game may run alongside the Windows collector; collector overhead must remain bounded. The collector/server split is a first-class deployment: the game PC does not need the server memory allowance, database or source preparation workload. Account for PostgreSQL shared/per-query memory, application heaps, decompression workers and concurrent jobs together. Use bounded concurrency, disk-backed indexes and backpressure rather than requiring the source/index in RAM. Configure independent memory, CPU, pool/concurrency, staging and disk/WAL budgets. Heavy imports cannot consume every connection needed by journal ingestion or search. Freeze and log policy/config versions without logging secrets. Secret values use OS/environment secret facilities and never repository fixtures.

The approximate database budget is 32–64 GB; count heap and indexes together and establish WAL/temporary-build headroom before filling it. Extra disk for raw dumps and preparation is flexible, separately from the database budget, but should remain reasonable: prefer streaming, avoid redundant full copies, clean up obsolete staging, and measure whether retained source or geographic blocks provide enough value to justify their size. Estimate source, staging and temporary requirements and check actual free space before starting; this preference is not a promise of physically unlimited storage. Plan separate capacity for source spool, database heap/indexes, WAL, temporary index builds and backups. Full galaxy source sizes in the legacy document are historical planning inputs, not current measurements. Prototype representative small datasets before full-dataset work. Establish bytes/system/body/material and import throughput before choosing storage scale; do not assume a galaxy-wide coordinate catalog fits the database budget. Operator-scheduled initial preparation may take hours. “Preparation” means source parsing and building the database/indexed source representation used by later queries. Back up permanent identities, retained catalog, provenance, commander state and replay metadata consistently; restore and replay tests are required.

Metrics distinguish observed age, receipt lag, source-scan progress, present coverage, job source-wait, hydration demand, cache thrash and query latency. Logs redact private locations/event payloads by default. Low disk pauses acquisition/admission rather than deleting protected identities. Graceful shutdown stops new leases, completes/rolls back active transactions and leaves recoverable checkpoints.

## Deferred boundaries

Stations/markets/Powerplay, farming-site evidence, shared public/private observation promotion, paid access, aggregate multi-user demand, spatial archive and route optimization require new explicit contracts before implementation. They do not enter initial migrations through generic JSON blobs. Provider schemas/terms and protocol library versions must be verified against primary documentation during implementation; this restructuring does not claim a fresh external audit.

## Verification

Run process-level recovery checks for collector/controller/importer outages, DB restart, credential-scope violations, pool pressure, canceled queries and restore. Component acceptance criteria remain in their specs. Documentation changes need link/consistency validation; implementation tests start when implementation exists.
