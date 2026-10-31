# Private inventory observation and receipt evidence

The old projection had one inventory timestamp for independently updated Raw,
Manufactured and Encoded categories. A recent Encoded delta could therefore make
an old, still-complete Raw count appear alongside the recent timestamp. The
synthetic regression reproduced that missing category evidence before this fix.

Private inventory read schema **2** keeps existing `materials`,
`category_complete`, `observed_at`, `transport_gap` and `warnings` fields. Its
`observed_at_scope` explicitly identifies `observed_at` as the legacy latest
inventory-event field across categories. Use each `category_status` entry for
category evidence and ages:

- `evidence.version = 1`, source `private_journal`, event kind, exact decimal-string
  sequence, source `observed_at` and original `received_at_unix`.
- Source and receipt ages are independent. Missing or invalid source timestamps
  stay unknown even when receipt time is recent. Source timestamps may regress;
  collector sequence still controls reduction. Future timestamps produce unknown
  age with `future_timestamp`, rather than being clamped to zero.
- `complete` preserves category completeness at the applied prefix. Confidence
  reports `complete_applied_prefix`, `incomplete` or `unknown`; a transport gap
  prevents a complete confidence claim. It does not certify freshness.
- `stale` and `freshness_policy` are null by default. The optional
  [source-age policy](PRIVATE-FRESHNESS.md) computes staleness per category;
  the mixed-age top-level inventory flag remains null.
  Known ages remain useful without inventing a threshold. Missing category counts
  are known zero only within an authoritative complete snapshot/category.

Category evidence is the latest understood inventory event for that category,
not independent provenance for every retained item. A partial `Materials`
snapshot does not redate omitted/null categories. Trades update both affected
categories. Unsupported/malformed events can invalidate completeness while
leaving the earlier known evidence unchanged. Counts and location behavior are
unchanged.

The checkpoint has an optional `inventory_evidence` envelope, version **1**, with
at most three named categories. Its event kind is a closed enum; sequences must
be nonzero and within the applied prefix, category metadata must refer to retained
inventory/completeness entries, and known times must be bounded RFC 3339 strings.
The existing byte envelope still bounds the whole checkpoint. Missing/invalid
timestamps in raw events normalize to unknown evidence; raw bytes stay retained.

Legacy checkpoints without evidence decode with evidence unknown. The absent
field remains omitted on serialization, preserving the existing exact bytes and
checksum. The legacy global timestamp is never copied into missing category
evidence, and no read synthesizes an original receipt time. Filesystem archive
replay reconstructs evidence from the original `StoredRecord`; SQL checkpoints
persist it atomically with the existing projection. Retry and restart preserve
original source and receipt times.

Parser/reducer versions remain **1** because count, ordering, inventory confidence
and location reduction semantics are unchanged; this is explicitly additive
metadata and a versioned read contract. Collector transport and raw archive wire
versions remain unchanged. Populated new checkpoints require the current reader,
replay and backup codecs. Older binaries with strict unknown-field rejection
refuse them: **old-binary forward compatibility or downgrade is not supported**.
No schema migration, additional SQL privilege, generation activation, public
catalog promotion or cache-interest identity change is introduced.

Verification uses synthetic records and disposable processes/databases:

```sh
cargo test -p edda-commander-state
cargo test -p edda-ingest-api --lib inventory_view::tests
cargo test -p edda-ingest-api --test credential_audiences --test sql_process -- --include-ignored
cargo test -p edda-mcp-server --test bridge_protocol
```

The pure tests include the previously failing Raw/Encoded example, absent,
invalid and regressing times, trade and partial-snapshot scope, bounded version/
category/sequence/time rejection, and exact legacy checkpoint preservation. The
actual API proofs cover duplicate receipt and filesystem/SQL restart; the MCP
protocol proof preserves maximum unsigned sequence precision and strips unrelated
private fields from nested category evidence.
