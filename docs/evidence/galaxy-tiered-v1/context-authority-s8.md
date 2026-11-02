# S8 read-only active authority reuse audit

Received immutable4d043209c78e3bd4872121893477f829cd1b1ffa/original1d813ca
inspection. sql_backend.rs,legacy.rs,construction.rs and edda-commander/online.rs
Git blobs are unchanged between those commits. Worker stayed f63a1e2 with only its
known S6 validation wiring dirty. No edits, builds, tests, payload reads or servers.

## Existing ports to reuse

- OnlineArchive::open (:357) owns archive lock, validates profile/authority/
  generation/physical root plus compatible checkpoint and writer session exclusion
  734781944. Work belongs on that owning Ingest worker, never Reader/Interest or a
  second independently opened archive. Existing capability audit already restricts
  raw/checkpoint ports; no raw grants are needed on query roles.
- read_processed_records (:549) returns <=256 records/4MiB logical raw, verifying
  artifact hash/length/count, slot metadata, event identity and contiguous sequence,
  with before/after scope/watermark rechecks. It is not an exported MVCC snapshot or
  a separately reusable captured-fence completeness certificate.
- tick_with_records (:649) provides verified committed records. Use the same index
  application path for bounded startup replay and committed live pages; do not reread
  whole history per market upload. Current reconcile_construction (:665) loops to
  its whole target; reuse continuity, not its unrestricted scheduling.
- Legacy Store::open_versioned (:122) owns store.lock and validates enrollment/
  restore/SQL-authority markers. sequences/events already locate old records. Its
  read_record (:285) is a lookup, not a fresh integrity proof: it can reuse cached
  batches and lacks SQL reader's no-follow/inode/private-file defenses. A bounded
  owning-worker adapter must revalidate actual sequence/hash/bytes/slot/file identity.
- Existing construction reducer truncates clocks to milliseconds, ignores events,
  advances through malformed input and evicts with truncation. It cannot supply
  context semantics. Reuse read slots/cursor-fence patterns, retaining slot ownership
  across timeout/abort until work actually ends.

## Accepted lead direction; not a released implementation contract

Reuse these two application authorities; no redundant edda-private-journal mirror.
Build a disposable private metadata index incrementally with a fixed background
page/work budget. Page entries/uncertainty/cursor publish together; failed admission
cannot advance completeness. Bind SQL profile/authority/generation/filesystem and
enrollment, or legacy enrollment/physical root/server incarnation, plus mapping
fingerprint. These are cache scopes, not new global database generations.

Lookup is MarketID plus lossless normalized original instant. World/system are
competitors, not filters. Keep matching deferred verdicts too. All candidates at
seq<=immutable capture fence must be proven and agree. Missing, building, gaps,
semantic uncertainty, capacity loss or scope change cannot mean no competitors.
Authority/policy/restart/restore changes invalidate certification and require rebuild.

R30 kernel is snapshot-bound. Freeze an equivalence-tested streaming state/refinal
snapshot binding seam before index implementation. Three selected records do not
prove absence of relevant intervening events. Replay the complete bounded segment,
or use a separately reviewed integrity-bound derivation. Preserve existing event,
world/reset/interleaving/precision and16,384-record/16MiB limits.

SQL selected-record adaptation can compose raw_page(seq-1,1), artifact verification
and exact expected identity inside the owning worker; lookup_receipts alone has no
artifact locators. No new SQL function/grant is inherently required. Legacy needs
its own bounded verified lookup under the owning Store mutex. A read-only store
closure cannot silently become mutable cached authority access.

## Trust, uncertainty, accounting and remaining decisions

Negative enumeration trusts retained archive immutability under established
cooperative ownership. Locks are not WORM storage; selected positive checks cannot
continuously attest unrelated historical bytes. Arbitrary out-of-band mutation
requires full verification/rebuild or a stronger mechanism. Do not substitute stat/
mtime for content proof or claim that this residual risk disappeared.

Malformed/unclassifiable candidate keys require explicit uncertainty barriers or
reviewed narrower ranges. They cannot silently vanish while claiming completeness.
Capacity/expiry cannot drop an adverse candidate while keeping a favorable result
certified; whole-cache invalidation to Building is safe. Source world/clock/gaps
remain uncertain rather than guessed. These policies are lead-owned and must be
compiled/frozen before dependent backend/index workers start.

All market-specific index entries, deferred matches, witnesses, queues, container
and replacement overhead, proof buffers, durable metadata and backups must be
reserved/accounted inside the existing1GiB pool. Construction's old32MiB estimate
and raw page4MiB logical cap grant no extra allowance. Shared original journal
remains under the fixed overall ceiling. No numeric context sub-budget or new
reservation protocol has been adopted by this audit.

Original pending snapshot SHA/clocks/fence survive retries. Existing identical-
latest upload shortcut cannot skip unfinished normalization. No receipt may refresh
observation time or bypass market eviction/expiry markers. Final normalization may
expose only sanitized verified location and original market provenance, never
private authority references; one market store/LRU/resolver remains.

Required fixtures: both authority adapters produce identical enumeration; page/
gap/duplicate/u64 boundaries; timezone equivalence, competing world/system/deferred
matches, malformed key uncertainty; before/after fences/travel/rebind/restart;
SQL artifact/slot mismatch and legacy cached-file replacement; bounded segment;
fixed background work and abort-held read slots; reservation/partial-page/capacity/
expiry safety; original-clock idempotent receipt crash recovery; raw-role denials
and absence of private references in normalized responses. None ran in this audit.
