# Source-run recovery extension v1

Owner: lead integrator. This is an additive executable stage contract consumed by
the source importer; it does not alter the already running preflight's canonical
selection or adapter contract fingerprint. `tiered::import_protocol::fingerprint`
binds this document, its Rust reducer and import_recovery.sql. SourceRunBinding
additionally binds the existing ImportBinding, compressed artifact length, parser
implementation digest and adapter/reconciliation implementation digest. A resume
requires exact equality, never merely the same artifact or geographic selection.

The first occurrence of a valid raw unsigned system ID is distinct from its first
successful index or detail commit. Duplicates count all later records with a known
ID, including failed first occurrences. Unknown IDs do not enter the uniqueness
table; their uniqueness remains unverified. The run and scratch lease bind one
world; incompatible worlds never share identities. `first_selected_ordinal` means
the first raw coordinate-selected occurrence, even if adaptation failed. Success
flags mean a required canonical write committed in this run, not that some older
run happened to contain that system. Detail success implies index success for the
same record and identity. Selected, outside and invalid/unlocated partition all
scanned records independently of header validity. Failed/deferred counts a record
once; its index and detail failure counters may both increment.

Every source/adapter refusal has a logged per-run ordinal, original whole-record
digest, optional original ID and bounded reason codes. No raw payload, market
snapshot, credentials or arbitrary exception text enters this table. SQL/storage,
lock, admission, integrity and cancellation failures abort the entire batch and
never become source refusals. Tripwires are one million retained deferral rows and
128 MiB table/TOAST/index allocation globally, checked before and after each batch;
they charge the fixed overall ceiling and are not extra disk allowances. Refusal
does not reclaim PostgreSQL allocation. Explicit operator retirement is required
before deleting old run evidence; do not silently evict it for a new import.

The logged import_run checkpoint and deferral witnesses commit in the same outer
transaction as all required index/detail/market writes and success flags. A file
checkpoint follows database commit and fsync; a lagging file cannot skip database
work. The rebuildable UNLOGGED tables may disappear after a crash. Under global
session advisory lock 6731800002, rebuild them by streaming the original prefix:
derive raw identity/classification and use logged refusal witnesses to recover
success flags without canonical detail conversion. Every witness's ordinal,
address and original raw digest must match. Reconstructed Accounting must exactly
equal the logged checkpoint before any new canonical writes. A conflicting lease,
incompatible binding, missing/changed witness or counter mismatch refuses resume.

The pure reducer only accepts contiguous ordinals. Advance rejects appending after
either EOF marker. EOF markers are published only after parser AND decompressor
EOF, compressed hash/length and final descriptor/path identity checks and all
required batch commits. Traversal with source refusals reports verified EOF but
partial index/detail coverage; EOF never asserts upstream completeness or unique
identities. Repair of deferred records is a distinct explicit operation and must
not reset counters or rewrite an EOF checkpoint in place.

Migration 0040 adds success flags and logged witnesses while preserving every
logged run and canonical relation. It clears only rebuildable scratch tables and
refuses an active import lock. It does not convert data, switch readers/writers,
grant roles, start servers or retire sources. Historical migration checksums stay
immutable. The shared eight-record fixture fixes expected counters independently
of SQL/storage, including a failed first ID followed by later successful commits.

Dependent source-engine work remains gated on the lead's combined batch lock
contract and executable SQL recovery proof. This package alone is not an importer,
source load, capacity proof or completion of V1.


## Combined storage boundary

The lead-approved compiled interface is `SourceWrite::{Index,Details}` and
`ingest_source_batch_tx(&mut Transaction, &[SourceWrite])`. With any eligible
source write it is invoked exactly once as the first directory/spatial writer in
that outer batch transaction. If every source record is refused and no index or
detail write is eligible, invoke it zero times: its nonempty precondition remains
unchanged. Still commit fresh empty-market admission, global deferral tripwires,
logged witnesses, any Seen updates and source counters/checkpoint together. An
all-refused batch must advance its durable source ordinal without inventing a
canonical write or silently dropping refusals. It
rejects any already-held directory/root advisory lock, including a prior source
batch in the same outer transaction. Other unrelated caller work and the global
import session lock are allowed. FIRST call `markets::ingest_tx` with an empty
observation list: it validates admission and acquires the market lock/clock without
introducing unresolved market-to-system foreign keys. NEXT make the single storage
batch call. THEN ingest actual commerce with bounded `markets::ingest_tx` calls,
while the earlier market lock remains held, and publish the source checkpoint.
Commit all of this in one outer transaction. Market lock acquisition, not market
row insertion, must precede directory/root locks. Do not write fresh market rows
before the directory exists: each writer's rollback-only constraint probe validates
foreign keys at savepoint release. Preserve those probes and caller constraint
modes; do not defer validation by silently removing the authority guard. Source input order is retained for repeated IDs.
The helper releases a savepoint, never the caller's transaction.

A batch has 1–1024 complete systems and at most 8 MiB of serialized SourceWrite
input; one indivisible system may use up to 64 MiB. Existing detail/chunk codec and
market snapshot/batch bounds still apply independently; this exception does not
raise their caps. Do not split a canonical system across commits. Invalid whole
records produce explicit source refusal outcomes; SQL/merge/storage/admission
errors abort the entire outer batch. The narrow directory adaptation may succeed
and be indexed even when full detail adaptation fails. Full and narrow raw-byte
adapters receive the SAME complete strict-parser record digest, not header hashes.
The value-only adapter retains its original semantic-digest scope for old callers.

The source writer reuses the existing Write transaction, validation, reducers and
authority guard. An index-only batch keeps the existing bulk path, including its
all-new/no-spatial-lock fast path. For mixed/detail batches, take directory
exclusion, collect ALL incoming roots plus prior winning directory and membership
roots, acquire sorted (live,legacy,unknown; signed XYZ) root locks, then resolve and
lock existing cells in compact-byte order before any record write. Repeated
identities include all intermediate incoming positions. Recheck membership under
root locks. Splits can create new descendant cells while the root remains exclusive;
no other writer can reach those cells without that root. Publish through the same
guarded Write commit. Never independently loop the single-record detail API across
roots in a source transaction. Returned `detail_written` counts incoming canonical
detail application only; an index correction moving retained details is not a new
detail input commit. Returned commerce remains outstanding until the caller's
market writes and outer checkpoint commit succeed.

RunProgress stores Accounting and separate MarketAccounting disposition counts.
Applied/equivalent/older/expired/future/unknown-time/evicted-replay are SNAPSHOT
observation counts, never context writes, unique markets or system records. Expired/future/unknown market
payloads do not falsify successful non-market detail writes and never imply market
coverage completeness. Persist these counters only with their market writes. A
prefix rebuild reconstructs source Accounting/Seen; it does not rerun canonical
adapters or market writes, and preserves the committed MarketAccounting unchanged.
`verify_rebuilt_accounting` is mandatory before new writes: compare all reconstructed
source counters to the logged checkpoint and compare ALL logged witnesses in that
run (including ordinals beyond the prefix) to its failed-record count. A missing
required witness, changed witness or extra/stale row refuses resume. Runs already
at either EOF marker cannot append through this interface.


R16 singleton correction: an index-only singleton whose exact pair serialization
exceeds the existing 8 MiB bulk API limit uses the existing guarded scalar
`ingest_index_tx` writer. The source wrapper still enforces its 64 MiB singleton
bound, and the bulk API retains 8 MiB. Normal index batches keep the fast path.
This changes no canonical rules, schema, locks or global capacity allowance.


Terminal file repair is not append/resume: after exact binding, consistent logged
RunProgress/column and file-not-ahead validation under session exclusion, BOTH
stored EOF flags permit republishing a bounded derived file and returning an
already-terminal receipt. Do not read source payloads, rebuild scratch, call
advance/verify_rebuilt_accounting or mutate canonical, market or DB progress state
on this path. Preserve stored partial coverage when refusals exist. A single EOF
flag without the other is ineligible and refuses; terminal repair cannot bless an
inconsistent DB checkpoint or overwrite a conflicting file binding.


Terminal admission uses the shared `tiered::load_market_ledger` bounded strict
reader and `tiered::markets::audit_allocation` read-only validator. Retain the
same all-known charges, freshness, fixed-cap/reserve/free-space checks; do not
substitute a terminal-only freshness/capacity bypass. The validator performs
SELECTs only, takes no writer lock and changes neither clock nor DB progress.
Even receipt repair consumes bounded overall storage. Resource refusal leaves
the terminal DB state intact until a later valid retry.
