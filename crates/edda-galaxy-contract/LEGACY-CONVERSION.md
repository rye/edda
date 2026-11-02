# Retained-baseline conversion boundary v1

Owner: lead integrator. This freezes the bounded read and field-evidence bridge,
compiled under tests in `edda-galaxy/src/retained_baseline.rs`. It changes no running
reader, writer, migration, grant or artifact. Full canonical conversion, commerce
handling, durable progress and operator execution remain separate integration work.
No dependent conversion worker is released by this boundary alone.

## Existing authority and read interface

Reuse the old `Record { system, stamps }` after `unpack`, before any query overlay.
`read_system` and `read_body` are presentation paths: overlays change values without
rewriting the baseline stamps, and material presentation can normalize keys. They
are unsuitable conversion inputs. Fresh Spansh field clocks are also unsuitable:
legacy winners come from independent retained stamps, not `date`, `updateTime` or
`timestamps[field]` values inside the reconciled system.

The crate-private interface is:

```rust,ignore
async fn read(
	tx: &mut Transaction<'_, Postgres>,
	address: SystemAddress,
) -> Result<Option<Retained>>;

struct Retained {
	reference: Reference,
	system: Value,
	stamps: BTreeMap<String, Value>,
}
struct Reference {
	key: SystemKey,
	chunk: String,
	ordinal: u8,
}
```

The old baseline is explicitly Live: its historical writer projects into Live and
its reference key has no world dimension. Returned keys say Live; this is not a
fallback for Legacy/unknown-world records. Unsigned addresses remain lossless.
One indexed joined read returns current reference, payload and declared sizes in
the caller's RR/serializable snapshot. Default READ COMMITTED refuses. No exclusion,
row lock, transaction mode change, commit or SQL mutation is performed by the bridge.

Admit at most65MiB compressed bytes before transferring the payload; decoded bytes
must match the positive declared length and stay within64MiB. This accommodates
existing single-member GzEncoder output. Verify CRC/trailer, exact single-member
compressed EOF, decoded SHA against the chunk token, declared1–64 member count,
ordinal, uniqueness of encoded system identities and selected reference identity.
The outer stored envelope is strict. Reuse `unpack`, then require its stamp envelope
to repack identically; unused, malformed or unsupported compact provenance defers
rather than disappearing. No old decoder behavior is replaced by this prototype.
A chunk hash proves exact retained envelope bytes; it is not an original dump hash.

## Field evidence

`field(record, stamp_key, value_pointer, mapped_value)` returns a typed `Fact<T>`
plus the explicit retained-envelope pointer and legacy stamp key. This is a typed
provenance primitive, not a mapping engine. The source-specific caller still owns
value/unit normalization and referential mapping; no canonical converter exists
merely because a field can be stamped.

The bridge derives the identity-keyed stamp path from the supplied actual pointer
and compares it to `stamp_key`. JSON-pointer escaping is strict; array indices are
canonical; traversal is bounded to4KiB/128 segments. Legacy bodies/stations use
identity keys, while their retained arrays use positions. Unknown objects, materials
and parents are atomic fields. Only the historical signals/market/shipyard/outfitting
wrappers recurse. Containers have no field stamp; missing stamps refuse. Do not
borrow a body/station timestamp to invent member-association freshness.

Examples:

| Actual pointer in retained system | Expanded stamp key |
| --- | --- |
| `/name` | `/name` |
| `/bodies/0/name` for bodyId1 | `/bodies/body:1/name` |
| `/bodies/0/materials` | `/bodies/body:1/materials` |
| `/bodies/0/stations/0/market/commodities` for station55 | `/bodies/body:1/stations/55/market/commodities` |
| `/future~1a~0b` | `/future~1a~0b` |

Use `[normalizedWinningClock, originalSource]` from the expanded stamp. The exact
old year-1 sentinel becomes unknown observation time; retain that legacy stamp in
`original_timestamp`. Its spelling is the retained normalized clock, not a claim
that original game timestamp syntax survived. Preserve the source label exactly;
a label that happens to look like a SHA is not verified artifact identity.

The stable witness is SHA-256 of canonical JSON for this tuple:

```text
[SystemKey, legacy_stamp_key, original_retained_field_value, legacy_clock, original_source]
```

Chunk hash, ordinal, current array index, receipt time and import time do not enter
that witness. Unrelated member insertion or compaction therefore cannot refresh the
field. Support uses schema `edda-legacy-baseline-expanded-v36`, transformation
`edda-legacy-field-v1`, `LegacyObservation` digest scope and no artifact SHA. Its
source_path is `/stamps/<escaped legacy_stamp_key>`, a real pointer into the expanded
stamp map. The separate `retained_pointer` addresses `/system/...` in that envelope.
Do not relabel either as an original source-array pointer or raw-record digest.

Shared fixture `tests/fixtures/legacy-baseline-fields.json` has independently
computed Python witness hashes, explicit per-field clocks, an unknown clock,
escaped fields, u64::MAX, scientific numeric spelling and an empty commodity list.
Tests compare exact first reads and witness hashes, and preserve the distinction
between logical stamp identity and changing array position.

## Conversion coordination and unresolved dependent contracts

Old writers/compaction share advisory transaction lock3671360037. Future conversion
must acquire that old exclusion before MARKET/directory/root locks, capture and
recheck the old chunk/ordinal, then publish new details and conversion_progress
atomically. No old reference, chunk, source or newer overlay is removed by copying.
Delta passes revisit changed references; missing old references never delete new
facts. Retained islands bypass fresh region18 selection and get their separate
presence flag, not fabricated dump coverage counts. Final quiescence/replay/restart
is an operator procedure, never an automatic server action.

The read gate originally left these dependent contracts open. LEGACY-MAPPINGS.md
now freezes the first non-commerce relationship mapping; commerce remains open:

- Reuse alias reconciliation, material spelling evidence and exact numeric codecs.
  Containers lack observation clocks, so structural parent evidence must explicitly
  retain uncertainty. No name-based alias or invented parent timestamp is allowed.
- Wrapper leaves can have different winning clocks/sources. In particular, the
  commodity-list stamp and `market/updateTime` stamp are independent. They are not
  an original whole snapshot merely because both now appear in one retained object.
  Freeze a truthful composite/deferred outcome before converting such commerce.
- Recognized commerce must enter the separate market lifecycle; suspicious unknown
  commerce defers. No payload, clock map or disguised copy enters new chunks or
  their extensions. Legacy rollback authority stays retained under its approved
  overall accounting until explicit retirement; this bridge deletes nothing.
- Keep EDDN capture/scope/name resolution and newer overlay facts unchanged. Test
  stale conversion versus newer field winners, changed references, pack/unpack,
  recovery, grants, backup and capacity before any operational conversion.

These are lead-owned technical contracts, not unresolved user budget/scope choices.

The subsequent bounded non-commerce mapping and guarded storage contract is in
LEGACY-MAPPINGS.md. It adds typed mappings and explicit untimed relationships,
while commercial records still defer without progress. This does not close the
operational converter gate. LEGACY-PROGRESS.md adds the separately reviewed
compiled binding/registration contract; it does not activate a converter.
