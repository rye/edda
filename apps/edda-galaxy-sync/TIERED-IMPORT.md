# Bounded V1 source-engine implementation

Owner: lead integrator. Dependency gate: R15 recovery contract at 79c3605 and
R16 combined boundary at e188b1b permit a bounded synthetic implementation. R16's
singleton index cap contradiction remains lead-owned; all delegated synthetic
index inputs must remain below 8 MiB until its reviewed correction. The lead
correction routes the exceptional singleton through the existing scalar writer;
its focused proof and independent review govern release of that exception. This does not
permit running the engine on the real source or a live database.

## Consumed contracts and owned scope

Worker P reuses its existing approved checkout and merges the dispatch lead SHA,
without reset/rebase or new worktrees. Verify original baseline 1d813ca, base
contract 7a4c3c6, R7 runtime 92a0a78, recovery 79c3605 and combined e188b1b ancestry
before edits. Own only src/bin/galaxy-import-v1.rs, new src/tiered_import*.rs modules
and focused synthetic tests under this app. Root Cargo/module/schema/contract
changes belong to lead; report exact temporary wiring needed for validation.
Consume strict parser, existing bounded decompression/hashing/identity checks,
SourceRunBinding/RunProgress/Seen/RecordOutcome/reconstruct/advance/
verify_rebuilt_accounting, source adapters, typed market savepoints and
SourceWrite/ingest_source_batch_tx. Do not redefine those semantics. Preserve the
original importer and EDDN worker/scope/SQLite queue. No grants, migrations,
server management, backup conversion or source retirement in this stream.

## Engine and command

Implement a standalone headless command, no application server. Require an
explicit source path, verified bounded preflight-v2 report, checkpoint directory,
explicit world, database connection, and fresh P4 ledger path. Hide connection
secrets from help/logs. Initial operational command will use world live for the
pinned Spansh source; explicit world cannot be inferred from commander position.
Refuse maintenance databases and schema below 0040; audit existing schema, never
install migrations automatically. A partial/tampered/incompatible report refuses
before canonical writes. Require artifact SHA/length/initial descriptor identity,
base fingerprint/classifier/parser and transformation compatibility. Validate
sample-independent aggregate report integrity; samples are not ingestion input.

Use one dedicated SQL connection and try global import SESSION advisory lock
6731800002. Never return a session-locked connection to a pool. Bind source run by
semantic SHA of SourceRunBinding, including exact parser source digest, adapter
fingerprint and compressed length. Database import_run is authoritative; file
checkpoint follows database commit with bounded fsync/atomic publication. A
lagging/missing file can recover from DB; a file ahead of DB or mismatched binding
refuses. Preserve existing checkpoint/source files on all errors.

The blocking strict parser/decompressor runs behind a bounded channel of one whole
system. Reuse original record SHA and XYZ classification: PositionLy parse plus
ticks validation; absent/invalid XYZ is invalid_unlocated; region18 is selected;
other/unknown community region with valid XYZ is outside. Identity uses
spansh_system_key even if name/time/detail adaptation fails. Full and narrow
adapters receive complete original raw digest. Only selected records undergo full
canonical conversion. Pure source refusals are logged with their bounded codes;
SQL/storage/merge/admission/integrity failures abort the whole outer batch.
An all-refused batch is still a real checkpoint transaction, not an empty-input
error or an omitted ordinal.

Bound batches by 1024 source records and 8 MiB original plus canonical serialized
input, with a single indivisible system up to the existing 64 MiB cap. Flush at
record/byte bounds without dropping excluded/deferred ordinals. FIRST call markets::ingest_tx with an empty observation list to validate admission
and acquire MARKET before directory/root exclusion. NEXT execute exactly one source
storage batch if any index/detail write is eligible. If all records are refused,
skip the storage call (its slice must remain nonempty), but still atomically
commit empty-market admission, tripwires, witnesses/Seen and source checkpoint. THEN write actual commerce with markets::ingest_tx while that market
lock remains held. The source checkpoint and all writes still commit together.
Do not insert fresh market rows before their directory exists: existing rollback-
only FK probes remain mandatory, preserving caller constraint modes. Market API groups retain
their separate 4096-observation/8 MiB batch and 2 MiB snapshot caps, splitting only
market calls within the SAME outer system transaction where needed. Pending
commerce cannot be silently ignored. Record disposition observation counts in
RunProgress.markets separately from system records. It is acceptable for the
initial bounded proof to take the market lock and validate fresh charges even for
an empty market group; disclose that conservative serialization for later timing.

Persist source writes, all required commerce, deferral witnesses, Seen flags and
RunProgress/checkpoint atomically. Before/after each batch require fresh verified
ledger admission and enforce global deferral tripwires (one million rows and
128 MiB table/TOAST/index allocation). Rollback/deletion does not reclaim physical
allocation. Refusal stops further work; do not auto-vacuum/repack/delete evidence.
Periodic checks are cooperative admission, not a quota. Keep in-flight growth and
stale external growth explicit in reports; live capacity remains separately gated.

Under session exclusion, reconstruct Seen by streaming the committed prefix and
logged refusal witnesses, without full detail adaptation or any canonical/market
replay. Same-binding scratch may be cleared/rebuilt; a conflicting lease refuses
unless a separately explicit operator action requests replacement of rebuildable
scratch only. Verify every logged witness's identity/digest/ordinal and compare
ALL witness counts and complete reconstructed Accounting before new writes. Keep
logged MarketAccounting unchanged during prefix reconstruction. An empty lost
UNLOGGED lease is recoverable; missing/extra/changed logged evidence refuses.

Publish parser/decompressor EOF only after verified traversal, multigzip CRC and
compressed SHA/length/EOF, final descriptor/path identity, reader-task completion
and all required commits. Check source descriptor metadata before batch commits
and at EOF; source mutation stops the run with honest partial coverage. Partial
runs never imply source integrity or galaxy completeness. Completion uses the
contract accounting, not merely EOF. EOF with source refusals remains partial;
an EOF run cannot append through resume. Preserve every source artifact.

## Acceptance and bounded resources

Only generated gzip fixtures (compressed <=2 MiB, records <=64), no real source,
preflight report or private payload. Owned disposable PostgreSQL only: each proof
256 MiB periodic allocation bound, 240-second timeout, isolated credentials/DB/
sockets/ports and owned cleanup. No network downloads or replacement Edda server.

Demonstrate the shared eight-record expected counts, within/across-batch conflict
and failed-first duplicates, raw provenance, regional details plus outside index,
market extraction/dispositions, atomic checkpoint/index/detail/market rollback,
interruption after DB commit before file publication, resume with lost UNLOGGED
scratch, mismatched binding, missing/extra witnesses, truncated/corrupt gzip and
trailing invalid JSON, all-refused batches, EOF/partial receipts and duplicate replay without lost or
doubled canonical state. A controlled test interruption may end at a bounded
record boundary, leaving EOF false. Avoid broad ignored-test selection; run named
owned fixtures. Commit focused code/tests and exact sanitized validation/results,
limitations/deviations and integration notes. Do not claim skipped tests passed,
real capacity, activation or full V1 acceptance. Escalate contract/schema/counter/
privacy/locking conflicts to lead before changing consumers.


## Terminal receipt repair

Lead decision: a verified EOF DB commit is terminal, but receipt repair is allowed.
Under import session exclusion and exact requested binding, validate DB columns
against RunProgress and reject an ahead/conflicting file as usual. If BOTH EOF
flags are already true, republish the bounded derived file from authoritative DB
state and return an explicitly already-terminal receipt. This path does not open
source payloads, traverse the reader, rebuild scratch, call advance or
verify_rebuilt_accounting, mutate canonical/market/progress state, or append.
Completion/partial coverage derives from the stored accounting; EOF with refusals
must remain partial, not become complete during repair. Only one EOF flag set is
inconsistent/ineligible and refuses resume. Add a final-DB-commit-before-file fault
fixture, including terminal partial coverage and proof that source payloads are
not read during repair. Do not delete any operational source to exercise this.


Terminal admission uses the shared `tiered::load_market_ledger` bounded strict
reader and `tiered::markets::audit_allocation` read-only validator. Retain the
same all-known charges, freshness, fixed-cap/reserve/free-space checks; do not
substitute a terminal-only freshness/capacity bypass. The validator performs
SELECTs only, takes no writer lock and changes neither clock nor DB progress.
Even receipt repair consumes bounded overall storage. Resource refusal leaves
the terminal DB state intact until a later valid retry.
