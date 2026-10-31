# Core contract acceptance matrix

Audit snapshot: 25 October 2026. The contracts in [specs](../specs/README.md)
are authoritative; the historical v0.3 document does not add requirements to
this checklist. Integrated catalog/ingestion/cache/runtime/search SQL acceptance
passed through migrations 0021, including isolated PostgreSQL recovery.
Subsequent focused proofs cover bounded BroadScan 0022, explicit-only commander
0023/0024/0027, strict body-tier reconciliation 0025, Broad recovery 0026, and
quarantined physical authority rebind 0028. The optional private SQL API passes
actual HTTP/audience/cancellation/restart proofs. Two legacy and five lifecycle30
dump/restore/rebind cycles preserve raw/index/checkpoint state and subsequent
inventory deltas. Optional lifecycle30 adds bounded policy/CAS and retired payload
reclamation while retaining generation identities and hashes. Combined workload
measurement and optional authenticated MCP
HTTP/readiness also pass. Opt-in bounded Broad renewal0029 and independent
authorization/cancellation/late-acknowledgement review pass. Ordinary workspace
tests and strict workspace all-target Clippy pass after the five-crate extraction,
alongside integrated public SQL, role/API/MCP, backup/rebind and focused lifecycle
suites. Exact format/checkpoint compatibility and retained owner-level timeouts
have regression proofs. Complete representative-scale SQL acceptance remains open.
This is not a deployment claim.

The next integrated increments add strict duplicate-key rejection before raw
source JSON can lose contradictory fields (both provider normalizers at revision 4),
per-category private inventory source/receipt evidence (read schema2), and a
combined SQL API/collector/search proof through importer SIGKILL and natural
lease recovery. [Abandoned-build lifecycle31](COMMANDER-ABANDONED-BUILDS.md)
passes four focused owned tests, an independent terminal-state/snapshot review,
two actual Rust CLI tests and earlier recovery regressions, including a real
Snapshot v3 backup/quarantine-restore/rebind roundtrip.

**Verified slice** means implemented behavior with focused tests and successful
session evidence for the stated scope. **Partial** means that slice exists but
the full contract still has concrete work. **Outstanding** means no completed
implementation/acceptance evidence was found in this inspection; that is an
audit finding, not a failed runtime experiment. Production activation, supported
platform acceptance and whole-spec completion are separate from these labels.

## Contract matrix

| Contract | Current evidence | Remaining acceptance |
|---|---|---|
| Domain IDs, units, missingness — **Partial** | [Values](../crates/edda-domain/src/values.rs) tests unsigned string addresses, invalid units/counts, raw keys and distinct unknown/absent values; [body-tree validation](../crates/edda-domain/src/body_tree.rs). No infrastructure dependencies in [manifest](../crates/edda-domain/Cargo.toml). [Inventory schema2](INVENTORY-PROVENANCE.md) now preserves category-specific source/receipt evidence, decimal-string sequence fields and unknown freshness through actual API/MCP/restart paths. | Context/body [read schema 2](PRIVATE-READ-CONTRACTS.md) now adds validated source clocks and scoped decimal-string identities, with actual API/MCP/SQL-restart acceptance. Version1 per-body receipt metadata now persists independently for each evidence event through API/MCP/restart; an explicit [source-age read policy](PRIVATE-FRESHNESS.md) now computes per-category/per-event staleness without changing completeness; legacy missing evidence stays unknown. |
| Catalog identity, aliases and tree integrity — **Verified slice** | [Integrity](../crates/edda-catalog/tests/integrity.rs), [identity](../crates/edda-catalog/tests/identity.rs), [quarantine](../crates/edda-catalog/tests/quarantine.rs): exact provider aliases, ambiguity, unsigned identity, unresolved recovery, same-system parents/cycles and rollback. Compact body identities survive detail deletion. | Preserve these invariants through restricted importer ports and subsequent larger batches. No fuzzy name merge or private-to-public promotion is authorized. |
| Catalog reconciliation — **Partial** | Projection/identity tests verify active parser, snapshot/family and whole-observation ordering. [Migration 0025](BODY-RECONCILIATION.md) fixes hidden retained composition only between equivalent observations with equal original pre-tier body proofs. Owner/restricted-role, both-order, unknown/empty, eviction/rehydration and legacy upgrade fencing proofs pass; the 50k plan still narrows naturally. | Exact per-field precedence remains explicitly open in [catalog spec](../specs/catalog/SPEC.md). This narrow equivalence policy does not implement field merging or guess discarded legacy facts. Supported provider/game-edition capability policy also needs a recorded boundary. |
| Source-relative coverage and retention — **Verified slice** | [Retention proof](../crates/edda-catalog/tests/retention.rs) covers source/tier states, overlap, failed deletion rollback, stable identities, source ages, rehydration and bounded history. [Catalog-owned SQL ports](../migrations/0012_catalog_mutation_ports.sql) recheck generation/protection. | Full region/union completeness geometry is absent; current point-source and partial results intentionally do not certify a complete 150 ly region. [Watermark selection33](CACHE-WATERMARK-SELECTION.md) now has bounded-page cost/ranking, frozen evidence, explicit guarded execution, completed-receipt retry and real quarantine-restore acceptance. Automatic execution and representative-scale resource acceptance remain separate. |
| Public provenance privacy — **Verified slice** | [Manifest privacy test](../crates/edda-catalog/tests/manifest_privacy.rs) and [SQL whitelist/CHECK](../migrations/0011_public_manifest_privacy.sql) keep selection centers, radii, labels and paths out of public source metadata. Original manifests remain private operational data. | Preserve the whitelist in new import paths and backup/export tooling. Existing operational archives are not automatically repermissioned. |
| Provider parsing and regional preparation — **Partial** | [Source contract](SOURCE-CONTRACT.md) records typed capabilities, bounded diagnostics, framing and baseline/rolling limits. Spansh3 withholds unresolved arrival units; EDSM3 validates all supplied paired IDs. [Raw revision4](SOURCE-RAW-JSON.md) now refuses duplicate decoded object keys before JSON values can hide invalid earlier IDs/materials. Scoped ordinary tests35, extraction rollback and two actual measured extraction/restricted-import revision proofs pass. Old prepared revisions retain their IDs/readability but cannot satisfy explicit revision4 work. | A malformed container aborts rather than inventing a resynchronization boundary. Existing minimum-revision policies remain explicit operator choices. [EDSM5](SOURCE-EDSM-PROVENANCE.md) now enforces public-only coordinates and explicit unknown coordinate time while preserving body updateTime; three actual revision/import proofs pass. Opt-in complete-record Spansh quarantine now preserves bounded redacted diagnostics and distinguishes verified EOF from incomplete normalization; EDSM pairs remain strict. Provider license/completeness verification and general recovery remain incomplete; larger regional acquisition is not established by the real one-system result. |
| Prepared-source durable work — **Verified slice** | [Ingestion tests](../crates/edda-ingestion/tests/durable.rs) cover immutable sources, verified EOF, bounded exact scope/tier, waits/coalescing, leases/fences/retries and atomic checkpoint rollback. [Restricted import tests](../crates/edda-runtime/tests/importer.rs), [bounds/parity proof](../crates/edda-runtime/tests/importer_bounds.rs), [commit proof](../crates/edda-runtime/tests/commit_boundary.rs) and [worker process proof](../apps/edda-importer/tests/recovery.rs) cover real-login merge, deferred constraints, forced-immediate attacks, SIGINT/kill, natural lease expiry and restart. | This remains a 64 MiB/64-system prepared-source path. Plain COMMIT is required; deadline checks inside COMMIT do not guarantee later WAL flush/client acknowledgement timing. The separate bounded BroadScan/renewal slices are accepted below; opt-in format3 Spansh complete-record quarantine now has source/prepared/importer tests. General malformed-container recovery, representative scale and pressure remain open. |
| Restricted SQL services — **Partial** | [Service-role guide](SERVICE-ROLES.md) links real-login, column/private, metadata-shadow, parameter and closed-port proofs. Bound capabilities/owners are audited independently of login inheritance; [legacy upgrades](SERVICE-UPGRADE-REVIEW.md) refuse unsafe preexisting ACLs before migration. [Commander HTTP](COMMANDER-HTTP-ACCEPTANCE.md) uses distinct restricted ingest/read/interest sessions. [Rust private enrollment](COMMANDER-ENROLLMENT.md) adds explicit profile-bound LOGIN creation without passwords/CONNECT/service activation; independent foreign-ACL/default/session reviews and actual CLI/API proofs pass. | Credential rotation/handover and deployment remain separate. Migrator credentials stay out of request handlers. Existing live roles are unchanged. |
| Broad streaming ingestion/admission/staging — **Partial** | [BroadScan](BROAD-SCAN.md) freezes policy/interest/selection/budgets, authenticates source blocks and commits bounded progress/chunks. [Renewal0029](ACQUISITION-RENEWAL.md) adds opt-in short TTL renewal within a fixed overall budget, fresh measured admission, sticky cancellation/expiry and fenced same-plan recovery. Five process/API, three blocking-worker/receiver/cancellation and seven independent boundary proofs pass; controlled post-renewal pressure retains partial progress/token and explicit zero replay succeeds. | Finite byte/row caps remain unchanged. Hours-long stress, forced physical storage failure, larger representative throughput and safe history lifecycle remain open. All public regional coverage stays partial; other acquisition commands remain finite. |
| Cache demand, interest and geographic safety — **Verified slice** | Cache SQL/HTTP/policy tests cover bounded intent, scope/auth, expiry/coalescing, pins/leases, exact guards and rehydration. [Generation adoption](../crates/edda-runtime/tests/interest_reconciliation.rs) and [pending-generation proof](../crates/edda-runtime/tests/pending_generation.rs) verify durable invalidation on unexpected authenticated generation, frozen adopted coordinates, audited CAS adoption and rollback. | No live controller/policy activation is implied. Reservations remain estimates; larger-radius policy/tuning and full resource acceptance remain open. |
| Resource watermarks and low-disk behavior — **Partial** | [Resource guide](RESOURCE-ADMISSION.md) and runtime/cache/acquisition proofs cover explicit local-volume policy, actual free space/allocation, stale/unknown refusal, high/low hysteresis, invalidation, conservative commitments and guarded dry-run planning. [Renewal review](ACQUISITION-RENEWAL-REVIEW.md) adds unchanged per-target caps/host/policy, raw-BEGIN refusal, authorization before observation, cancellation/lost-ACK safety and backup refusal of retained tokens. Default finite acquisition still rechecks publication. [Worker resource pause](COMBINED-WORKLOAD.md) keeps real SQL receipt/public reads live under bounded measured source pressure, then resumes the same worker; expiry fencing and final direct-SQL/race gates remain enforced. [Selector33](CACHE-WATERMARK-SELECTION.md) adds a bounded source-age/distance candidate page with measured logical costs, fresh resource/interest CAS, restricted ports and a saved-plan completion receipt. | Cooperative same-host/same-volume snapshots are advisory, not quotas. Continuous aggregate RSS/CPU/WAL/temp/backups, multi-volume/remote support, broad throughput and pressure recovery under combined workload remain open. No automatic eviction or live policy is enabled. |
| Material query/filter/pagination — **Verified slice** | SQL/MCP/public proofs verify geometry, unknowns, filters, unsigned IDs, stable ties and fenced cursors. Public address/name centers reject ambiguity without private API/demand calls and fence lookup-to-query generations. Natural GiST plans project only candidates. [Hydration status](HYDRATION-STATUS.md) adds an optional principal-bound read of bounded receipt/job states, preserving coverage on auth/outage/timeout and mutating no intent. | Region completeness remains partial. A receipt's processed state is independent of retained public coverage and freshness. Larger-history counts/latency remain measurements to expand. |
| Query/source resource measurements — **Partial** | [Storage](STORAGE-MEASUREMENTS.md), material and 50,008-position plan samples measure retained/query costs. [Combined workloads](COMBINED-WORKLOAD.md) now cover both legacy and optional SQL authority: journal receipt, private reader/minimum-interest queries and public searches overlap active restricted imports. The SQL sample completes 16 jobs/322 receipts/127 searches, with 22.87 ms search p95 and 278,609,920 bytes sampled summed RSS. Both verify cleanup before publishing bounded aggregate CPU/WAL/storage artifacts. | Expand cold/scattered I/O, retained histories, pressure/temp/backup headroom and representative throughput. Sampled summed RSS can double-count shared pages and miss peaks. Separate warm runs are not a controlled performance comparison or proof of galaxy-wide fit, quotas or SLA. |
| Private raw receipt, order and reducer — **Verified slice** | [Ingest API tests](../apps/edda-ingest-api/src/tests.rs) include `raw_receipt_survives_restart_and_replay_deduplicates`, gaps/targets, snapshots/deltas, unknown/malformed/conflicts, uncertain commit and corrupt archive handling. [Real binary journal proof](../apps/edda-ingest-api/tests/journal_process.rs) covers raw bytes, offline spool, restart, duplicate delta, partial lines and event privacy. Minimum location/interest comes from the same durable prefix. | This is filesystem-authoritative single-commander state, not the complete commander persistence/deployment contract. See the next rows. |
| Journal HTTP work and async liveness — **Verified slice** | [API HTTP bounds](API-HTTP-BOUNDS.md) cover pre-body authentication, slow input deadlines, finite physical connections and worker-owned upload permits. Independent negative-control cancellation and single-thread read-pressure proofs verify four bounded legacy read workers, responsive liveness/timers, retained capacity after timeout/abort and recovery. Actual audience, ingress and journal/SSE restart tests pass. | Network drain is not a hard filesystem/process deadline. TLS deployment, OS quotas, Windows and larger pressure/latency acceptance remain separate. Preserve these bounds through SQL-mode integration. |
| Private persistence, replay generations and scale — **Partial** | Filesystem raw is the sole content authority; the optional raw SQL mirror is nonauthoritative. [Optional commander SQL API](COMMANDER-CHECKPOINTS.md) adds bounded disk metadata/checkpoints/extents, exact receipt retry, one recoverable SQL/FS intent, independent hash/reducer ticks and separate scoped pools. Five receipt-process and seven physical-rebind crash windows, actual HTTP cancellation/outage/restart and [two legacy restore cycles](../crates/edda-runtime/tests/backup_rebind.rs) pass. [Lifecycle30](COMMANDER-CHECKPOINT-LIFECYCLE.md) bounds resident payloads/metadata with protected retired-payload reclamation. [Lifecycle31](COMMANDER-ABANDONED-BUILDS.md) adds reviewed terminal aborts of empty/partial builds without deleting identities or raw facts; owned SQL, independent metadata attacks, actual CLI and Snapshot v3 restore/rebind proofs pass. | [Copied-history SQL/HTTP acceptance](JOURNAL-SQL-REPLAY.md) now covers 33,369 records, exact raw identities, full checkpoint parity and API crash/restart within existing bounds. Default Store still retains history-sized maps/replays; SQL mode requires explicit setup. Raw capacity/retention policy, collector handover, physical disk reclamation, million-record/platform/at-rest and corrected-parser deployment acceptance remain open. |
| Private credentials/enrollment — **Partial** | Configured collector/stream and all private views are bound server-side. HTTP audience and actual SQL API process proofs separate collector, private-reader and minimum-interest access; minimum-interest SQL cannot read context/raw. [Explicit SQL login enrollment](COMMANDER-ENROLLMENT.md) checks profile/owner/capability boundaries without handling authentication secrets or changing CONNECT. Startup requires distinct bounded HTTP secrets; legacy sharing stays explicit loopback-only. | [Bounded HTTP bearer overlap](HTTP-CREDENTIAL-ROTATION.md) now supports audience-specific previous credentials, absolute/monotonic expiry and old SSE closure without changing enrollment. Explicit collector handover/reconciliation, database-password rotation and OS credential integration remain open. No live credential split or restart occurred. Token files are not OS credential-store integration; Windows ACL/at-rest deployment controls need acceptance. |
| Thin collector and transport wire — **Partial** | Transport/rejection proofs cover exact opaque lines, cursors, IDs, bounded spool, safe retry and auth. [Outage process tests](../apps/edda-collector/tests/outage_recovery.rs) add a full 2 MiB escaped spool, controlled outage, kill/restart, missing-source captured-prefix delivery and restored-tail recovery with no acknowledged reupload. Empty matching receipts retry safely; missing files emit bounded count-only warnings. All 33 collector local/process/TLS cases pass, including durable offline pause/resume and bounded regular credential-file refusal. [Actual collector SQL history](JOURNAL-SQL-REPLAY.md) additionally verifies 33,369 copied records, exact raw/checkpoint fidelity and no reupload after collector/API restart. | Validate Windows crash/power-loss/ACL behavior, multi-hour outages, full-history throughput and gameplay CPU/RAM/lag. Uncaptured deleted bytes cannot be recovered from the spool; count-only source absence now persists across restart and reappearance ([recovery](COLLECTOR-RECOVERY.md)); explicit source-loss resolution remains open. Observed empty/partial truncations now survive restart and force a new generation only with a captured record; middle-only rewrites between scans remain undetected. Checkpoints still grow with file history. No implicit stream handover or pruning occurs. |
| Events/exploration client — **Verified slice** | [Hub](../crates/edda-events/src/lib.rs), [exploration](../crates/edda-exploration/src/lib.rs), [narration](../crates/edda-event-narration/src/lib.rs), [client](../apps/edda-events-client/src/main.rs), [audio](../apps/edda-events-client/src/audio.rs) and the real-binary journal proof cover bounded live-only fanout, lag/snapshots, source age, suppression/retraction, private summaries and mocked audio cancellation. | SSE is intentionally live-only, not durable accounting/replay. Audible device playback and Windows presentation are separate platform checks; automatic ChatGPT voice reactions are outside this core loop. No missing feature should be filled with an implicit public/private promotion or activity engine. |
| Local MCP and bounded demand side effect — **Verified slice** | [Hydration protocol proof](../apps/edda-mcp-server/tests/hydration.rs), reader-scope and query proofs cover discovered tools, read-only SQL, separate HTTP demand credential, scope binding, rate/budget failure, outage/timeout, opt-out and cancellation. Nine-second query plus one-second demand sub-budget; successful results survive demand failure. | This does not complete remote MCP deployment or all runtime cancellation/pool-pressure tests. A canceled request can have already admitted durable intent; cancellation is not a promise to undo a committed side effect. |
| Protected transport/readiness — **Partial** | Default MCP stays stdio. [Optional HTTP](MCP-HTTP.md) uses official stateless transport, distinct static inbound bearer/fixed scope, loopback proxy backend, exact Host/Origin and bounded connection/body/deadline capacity. Actual-process proofs cover rejection/privacy, disconnect, effective hostile proxies and public readiness through owned PostgreSQL stop/restart while private API/demand are offline. | No TLS proxy/certificate/LAN ingress or external MCP client was deployed. Compatible selected-client authentication/discovery, credential rotation and platform acceptance remain separate. [Direct TLS](DIRECT-TLS.md) is also implemented for ingestion/MCP, with collector CA support and synthetic transport proofs; deployment remains separate. Cache binds loopback. No tunnel/public ingress is required. |
| Shutdown, restart and failure isolation — **Partial** | Controller/importer/journal process proofs cover owned-child SIGINT/kill/restart. [Isolated database recovery](../crates/edda-runtime/tests/database_recovery.rs) adds private-Unix PostgreSQL restart/crash, stable IDs/checkpoints, canceled-import rollback, bounded-pool exhaustion/reuse and natural lease expiry/new fence. [Combined importer-crash proof](COMBINED-WORKLOAD.md) keeps actual SQL API journal receipt/public queries live before and after SIGKILL and through recovery; two attempts publish one public generation, preserving exactly 22 private raw facts and 20 material units with verified cleanup. | The [owned extractor EFBIG proof](COMBINED-WORKLOAD.md) now preserves receipt/reads and retained commitment through a real output-write error and explicit successful retry. [Native PostgreSQL temp-limit recovery](COMBINED-WORKLOAD.md) now verifies a controlled checkpoint spill failure, complete rollback, continued receipt/reads and normal same-worker retry under the fixture quota. Expand concurrent pressure/storage-failure recovery across the whole restricted pipeline and representative imports. These controlled samples do not prove every failure point, throughput isolation, Windows or power-loss behavior. |
| Consistent backup/restore — **Partial** | [Offline recovery](BACKUP-RESTORE.md) and [Broad recovery 0026](BACKUP-BROAD-RECOVERY.md) preserve ACLs/owners/RLS, receipts/fences, frozen progress and catalog25 evidence. [Commander format3](BACKUP-COMMANDER-RECOVERY.md) audits exact raw/index/extent/checkpoint state under one exported snapshot, restores ten inert roles into CONNECT-closed quarantine, then requires a separate physical rebind. Two legacy cycles, [five lifecycle30 cycles](BACKUP-CHECKPOINT-LIFECYCLE.md) and the [lifecycle31 Snapshot v3 roundtrip](COMMANDER-ABANDONED-BUILDS.md) preserve exact deltas and terminal metadata with bounded resident payloads. Snapshot versions 1/2 retain their encodings; version 3 adds aborted-generation counts and a separate digest domain. [Transaction integrity](../crates/edda-runtime/tests/operator_transaction_review.rs) and the [public transaction proof](../crates/edda-runtime/tests/public_transactions.rs) protect manual caller transactions and typed savepoint composition. | Trusted local bundles only: pg_restore executes stored SQL and hashes are not authenticity. No credentials/services activate automatically. Default source LOGIN CONNECT refusal remains; [explicit format4 capture](BACKUP-SERVICE-CONNECT.md) audits a bounded profile-bound list and excludes only nondelegating source CONNECT grants without restoring logins or access. [Copied-history recovery](JOURNAL-SQL-REPLAY.md) now verifies the real collector through all 33,369 records, exact checkpoint/raw bytes and transport identities, closed roles, quarantine/rebind and one post-restore delta. Million-record/WAL/Windows restore acceptance remains open. |
| Rust maintenance — **Verified slice** | [Rust verification parity](RUST-VERIFICATION.md) covers journal, private projection, catalog and MCP harness replacements, including explicit live read modes. [Local maintenance](LOCAL-MAINTENANCE.md) replaces token creation/private reads; [Rust local launch](LOCAL-LAUNCH.md) owns companion configuration/exec with three inert process proofs. Core Python/standalone SQL scripts were retired; shell host paths delegate to Rust. | Complete target-platform maintenance acceptance; cloud prototype scripts stay outside this loop. Unix process behavior does not establish Windows signal/device behavior. |
| Shared crate boundaries — **Verified slice** | [Five extracted crates](CRATE-BOUNDARIES.md) isolate PostgreSQL session guards, prepared-source format, pure commander state, journal archive codecs and bounded HTTP serving. Exact-byte/hash, socket, SQL, process and recovery proofs pass through the reexports. The production graph is acyclic; collector dependencies remain thin. | Preserve component-owned authorization, timeouts, SQL and filesystem authority. These refactors do not establish a Windows release artifact or change live deployment. |

[Companion format5 recovery](BACKUP-COMPANION-RECOVERY.md) additionally preserves
latest-file and immutable market-history authority with exact payload/receipt
bytes, independent digests and existing composite bounds. The actual collector
proof covers 1,033 generated records and all 33,369 copied records through
format5 closed restore/rebind with exact companion envelopes and one delta
applied once. Backup acceptance stays partial.

## Dependency order for the next increments

1. **Integrate the current parallel increments.** Re-run combined SQL, real-login,
   ordinary workspace and process acceptance after BroadScan, commander, catalog
   reconciliation and reader/startup audits settle. Preserve direct-SQL and
   deferred-commit denial proofs while adding further ports.
2. **Extend the combined resource sample before broad operation.** Expand
   RSS/CPU/throughput and WAL/temp/backup headroom under representative work. Retain
   dry-run-first guarded planning and no-eligible-detail safety. Avoid expanding
   from samples merely by raising row/byte caps.
3. **Extend the bounded broad source path.** Preserve the accepted optional
   renewal and backup-safe frozen-progress review; extend storage/crash
   acceptance, hours-long stress and larger throughput samples
   without weakening source authentication, bounded staging or partial-coverage
   semantics. Keep searches source-waiting when
   accessible bounded bytes do not exist.
4. **Extend commander lifecycle and credential separation.** Preserve the
   accepted optional bounded receipt/async API and quarantined recovery paths;
   preserve lifecycle30/31's retired-payload and abandoned-build policies; add
   stream handover and credential rotation. Distinct
   collector/private-reader/interest SQL and HTTP audiences
   now have process acceptance; preserve that separation.
   Test corrected-parser activation and snapshot/delta order through recovery.
5. **Complete integration and recovery acceptance.** Implement/test protected LAN
   transport and the selected MCP client authentication path, readiness/dependency
   recovery, concurrent pool pressure, database restart and consistent isolated
   backup/restore. Production credential enrollment/deployment remains separate
   from reversible local implementation while the user cannot approve prompts.
6. **Retire legacy maintenance and verify target platforms.** Finish Rust harness
   parity, then Windows crash/power-loss/outage/performance acceptance and any
   separately selected audible-device check. A missing external device or account
   setup does not block independent local work on the earlier items.

Per-field reconciliation and source capability/schema policy can progress in
parallel, but their versioned decisions and tests must land before declaring the
full catalog/ingestion contract accepted. Search center selectors, authenticated
demand-status reads and larger-history summary costs remain bounded independent
query increments.

## Remaining script inventory

The core Python verification/read/token scripts now have Rust replacements;
[RUST-VERIFICATION.md](RUST-VERIFICATION.md) records assertion parity, artifacts
and explicit optional live commands. Remaining compatibility scripts:

- `start-mcp-bridge.sh` and `start-events-client.sh` are now minimal compatibility
  delegates to [Rust local launch](LOCAL-LAUNCH.md). Their configuration/process
  behavior is Rust-owned; existing host paths remain usable. SQL reader setup is
  retired in favor of checked Rust `configure-reader`.

The separate cloud/voice prototype retains `configure-cloud-tunnel.py`,
`edda-cloud-events.py`, `check-cloud-events.py`, `start-cloud-events.sh` and
`start-cloud-tunnel.sh`. They are outside this core implementation loop; their
eventual Rust migration is not authorization to resume voice experiments,
rotate live secrets, publish integrations or change external access.

## Explicitly excluded or design-only scope

The current contracts defer stations/markets/Powerplay, farming-site evidence,
trading conversions, public promotion of private scans, paid/multi-user demand,
EDDN/future enrichment adapters, route optimization and generic analytics tools.
Status/NavRoute companion files need a new file-kind contract. Activity-aware
POI intent, plan/resume notes, species/value prediction, Windows overlays and
automatic ChatGPT voice response are future/design work rather than missing
steps in this milestone.

Indexed original-gzip sidecars versus geographically compressed shards are an
unselected measurement-driven proposal. The required behavior is bounded
accessible hydration and source waits; no particular archive design or second
full retained copy is mandated. Changing that choice requires measured storage,
locality/read amplification, preparation and recovery evidence, not a query-triggered
full scan. Performance values inherited from v0.3 remain proposals until measured
under a representative workload.

The full goal remains open. Use the [session handoff](SESSION-HANDOFF.md) for the
current live-state checkpoint and integrated test results; this matrix does not
authorize production activation or replace that checkpoint.
