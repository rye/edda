# Edda maintainability and refactoring plan

Initial assessment: 25 October 2026. Rechecked and implemented against the working tree on 26 October 2026. The checkpoint below records completed work; the original assessment and proposed passes follow as historical rationale. This document does not replace the component specifications.

Edda already has a sound component model and unusually substantial recovery and privilege tests. The best next investment is to make its application boundaries easier to work within: separate ingestion workflows from HTTP and storage selection, separate MCP use cases from protocol presentation, and make important internal results typed. Preserve the existing SQL capability ports and transaction boundaries. Start with modules inside current packages; create new crates only when a dependency boundary or an independent consumer justifies them.

## Implementation checkpoint

Implemented on 26 October 2026:

- Added `scripts/verify.py` with Cargo dependency checks and explicit fast,
  process, PostgreSQL and manual-platform lanes. Added an owned-cluster runner
  for existing host-oriented `TestDatabase` fixtures. Fixed quarantine fixture
  names to use UUIDs rather than a process/time collision risk. A source snapshot
  was saved before editing; no initial Git commit was created or unrelated files
  staged in this still-untracked checkout.
- Ingestion now has a library composition root and thin binary, with separate
  configuration, credentials, legacy authority, application operations, routes,
  failures, work permits, event presentation and read models. Handlers no longer
  select SQL versus filesystem storage. SQL returns application failures rather
  than Axum responses; legacy conflict/restart classification uses typed errors.
  Context/body/inventory/opportunity reads share one authority/offload boundary.
- Both authorities use the same pure event/snapshot builders. Their startup
  cutoffs, reduction versions, commit ordering, oversized-frame handling and
  legacy-versus-SQL incomplete-snapshot fields remain caller-owned.
- MCP now has a library and thin binary, separate startup/configuration,
  argument schemas, tools, private HTTP client operations, event waits, safe
  projections and search orchestration. Cancellation budgets remain in tools;
  unknown upstream fields still pass through explicit allowlists.
- Search has typed material page/coverage results and validated public-center
  evidence, with PostgreSQL in its own adapter module. Existing JSON entry points
  remain compatibility adapters. MCP exposes only typed continuation errors;
  it no longer classifies database errors by diagnostic prefixes. Context and
  inventory read envelopes are typed while preserving schema2 serialization.
- Cache storage is divided into policy, interest, demand, controller and
  retention modules. Ingestion resource observations and acquisition/renewal
  are separate. Importer preparation and owned immutable publication are
  separate. Collector persistence, rejection recovery, capture and delivery are
  separate modules. Runtime parser-upgrade CLI parsing is separate from the
  authorized operations it invokes.
- Updated architecture/verification documentation and stale TLS/quarantine
  status claims. Migration SQL, persisted versions, service credentials and
  running deployments were not changed.

Validation completed after implementation:

- Dependency-boundary checks, strict workspace/all-target Clippy, and the default
  workspace suite passed: 223 tests passed, zero failed, 199 ignored.
- The process lane passed all 30 selected tests, including SQL authority,
  credentials, TLS, collector recovery and MCP transport checks.
- The PostgreSQL recovery/workflow selection passed 52 tests. Additional owned
  cluster runs passed five search/center/spatial tests, ten cache tests, and eight
  synthetic MCP search, reader-scope, privacy and hydration tests. These counts
  describe test invocations, not additional unique tests beyond the default suite.
- MCP `catalog_protocol` requires a retained local sample and `edda-dev`; an
  initial private-cluster invocation failed because those prerequisites were
  absent. It is now explicitly excluded from automated lanes and documented as
  a separate live-sample check. Manual deployment/platform acceptance remains
  outside these results.

The remaining ideas below are conditional follow-ups, not prerequisites added to
this implementation: no new query-service crate until a real second consumer
needs its exact use case; no wholesale typing of raw or extensible JSON; no
generic backup/lifecycle framework; no unification of filesystem primitives with
different durability guarantees; no cloud-prototype port or SSE-parser merger
without a concrete product change. The event client and cloud prototype remain
unchanged. The initial Git commit remains a repository-publication decision.

See [crate boundaries](CRATE-BOUNDARIES.md) for the resulting owners and
[verification lanes](RUST-VERIFICATION.md#refactoring-verification-lanes) for
reproduction. The assessment and pass descriptions below retain the rationale
and compatibility requirements that guided these changes.

## Assessment baseline before implementation

The workspace still contains 31 packages: 22 shared crates and nine application packages. There are approximately 35,760 lines under Rust `src/` directories, including inline tests, and 124 Rust files under integration-test directories, including support modules. The initial snapshot had 32,815 source lines and 103 test/support files. These numbers describe the reviewed snapshots, not complexity targets.

Three connected flows dominate the implementation:

- Public source parsing and preparation feed durable ingestion jobs, catalog identities and observations. Cache policy admits bounded demand and protects retained detail. Search reads the retained catalog and reports partial coverage; MCP can separately request background hydration.
- The thin collector forwards opaque journal lines. The ingestion API durably accepts them, advances private projections, serves commander context, and publishes bounded live events. The default filesystem authority and optional SQL metadata authority coexist; raw content remains filesystem-authoritative in both. A separate SQL raw-fact mirror is nonauthoritative.
- Operator commands configure roles, migrations, resource limits, backups, restoration and authority rebind. These are deliberately separate from service capabilities. A Python cloud companion prototype adds subscriptions, webhook delivery and persistent objectives/notes outside the core Rust loop.

The [architecture specification](../specs/architecture/SPEC.md) describes the intended ownership well. The [acceptance matrix](CORE-ACCEPTANCE.md) distinguishes implemented slices from scale, deployment and platform gaps. Some older status text is behind later evidence: for example, the architecture introduction still calls broad streaming and closed importer privileges unfinished, while the acceptance matrix records isolated proofs. Refactoring should consolidate current status rather than add another competing status history.

### Reassessment of progress and priorities

At the start of implementation, no whole pass below met its exit condition. The following observations describe that pre-refactoring state; the implementation checkpoint above records the changes since then:

- **Pass 0 remains open.** The checkout still has no commits, and no unified verification runner or dependency enforcement was found. [Crate boundaries](CRATE-BOUNDARIES.md) now documents the five existing shared seams and their acceptance commands. These crates were already present in the initial assessment; this is stronger documentation and wider adoption, not five newly needed extractions.
- **Passes 1 and 2 have partial read-side progress.** API `private_views.rs` and `inventory_view.rs` now centralize context/body and inventory rendering for both authorities. Handlers still choose the authority, the legacy store still lives in `main.rs`, and SQL still returns HTTP-shaped errors. Live-event construction still has two implementations.
- **Passes 3 and 4 have partial presentation progress.** MCP `private_views.rs` holds additional allowlists and time/identity validation. Tool orchestration and older body-view helpers remain in `main.rs`; search results and expected-error classification still use `Value` and string prefixes. The new read schema2 and inventory evidence make typed private response contracts more valuable now, alongside search result typing.
- **Pass 5 has a good new module to preserve.** `edda-cache::watermark` supplies bounded selection through a closed SQL port. Source raw-JSON validation and prepared quarantine diagnostics also have dedicated modules. The importer still coordinates preparation, disposition output and publication in one growing library file. Review this path before adding more recovery modes.
- **Pass 6 has more explicit lifecycle boundaries already in place.** Commander now has `generation_abort`, `parser_upgrade` and `authority_history`; runtime has `commander_parser`. Parser upgrade already defines typed plans, stages and outcomes. Preserve these types and extract repeated orchestration around them only when justified. Do not propose creating their state machine from scratch.
- **Pass 7 now includes TLS client configuration.** Direct TLS is implemented in `edda-http::tls`, with explicit API/MCP configuration and collector CA support. This is implementation and synthetic acceptance, not evidence of a deployed LAN service or Windows key-ACL acceptance.

The first tranche remains ingestion/application extraction and MCP separation. Bring private read contract typing into that tranche, keep importer/quarantine organization ahead of further source features, and defer lifecycle abstraction until its new compatibility paths are characterized. Broadly splitting crates is still not the priority.

The status documentation also needs reconciliation: `CORE-ACCEPTANCE.md` still says ingestion relies on a TLS proxy and describes quarantine-aware sources as open, while direct TLS and an opt-in complete-record Spansh quarantine path exist in code. Quarantine is not general malformed-container recovery; EDSM pairs remain strict. Treat the newer narrow implementations and their tests as the basis for updating those claims, without promoting them to full deployment or source acceptance.

### Boundaries worth preserving

- `edda-domain` has no infrastructure dependencies. Source normalization has no SQL dependency. The collector depends on the journal transport contract rather than the game domain parser.
- `edda-commander-state`, `edda-body-context` and `edda-exploration` already provide useful computation without SQL or HTTP. Their existence is a reason to build on the current design.
- `edda-cache-client` separates demand clients from the controller; `edda-prepared-source` owns a reusable artifact contract.
- `edda-files`, `edda-http` and `edda-pg-session` are examples of narrowly shared infrastructure. In particular, the session helper deliberately leaves business locks, deadlines and SQL with their owners.
- Database functions, grants, fences and transaction checks are architectural boundaries, not incidental persistence details. The [leased import adapter](../crates/edda-catalog/src/leased_import.rs) explicitly requires ingestion's outer checkpoint transaction; its savepoint cannot independently publish a catalog change.
- Recovery, negative privilege and real-process tests are valuable specifications. An in-memory fake cannot establish their guarantees.

### Main maintenance pressure points

1. **Ingestion composition and behavior are interleaved.** [The API entry point](../apps/edda-ingest-api/src/main.rs) contains configuration, credentials, a filesystem store, archive publication, replay, event production and HTTP handlers. It has 2,457 lines, with the main test module's attribute at line 1,238: extracting tests alone would cosmetically halve the file without improving ownership. `StoreAuthority` exposes `sql()` and `lock()`, so handlers know which authority is active. [SQL backend code](../apps/edda-ingest-api/src/sql_backend.rs) imports `HttpError`, Axum status codes, upload permits and helpers from the binary root. Read rendering has moved into two focused modules; preserve that progress.
2. **Event presentation has two implementations.** Legacy `publish_processed`/`publish_exploration_snapshot` and SQL `publish`/`snapshot` construct related events and snapshots independently. Their incomplete-state and replay handling are not identical. Consolidation needs explicit semantic characterization, not a blind deduplication.
3. **MCP application logic lives with protocol plumbing.** [The MCP entry point](../apps/edda-mcp-server/src/main.rs) combines tool definitions, private HTTP access, body/context views, event waits and search composition, with additional projections now in [private views](../apps/edda-mcp-server/src/private_views.rs). [Its catalog module](../apps/edda-mcp-server/src/catalog.rs) combines MCP argument schemas, validation and PostgreSQL pool access. [HTTP transport](../apps/edda-mcp-server/src/http.rs) still owns substantial application configuration/authentication/lifecycle work, while physical HTTP/TLS serving belongs to `edda-http`.
4. **JSON is used as an internal contract in several places.** Search returns `Value`; public-center resolution interprets a catalog JSON response; MCP maps selected search errors by their text prefixes. Ingestion also maps legacy store errors by prefix. This makes a field rename or wording change a potential behavioral change invisible to the compiler. Raw journal/provider payloads are a different case and should remain lossless and tolerant.
5. **Persistence and policy share large modules.** [Cache store](../crates/edda-cache/src/store.rs), [ingestion resources](../crates/edda-ingestion/src/resources.rs), and commander backup/rebind code contain several distinct workflows. Cross-owner transactions are sometimes intentional. Their size is a prompt to identify ownership, not a reason to introduce a generic repository interface.
6. **Runtime has several jobs.** Role audits, privileged operator dispatch, backup orchestration, storage measurements and lifecycle operations share `edda-runtime`. Its broad dependency set makes it a poor default home for new reusable application logic.
7. **Verification is rich but not presented as one reproducible entry point.** Many important SQL/process proofs are ignored by default. `TestDatabase` uses a host PostgreSQL administrator to create generated databases; `IsolatedPostgres` owns a private cluster. They have materially different prerequisites. No checked-in `.github` workflow or `.cargo` directory was present in the snapshot.
8. **There is no committed baseline yet.** Git reports an unborn `main` branch and the project files as untracked. Establishing a reviewed baseline is necessary before a sequence of independently reviewable refactoring commits can exist.

## Intended architecture

Use hexagonal architecture selectively: application operations accept domain inputs, call narrowly defined capabilities, and return typed outcomes. HTTP, MCP, CLI, PostgreSQL, filesystem and external HTTP are adapters. A boundary can be a module, an enum, a function or a trait; it does not automatically need a crate or dynamic dispatch.

For private ingestion, make the application surface express operations such as accepting a batch, reading context and reading coarse interest. Hide authority selection behind that surface. Keep durable acceptance, replay advancement and live publication as distinct phases with explicit ordering. Filesystem and SQL authority implementations retain their own recovery mechanisms.

For search, make center selection, the material query and optional hydration separate application steps. The PostgreSQL adapter owns a coherent read snapshot. A query result should carry coverage and generation evidence together. MCP and CLI translate their arguments into application requests and render outcomes. They should not independently reconstruct search policy.

Keep component-owned SQL local. A search-specific read adapter can own an optimized read model over catalog-owned relations/views without moving every query into `edda-catalog`. Changes to that relational contract require catalog-owner review and restricted-reader tests. Do not force a query into many repository calls that lose snapshot consistency or index use.

Use concrete implementations by default. Add a port when there are two real implementations, a meaningful failure/cancellation test seam, or a dependency that should be impossible in the application layer. Avoid a global `Repository`, generic `UnitOfWork`, service locator, universal event bus or universal application-error enum.

## Refactoring passes

### Pass 0 Establish the baseline and verification contract

Priority: immediate. Size: one small documentation/tooling change after the initial repository baseline is reviewed.

- Record the initial tracked source, lockfile, specifications and synthetic fixtures. Review ignores and generated/local files before making the initial commit; do not bulk-stage `.edda` or credentials. The assessment itself does not create a commit.
- Add one documented verification entry point with explicit fast, isolated PostgreSQL, process and platform lanes. Inventory each ignored test's prerequisites and required sibling binaries. Preserve the distinctions documented in [Rust verification](RUST-VERIFICATION.md).
- Prefer the existing owned-cluster fixture for new database tests. Migrate host-server fixtures incrementally when touching them, rather than coupling every refactor to a harness rewrite.
- Fix collision-prone temporary-directory allocation in prepared-source quarantine tests. Their fixture name uses process ID plus wall-clock nanoseconds, which is not a uniqueness guarantee for parallel tests. Prefer a unique temporary-directory allocator or create-new retry with a collision-resistant identifier. Keep parallel execution as the default; serial execution is diagnostic evidence, not the permanent fix.
- Add a small Cargo-metadata dependency check for the intended pure crates and collector. Check normal dependencies, with an explicit treatment of dev/build dependencies. Begin with enforceable rules already satisfied; do not use a textual search for `sqlx` as the architecture test.
- Give current status one home in the acceptance matrix and link to it from architecture/README. Keep historical reviews as evidence rather than rewriting their past conclusions.

Use `CRATE-BOUNDARIES.md` as the starting ownership inventory. Reconcile its HTTP description with direct TLS, and reconcile the acceptance matrix with parser2 upgrade and bounded quarantine. Make implemented behavior, documented test evidence, and deployment status separate claims.

Exit condition: another developer can identify exactly which verification lane a proposed change requires, run it without live journals or service configuration, and distinguish skipped prerequisites from passing evidence.

### Pass 1 Extract ingestion modules without changing behavior

Priority: highest code priority. Size: two small changes. Depends on pass 0's baseline.

Within `apps/edda-ingest-api`, introduce an application library and focused modules for startup/configuration, credentials, legacy storage, event presentation and HTTP routes. Build on existing `private_views` and `inventory_view`; do not reimplement their schema2 responses. Keep existing `http_boundary`, `store_reads` and `sql_backend` behavior intact initially. Reduce `main.rs` to argument parsing, construction, serving and shutdown, including explicit optional TLS construction.

Move existing tests with their owners; retain real-binary integration tests as external checks. Keep visibility private or `pub(crate)` unless a consumer requires a public symbol. Do not expose the entire store merely to make tests compile. Preserve existing CLI flags, JSON, archive filenames, enrollment markers and startup checks.

Then introduce operation-specific error enums where handlers currently inspect error strings. Map these to the existing HTTP status/code at the transport boundary. Preserve detailed diagnostics internally without forwarding filesystem paths, SQL details or private payloads.

Validation: ingestion unit tests, `ingress`, `credential_audiences`, `journal_process`, `maintenance` and `tls_transport`, plus current HTTP-boundary/read-worker tests. Run `sql_process`, including parser-upgrade coverage, when module moves touch SQL composition. Do not change concurrency behavior during this extraction.

Exit condition: startup and route wiring are readable in isolation, legacy storage does not depend on Axum response types, and changing an internal error message cannot change the HTTP status.

### Pass 2 Put a private application boundary in front of both authorities

Priority: high. Size: two to three focused changes. Depends on pass 1.

- Replace handler-level `sql()`/`lock()` branching with operations on a private application service. Start with a concrete enum facade around the two existing implementations. Introduce a trait only if it materially improves contract testing; no async trait framework is required merely for architectural symmetry.
- Separate write acceptance, private reads and coarse-interest reads in the API. Preserve the distinct credentials and SQL pools. A single convenience interface must not confer all three capabilities on every caller.
- Move HTTP response mapping out of the SQL backend. Keep worker queues, filesystem offload and permits with the work they bound. A caller timeout must not release capacity while a blocking worker continues.
- Define an accepted/reduced transition representation for event presentation. Extract a pure builder for journal events, derived opportunities and exploration snapshots, taking explicit cutoff/incomplete-state inputs. Both authorities can use it after their existing durable/reduction boundaries.
- Characterize backend differences before unifying them: pre-start records unlocked by a new gap fill, SQL tick boundaries, incomplete snapshots, derived-event IDs and oversized frames. Preserve intentional differences; treat any changed policy as a separate behavior change.

The projection now dispatches parser1/reducer1 and parser2/reducer1 explicitly. A shared event builder must use the generation's declared parser, not a new global default, including SQL tick reconstruction. Preserve inventory category evidence and schema2 source/receipt ages. Parser2 fixes malformed material categories and original timestamp validation; do not silently apply those semantics to legacy authorities while extracting modules.

Validation: run the same synthetic receipt/read scenarios through each authority, then retain backend-specific crash/restart tests. Include retry after uncertain commit, exact raw bytes, gap filling, no double inventory delta, no replay as live events, snapshot invalidation and cancellation with retained worker capacity. Use actual SQL tests for authority fencing and durable receipts.

Exit condition: handlers cannot reach a mutex, pool or backend-specific recovery helper; both authorities satisfy a documented operation contract without being forced into the same persistence algorithm.

### Pass 3 Separate MCP tools from application operations

Priority: high. Size: two changes, followed by a reuse decision. Can begin after pass 0 independently of the ingestion extraction.

Split MCP code into tool schemas/handlers, private API client, safe output projections, search orchestration, event-wait orchestration and transport composition. Split HTTP configuration/authentication from server lifecycle where that improves navigation. Keep `edda-http` focused on serving mechanics rather than importing MCP or commander policy.

First reuse functions/modules inside the application package. Extract an application crate only when the catalog CLI can actually call the same center-resolution/search flow. A prospective `edda-query-service` should have a clear consumer and minimal ports, not become another name for `edda-runtime`.

Candidate capabilities are private context lookup, public lookup/material search, hydration submission and bounded event subscription. These are use-case operations, not generic CRUD repositories. Preserve explicit public-center operation while the private API is offline, the query/demand time budgets, hydration opt-out and useful query results when demand fails. Cancellation may occur after demand is committed; do not promise automatic rollback.

Keep private-to-MCP output projection explicit and allowlisted. Shared types must not cause newly added upstream fields to leak into tools automatically. Preserve the wire distinction between omitted, null, empty, unknown and unavailable, including `landable` defaults.

Extend the existing `private_views` module rather than replacing it with direct serialization of upstream data. Preserve canonical scoped body identities above 2^53, decimal-string sequences, unknown per-body receipt times, invalid/future source-time handling and category-specific inventory provenance. Server DTOs and MCP allowlists serve different trust boundaries; type sharing must not eliminate the latter. Preserve both direct-TLS and trusted-proxy HTTP modes and their distinct configuration checks.

Validation: `bridge_protocol`, `catalog_protocol`, `center_selectors`, `search_query`, `hydration`, `reader_scope`, `commander_catalog` and `http_transport`, using each test's documented lane. Assert tool inventory/schemas, annotations, safe output, fixed caller scope and protocol-only stdout.

Exit condition: tool handlers translate requests and responses; changing a center-selection rule does not require editing protocol transport or duplicating the rule in the CLI.

### Pass 4 Type internal query results and errors

Priority: high for touched paths. Size: one result family per change. Coordinate with pass 3.

Start with `edda-search` material results and public-center lookup, where `Value` field access and text-prefix error mapping cross component boundaries. Introduce owned result types for a material page, coverage evidence, resolved/ambiguous/unavailable center, and expected query errors such as invalid cursor or stale generation. Keep database failures distinct from user-correctable query outcomes.

Keep serialization compatibility with current tools and CLI. Preserve unsigned addresses as their established decimal representation, generation fences, deterministic sorting, pagination fingerprints, source/receipt age distinctions and bounded alternatives. Add contract fixtures where existing tests do not already prove those details.

Separate pure normalization/cursor/empty-result decisions from the PostgreSQL read implementation inside `edda-search`. Keep result rows, coverage and generation checks under the existing coherent transaction. Do not split one snapshot into independently timed port calls. Retain the optimized spatial SQL and its query-plan acceptance.

Type private application read outcomes alongside pass 2, using [schema2 context/body contracts](PRIVATE-READ-CONTRACTS.md) and [inventory provenance](INVENTORY-PROVENANCE.md) as compatibility baselines. `InventoryEvidence` is already typed in commander-state; preserve it and type read responses around it rather than defining a competing evidence model. Do not convert every `Value` or every `anyhow::Error`: opaque raw JSON, extension payloads, diagnostic plans and operator reporting may legitimately remain dynamic. Shared response types belong with the owning component, not all in `edda-domain`.

Validation: material-query, center, spatial-plan and MCP protocol tests, plus existing adversarial private-response fixtures. Verify serialized output against established contracts and confirm no additional query or unbounded source enumeration was introduced.

Exit condition: ordinary application logic no longer branches on human error text or assumes undocumented JSON fields at the refactored boundaries.

### Pass 5 Clarify cache and ingestion workflows while preserving atomicity

Priority: medium, before expanding controller/importer behavior. Size: several independent owner-scoped changes.

Split cache storage by workflow: policy configuration, demand admission/status, interest reconciliation, protection/eviction and controller tick. Keep pure priority/admission calculations separate from obtaining durable facts. `config.rs` already contains a pure priority function; extend that pattern where useful rather than creating a new policy framework.

Split ingestion resources into policy/measurement, reservation lifecycle and acquisition renewal modules. Supply explicit sampled time/resource facts to pure decisions where possible, while leaving PostgreSQL authoritative for lease expiration and fences. A test clock must not replace production database time for cross-process correctness.

In importer code, separate source acquisition, normalized preparation, bounded publication and execution/renewal coordination. Reuse existing `edda-sources` and `edda-prepared-source` contracts. Keep source providers out of cache/search. Treat frozen scan selection as a named input contract; do not move it into a generic shared crate unless a dependency reduction is demonstrated.

Preserve the new `watermark` module's selection/execution split, bounded candidate/probe costs, frozen resource/interest evidence and completion-receipt retry. For source quarantine, keep raw-record eligibility in sources, redacted diagnostic encoding/verification in prepared-source, and publication orchestration in importer. Complete-record rejection must never hide a later hard resource limit or framing failure. Preserve verified EOF versus incomplete normalization, format3 quarantine hashes, strict EDSM pairs, Spansh revision4 and EDSM revision5 semantics. Never collapse these into a generic “skip bad record” option.

Make transaction ownership explicit in function names, docs and signatures. In particular, preserve catalog merge plus ingestion checkpoint in the same outer transaction, policy replacement plus interest withdrawal, and retention guards. Do not replace those with independently committing repository methods or asynchronous notifications.

Validation: cache durable/resource/policy tests; ingestion durable tests; importer acquisition, renewal, broad-scan, source-revision, source-quarantine and recovery tests; sources duplicate-key, provenance and quarantine/review tests; prepared-source quarantine tests; runtime commit-boundary, importer-bounds, demand-validation, interest-reconciliation, watermark-selection/review and public-transactions proofs. Preserve direct-SQL denial tests as well as Rust API tests.

Exit condition: a policy change can be reviewed separately from SQL execution, while crash/fence/rollback guarantees remain enforced by the same transaction and SQL capabilities.

### Pass 6 Narrow operational modules and reuse only proven primitives

Priority: medium to low; do before adding more operator commands. Size: one operational workflow per change.

Organize runtime around service verification, role configuration, migration composition, backup/restore and operator command adapters. Move Clap argument parsing away from reusable operation inputs. Keep commander lifecycle ownership in commander and public ingestion ownership in ingestion; runtime should compose their operations rather than accumulate new policy.

For large backup/rebind workflows, identify explicit stages and typed preconditions/outcomes while preserving persisted stage names and recovery formats. Keep quarantine, physical authority rebind and activation separate. Reformat dense SQL/chained code locally when touched, without combining formatting churn with changes to privileges or transaction semantics.

Build on the existing `ParserUpgradePlan`, `ParserUpgradeStage` and `ParserUpgradeOutcome`. Preserve upgrade intents, immutable authority-history edges and startup refusal until SQL/filesystem authority agree. Include aborted-generation terminal metadata and Snapshot v3 compatibility in any backup extraction. New inventory-evidence checkpoints preserve legacy decoding/absent-field bytes but are not readable by all older binaries; reverting a refactor must not be advertised as a safe binary downgrade after new checkpoint data has been written.

Inventory atomic-file and bounded-private-file helpers before sharing them. Extend `edda-files` only for truly identical low-level guarantees: create-new publication differs from replace-existing state, and Unix no-replace/directory-sync behavior is not a Windows durability proof. Credential-file policies also differ intentionally by service. Keep those policy decisions with the caller.

Do not rewrite applied migration SQL to reorganize it: migrations are hashed and source changes can invalidate existing installations. A future shared migration runner must preserve owner-specific locks, ordering, hashes and transaction rules, and is justified only if repeated fixes demand it.

Validation: runtime role/privilege/session/commit tests, public-transactions, abandoned-build/abort-review and parser-upgrade proofs, plus the relevant backup, lifecycle, enrollment and rebind proofs. Preserve caller transactions: public operations now use shared typed-or-idle guards, while workflows requiring their own transaction retain idle-only guards and owner-specific deadlines. Keep fixture-based legacy archive/checkpoint/backup compatibility. No live restore, role enrollment or service activation belongs in a structural refactor.

Exit condition: adding an operator command does not expand a service capability or require understanding all backup and role code; shared helpers state exact filesystem/session guarantees.

### Pass 7 Address edge applications only as they change

Priority: opportunistic, except when a forthcoming feature targets one of these paths.

The collector's library combines durable spool/cursor state, journal tailing, delivery and rejection recovery. Extract those modules before new collector file kinds or handover support, preserving opaque bytes and existing transport independence. Its 1,099 lines include a test module starting at line 712; this is not a thousand-line production service in need of a framework.

Collector configuration now supports an explicit CA bundle. Preserve bounded certificate loading, HTTPS-only use, default-root augmentation and hostname verification. Reuse server/client certificate-loading code only where their security and platform contracts actually match; server private-key ownership rules do not belong in a collector public-CA reader.

Keep the event client focused on subscription, suppression and presentation; speech remains a client adapter. Reuse SSE framing across clients only after comparing current frame limits, filtering, reconnect and lag semantics. Similar parsers do not necessarily have identical contracts.

For `scripts/edda-cloud-events.py`, separate companion state, subscription policy, RPC dispatch and delivery/network adapters if the prototype becomes maintained product code. Retain the synthetic Python tests. Decide whether to keep Python or port to Rust based on packaging/maintenance needs, not language uniformity. Persistent objectives are user intent; do not fold them into authoritative game state or let journal text act as instructions.

Validation: collector outage/rejection and TLS transport process proofs; shared HTTP/TLS tests; event-client audio cancellation and feed tests; cloud synthetic tests. Windows crash/power-loss and actual audio/cloud delivery remain separate acceptance work.

Exit condition: each edge application has clear state and I/O owners without enlarging its privileges or activating new integrations.

## Recommended execution order and review discipline

Start with pass 0, then pass 1 and the error-mapping slice. Next implement pass 2's application facade and event characterization, and pass 3's MCP extraction. Introduce pass 4 private schema2 and query result types as those consumers are migrated. Reassess after this first tranche: it should already make feature work substantially easier. Prioritize pass 5's importer publication/quarantine split before further source-recovery features; otherwise schedule passes 5–7 against actual upcoming changes rather than committing to a workspace-wide rewrite.

Each numbered pass may take multiple changes. Keep mechanical moves, contract typing and policy changes separate. Preserve compatibility exports temporarily when migrating multiple consumers, then remove them once all callers use the new boundary. Prefer a real caller migration over an unused abstraction.

For each change, state the operation that became easier to modify, the boundary that now prevents an invalid dependency, the behavioral invariants retained, and the exact tests run. An unchanged line count is acceptable; adding more crates is not a success measure. Useful completion signals are:

- HTTP/MCP handlers no longer select storage authority or implement domain decisions.
- Key request/result/error contracts are compiler-checked without losing privacy filtering.
- Pure decisions are testable without a server; persistence guarantees remain tested on real PostgreSQL/filesystems.
- No loss of bounded work, cancellation accounting, transaction atomicity, read-only scope or recovery compatibility.
- The documented dependency graph matches Cargo, and every new crate has an actual boundary or consumer to justify it.

## Verification and limits of this assessment

This assessment inspected manifests, component specifications, acceptance documentation, representative implementation paths and test organization. The 26 October recheck used the current files and the earlier assessment, not a Git diff: there is still no commit history. Only this plan was edited during the recheck; application code and running services were not changed. Local document links were checked. This assessment does not establish new scale, deployment or platform acceptance.

The original `cargo test --workspace --offline` run passed on 25 October. On 26 October, the first test attempt could not open the configured Cargo build-cache lock outside the workspace; the permitted rerun reached tests and failed in `edda-prepared-source --test quarantine`, with `partial_dispositions_verify_exact_bytes_and_taint_all_source_scopes` returning `File exists (os error 17)`. Its fixture uses a process-ID/time-derived directory name, and both tests passed on a serial rerun. This is consistent with a parallel fixture collision; the exact collision was not instrumented. Track it under pass 0 rather than claiming an unconditionally green baseline.

A subsequent complete `cargo test --workspace --offline --no-fail-fast` run passed with default test concurrency. This confirms the failure was intermittent in these runs, not that its cause has been fixed. Ignored database tests were not enabled; their latest documented acceptance was reviewed but not freshly reproduced here.

For implementation passes, run the affected fast tests first, then the explicitly selected SQL/process lane. Build required sibling binaries before process proofs. Finish an integrated tranche with ordinary workspace tests and the relevant combined workload/recovery proofs. Do not interpret default `cargo test` as covering ignored database tests or run every ignored test against an unspecified ambient database.

Refactoring should not be coupled to enabling eviction, changing storage layout, removing legacy authority, rotating credentials, adding remote ingress, adding gameplay features, or deploying a rebuilt binary. These are separate behavioral or operational decisions. The architecture is ready for incremental improvement; it does not need a new framework or a wholesale rewrite.
