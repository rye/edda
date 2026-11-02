# Query coverage contract v1

Owner: lead integrator. This uses the existing compiled IndexCoverage,
DetailCoverage, Accounting and import_coverage interfaces. No new schema, source
selection, authority, world mapping or public query signature is introduced.
The R25 gate passed exact969e8d4a3764fe73c5bfa4e67b24873e9d834ac0. Runtime
SystemRead and commodity response consumers now share the reviewed loader inside
their existing transactions. This integration does not activate a running server.
Source import fingerprint inputs stay unchanged; this is query interpretation of
durable receipts, not an import change.
The shared source-specific feasibility validator is also used when saving/loading
current source-run progress, including terminal receipt repair. Generic Accounting
still permits independent stages and is not by itself a combined-run validator.

## Receipt selection

An optional session setting `edda.galaxy_coverage_binding` pins one canonical
lowercase64hex import_run binding key for the request world. Empty/absent means
no pin. Invalid/missing/world-mismatched explicit pin refuses; never silently
substitute another run. Without a pin select at most two world-scoped run keys:
zero or multiple gives Unknown, exactly one may be interpreted. Do not choose
by hash order, ordinal, table cardinality, arbitrary source timestamp or an
invented latest generation. The operator can pin the approved run at cutover.
This is not a mutable database-wide generation pointer.

Use the existing request's SQLx-owned REPEATABLE READ/serializable transaction.
Do not open a new snapshot, autocommit sequence or checkpoint transaction. All
membership/detail/directory/receipt/legacy-flag reads in one response share that
snapshot, including commodity responses. Default READ COMMITTED composition
must refuse. The coverage loader is SELECT-only, changes no GUC and commits no
caller work. It consumes the established `World` encoding.

Before0040 source recovery registration, report Unknown rather than inventing a
verified receipt. Installed schema/grant audits remain caller obligations. Query
roles already have SELECT on the required V1 ledgers; no new privilege is needed.
Fetch at most two bounded metadata values per world, or the single pinned row.
Binding/progress client bytes are each capped at64KiB before JSON decoding;
SQL truncation must count UTF-8 bytes, not characters. Refuse oversized/truncated
metadata. Preserve the existing request deadline/resource limits.

## Projection and integrity

The lead's compiled tiered/coverage.rs Receipt/select/project/pin/unknown helpers
and shared query-coverage.json fixtures define interpretation. Check semantic
binding hash, world, full feasible accounting, ordinal and all stored EOF/complete
columns. A single EOF marker is invalid. Verify durable deferred-witness total,
index-failure and detail-failure counts against the receipt, including witnesses
beyond its last ordinal. Missing/extra/inconsistent witnesses refuse projection.
No Source/Seen reconstruction or source-payload traversal is permitted on reads.

For a supported combined source run, checked index successes plus index refusals
equal scanned records, and detail successes plus detail refusals equal selected
records. Failures without a detail refusal belong to outside/unlocated records;
every unlocated record requires an index refusal. Duplicates require an earlier
known identity, and unique successes cannot exceed first-known records. Enforce
the source ordinal's signed SQL domain. Matching witness totals and EOF columns
do not excuse impossible outcomes. Use tiered/source_outcomes::validate_committed,
shared with source recovery, rather than duplicating these checks in SQL consumers.

Interpret only current supported source/base/stage/adapter fingerprints and the
exact parser bytes embedded by the source engine, plus its parser/transform labels.
The unpublished workspace embeds that parser file as a build input; no runtime
source file is opened. Unsupported receipt software yields Unknown. Historical
compatibility must be deliberately audited before adding an accepted version;
never silently relabel it current. Corrupt current hashes/columns/counters refuse.
An unrecognized binding/progress schema likewise cannot promote coverage.
Check software compatibility before applying current combined-run outcome rules;
an older staged protocol is Unknown, rather than reinterpreted as a current run.

Reuse import_coverage, not a second completeness reducer. Index can be complete
for an artifact while regional details are partial. Both completeness statuses
require verified parser/decompressor EOF and their own successful accounting.
CompleteForArtifact never means galaxy survey completeness or live availability.
Committed/unique counts describe this run's records/identities, not table totals,
current-query hits, market observations or all accumulated source generations.
Duplicates remain a secondary record metric. Direct writes without receipts remain
Unknown; unknown unique systems are None, not an invented zero.

The legacy-islands flag is true when this world has a recorded converted baseline
with retained membership. It reports the presence of converted legacy authority;
it does not add those systems to the source-run counters or assert they are all
outside region18. No conversion progress exists from a direct fixture write alone.
No Market completeness is inferred: the existing market response remains partial
with its age/eviction limitations even when the system index receipt is complete.

## Reader integration

SystemRead replaces its current Unknown placeholders with the loader's tuple.
Commodity query's private request result carries matches plus that same tuple
through its owned transaction; the public Vec-returning backend can discard the
metadata for compatibility, while find_commodity serializes it. Do not call the
loader after query() has committed. Preserve one commodity resolver and its
snapshot/retry/bookkeeping behavior. No MCP/API pool activation occurs here.

## Acceptance

Shared independent cases include a committed prefix, verified artifact,
index-complete/detail-refused import, and a selected adapter refusal. Pure tests
cover scope/counts/legacy flag, explicit/ambiguous selection, unknown versus zero,
unsupported software, hash/world/column/EOF/witness corruption.
Independent missing/excess index/detail outcomes with matching witness/column
totals must refuse. Also test failure attribution and impossible duplicate counts.

Owned SQL proofs must couple storage and checkpoints in one transaction, show
zero/unambiguous/ambiguous/pinned runs, world separation, UTF-8 byte caps and
negative metadata/witness cases. Pause a reader after snapshot acquisition, commit
new canonical state and progress on an independent writer, then prove old and new
readers each return a consistent data/coverage pair. Test READ ONLY and restricted
query grants. Lead then wires and validates actual SystemRead/commodity/HTTP paths
and the P5 restricted engine. No source scan, live fixture or load is delegated.
