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
