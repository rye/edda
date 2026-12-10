# Closed backup-state inventory and pure framing gate

Lead-owned, test-only contract. The S12 read-only intake identified 26 durable
relations, two UNLOGGED scratch definitions and one identity sequence. The closed
registry in backup/tiered_plan/state_inventory.rs records every stored column,
its kind/nullability and ordered primary-key names. It is not a live schema audit,
SQL capture port or complete manifest. It describes schema41 and the corresponding
legacy36–38 column definitions; this is no implicit support for transitional or
unknown layouts. Older layouts need an explicitly reviewed registry/audit policy.
R47's strict component section is unchanged.
No backup/restore, PostgreSQL experiment or implementation worker is released until
independent review passes this bounded pure assignment.

## What the registry means

The 26 durable table order is the exact TABLES order before the two rebuildable
entries. Never replace stored rows with current/history/overlay views, regenerate
source descriptors, omit unknown clocks or NULL conversion bindings, or reconcile
rows while comparing a backup. The complete legacy compressed payload bytes,
retained overlay/provenance, source runs/witnesses, packed/unpacked authorities,
empty/evicted heads, positions, access order, context and receipts are retained.
Scratch definitions/flags belong to structural audit; their data is excluded and
both restored counts must independently be zero. No scratch hash substitutes for
reconstruction or source availability.

source_descriptor_id_seq is a separate singleton logical state: qualified name,
owned-by association, last_value and is_called. Values are not derived from max(id).
The current integer identity definition admits last_value1..2147483647; preserving
an ahead sequence or is_called=false is intentional. Actual definition/ownership
must pass the later structural audit. log_cnt and other physical/WAL bookkeeping
are excluded. A descriptive SequenceState never attests quiescence.

Exported snapshots do not freeze sequences. Full capture must exclude allocation
and cached sequence users throughout reads/dumps. Two equal sequence reads cannot
prove no intervening allocation. setval is not ordinary transactional state:
restore must require a fresh generated empty target and audited sequence ownership,
and failed restoration remains quarantined. The future executor must prove the
newly created sequence/object rollback boundary; it may not generalize the pure
six-section order guard into rollback of arbitrary preexisting sequence mutations.
No sequence function is called by this contract.

## Exact framing kernel

All multibyte integers below use big-endian bytes. Metadata strings use u32 length
plus exact UTF-8. Registry SHA-256 binds its domain, CODEC, all28 tables in compiled
order (name, durable flag, columns in stored order with fixed numeric kind tag,
nullable flag and qualified SQL type, then key names), and sequence/owned-by names.
No OID, ctid, locale-dependent name order or physical layout enters this digest.
Any framing/kind semantics change requires a new CODEC and reviewed compatibility
policy; a registry hash is not software or compiler attestation.

A table hasher binds CODEC, the raw32-byte registry digest and that table header.
One row is byte R, u32 column count, then each column: u8 present flag, u64 payload
length, payload bytes. SQL NULL is absent/length0. Present empty values are distinct.
The kernel validates the entire count/types/representability/checked row length
before its first hash mutation. It borrows values and creates no row copy.

Payloads are: bool0/1; signed int2/int4/int8 two's complement; finite float8 IEEE
bits (including signed zero and adjacent values); exact UTF-8 for text/domains;
raw bytea; exact supplied jsonb::text bytes; finite timestamptz microseconds from
the PostgreSQL2000-01-01 epoch; and cube dimension byte3 followed by three lower
and three upper finite float8 bit patterns. Timestamp infinities, nonfinite
float/cube values and reversed cube bounds refuse. Cube encoding compares logical
three-dimensional bounds, not varlena headers, internal point flags or allocation.
Any dump/restore preservation limit must cause later capture refusal, not silent
normalization. The existing original timestamp text fields remain byte-exact.

The JSONB subencoding neither parses through f64 nor re-encodes source-json-v1
strings. It depends on an eventual trusted typed SQL extraction under audited,
matching PostgreSQL/extension versions and settings. It is retained database
representation, not original source bytes. Text/domain labels and JsonbText do
not validate game semantics, JSON syntax or source provenance here. A caller can
supply fabricated cells; no authority results. Whole-row to_jsonb text is excluded.

Footer F,u64 row count,u64 framed-row-byte count enters the final table digest.
Framed byte counts exclude headers/footer. A zero-row table has a known nonempty
domain-bound digest and zero framed bytes. RowReport is descriptive, with no EOF,
SELECT completeness, snapshot, capability, allocation or durability certificate.
Full source enumeration and all schema/data invariants remain separate gates.

## One bounded pure worker assignment after review

Reuse the existing S checkout/history and known pending S11b wiring; no new worktree,
reset/rebase or nested agents. Verify the approved exact dispatch and three original
anchors. Save/remove ONLY the byte-verified old child patch already in dispatch
before merging. Escalate shared policy conflicts. No source/report/.edda/private
payload reads, PostgreSQL, tools, server/service or operational CLI actions.

Worker owns two new children beside state_inventory.rs: state_ordered_rows.rs and
state_inventory_manifest.rs, with private tests therein, plus bounded sanitized
evidence. The sole pending wiring is appending their cfg(test) path declarations
to state_inventory.rs; retain exact patch/hash uncommitted. Shared registry, cell,
header/frame/footer, component manifest, plan, existing tests and production backup
bodies remain byte-identical. No schema/grants/dependency/public API/lint changes.

Implement Framer::new(&'static Table,Bounds), push(&[Cell]) and finish(), returning
Result<Self,Failure>, Result<(),Failure> and Result<RowReport,Failure> respectively,
with bounded static errors. Only durable members of the exact registry are allowed.
Reject invalid Bounds before allocation. Two key buffers, each at most key_bytes
(reported capacity must fit), may be reserved once; no fallback/growth. All inputs
remain borrowed. Their allocator overhead/retention and caller's extracted values
are unaccounted physically; this is no reservation/profile support. Use the compiled
row kernel, not another value encoder or JSON parser.

Build sortable keys in registry PK order. Text/domains use raw UTF-8 C byte order;
bytea uses byte order. Encode byte0 as 00ff, other bytes unchanged, terminate each
variable component with0000. Fixed signed integers use sign-bit flip then big-endian
(native numeric order); bool0/1. PKs are non-NULL. No float/JSON/cube/time keys or
numeric reinterpretation of textual game IDs. Enforce strict increasing keys and
refuse duplicate/reordered keys; no sorting of the full input in memory.

Stage row hashing with a cloned hasher and bounded key preparation. Check row/count/
cumulative byte/key limits with checked arithmetic before publication, then publish
hash/counters/key together without fallible work. Every push error poisons finish,
while previous digest/counters/key remain unadvanced. Finish after a valid prefix
is still only a prefix digest; future capture must prove complete SQL enumeration.

The strict descriptive state section has version1, registry_sha256, exactly26 ordered
durable reports (table,rows,framed_bytes,sha256), the one sequence (name,owned_by,
last_value,is_called), and aggregate_sha256. Bound raw bytes to64KiB BEFORE parsing;
all structs deny unknown/duplicate fields and arrays enforce exact count/order.
Hashes are lowercase64hex. Check per-table/global logical row/framed-byte limits,
checked counter sums and feasible minimum frame bytes. Zero-row reports must match
compiled empty-table digest. No rebuildable report or view may enter the section.

Aggregate hash is u32-sized domain edda-tiered-backup-state-v1; raw registry digest;
u32 durable-report count; for each report sized table name,u64 rows,u64 framed bytes,
raw32 digest; then sized sequence name/owned-by,i64 last_value,u8 is_called. Require
all sequence names/link/bounds and aggregate equality. These are caller assertions,
not raw-file or snapshot authentication. The full enclosing manifest still has one
64KiB budget, not another64KiB per section. Migration/extension/role/private audits,
comparison encodings and capture ports remain unimplemented even if it validates.

The gate's independent reference.py compares the named source DDL declarations
with the compiled registry (28tables/171columns) and generates six fixed framing
vectors. This offline helper is not a general SQL parser or live catalog audit.
The shared fixture and row-kernel bodies stay unchanged; the worker must reuse
them and independently reconstruct golden results without fabricated transcripts.

Generated tests use <=64 rows and <=2MiB per generated artifact, no PG, with exact
named selections only. Prove independent reference digests, all kind/NULL/precision/
UTF-8/full-u64/world/time/cube cases; strict composite key order and embedded byte0;
first-fitting/whole-row refusal with poisoned finish; wrong/NULL types and all four
bounds; partial-prefix non-completeness; all26 zero/nonzero reports; sequence ahead/
false/drift; metadata limit/unknown/duplicate/missing/extra/hash/overflow refusal.
No broad suite or inherited 10,050-header test. Run exact five lead kernel controls,
owned exact controls and strict runtime lib/tests Clippy; cargo fmt --all/diff checks.
Use isolated Cargo outputs. No runtime worker or existing fixture is consumed.

NEW gate evidence <=24KiB and worker <=40KiB, combined<=64KiB (separate from earlier
backup component16,604B and S11's fixed packet). Keep complete lossless logs/commands/
exits/source/wiring/reference/binary hashes, failures and preliminary/final limits.
No compiler-to-SHA attestation follows from executable hashes. Return a focused
commit and pending wiring, then stop; lead owns integration/independent review.

Still OPEN: exact SQL catalog/column agreement, typed extraction and server work/
deTOAST/temp limits, same-snapshot typed audit bridge, sequence quiescence, physical
reservation/fresh ledger/exclusions, role/private inventories, TOC/SQL acknowledgement,
quarantine/publication/restore and compatibility. No capture/restore, whole manifest,
physical owner/R/profile/RSS/quota/refund, fit/capacity, adoption or activation follows.
The single1073741824B market pool and236990713146B overall ceiling are unchanged.

PostgreSQL's cube implementation separates logical output/bounds from its binary
header representation; see the primary [cube source](https://github.com/postgres/postgres/blob/REL_18_STABLE/contrib/cube/cube.c).
The logical-bounds contract above does not certify future pg_dump round trips;
that compatibility must be executed on owned fixtures before capture release.
