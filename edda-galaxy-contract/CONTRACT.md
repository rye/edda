# V1 integration contract

Owner: lead integrator. This package must pass independent review at an exact
commit before dependent workers start. Runtime acceptance remains a separate step.
This file supersedes older draft README statements where decisions were pending.

## Product decisions

- Initial dump import: dump-wide identity/name/XYZ index; Inner Orion Spur details.
  Region classification uses actual XYZ and the pinned X/Z grid. Market coverage
  is independently partial, not a complete or current galaxy-wide snapshot.
- One commodity query: resolve explicit XYZ or the commander's confirmed location,
  then run `CommodityQuery` against one reconciled market state. Dump, EDDN and
  companion Market.json are input adapters, never query/visibility selectors.
- One 1,073,741,824-byte market allocation. It includes values, provenance, TOAST,
  indexes, history/latest copies, ordering/coverage/access records, staging,
  replacement allocation and retained market backups. Shared immutable source and
  legacy rollback artifacts plus WAL count toward the overall 236,990,713,146-byte
  ceiling. No public/private market split exists. Non-market commander data and
  query-centre context retain their authorization; credentials/commander identifiers
  do not enter market provenance. The user's clarification supersedes the handoff's
  private-market requirement. It does not approve any live load or source retirement.

## Canonical fields and identities

`canonical.rs`, `envelope.rs`, `market.rs`, `SOURCE-MAPPINGS.md`, `rules.json` and
`market-reconciliation.json` are the shared interfaces/vectors. IDs serialize as
canonical decimal strings, without leading zeros, through u64::MAX. SQL uses the
same constrained text domain; world is always part of keys. Coordinates are finite
f64 Ly within ±10,000,000. Preserve source decimal coordinates separately whenever
the source JSON numeric values cannot round-trip through f64 without change.

`Fact` ranks by normalized UTC instant then recursive-key-sorted JSON SHA-256,
matching the existing retained store's winner tie rule. A field's support belongs
only to its winning (normalized observation time, semantic value hash). Union
support only for that exact pair. A newer observation replaces older support even
if its value repeats; otherwise intervening conflicting values make support depend
on arrival order. Superseded field observations are not a field-history store.
Unknown time ranks below known time. Missing/null source fields preserve
the previous supported fact. Receipt/download/import clocks never establish fact
freshness. Supported times normalize to nanosecond UTC, years 0001–9999; unsupported
precision/ranges defer with original source preserved. Raw timestamp text and
digest scope remain explicit in provenance. Unavailable raw artifact digests stay
absent; legacy semantic hashes must never be labeled raw-record-byte hashes.

Each body's/station's identity has source support. Parent chains preserve source
kinds and game IDs without inventing missing ancestors. Station body association
is an independently stamped fact. Prefer bodyId; retain id64 too. A fallback body
address can promote to gameBodyId only through an explicit shared id64 witness in
the same world/system. A witness may bridge two already-retained records, one
keyed only by game ID and one by body address. Coalesce both records through the complete bijective witness
map, preserving their field winners, support and extensions, then remap station
parents atomically. Conflicting address/game-ID witnesses defer the input; names
are never alias evidence.

Station-parent identity promotion can change equivalence and hash-tie ordering of
previous observations. Retain bounded original parent facts as the focused
`extensions["edda.v1"]["parentBodyEvidence"]` history; each Value is its original
BodyIdentity, with original time/support. Seed it at adaptation/conversion, merge
histories, normalize identities through retained explicit witnesses, then derive
the supported parent winner. Do not merely rewrite the last winning parent and
lose provenance from a formerly distinct observation. The normal 256-observation/
256-support and aggregate byte caps apply; overflow defers atomically. This is
relationship lineage required for lossless promotion, not general field history.
Implementation-generated evidence uses reserved namespaces, never source field
names inside the `spansh` namespace. Unknown source fields with identical labels
must survive independently. Within/across batches, repeated system
IDs reconcile by these same field rules, not first/last record order.

Unknown extension objects may be partial. Keep their stamped observations in the
owning domain's source namespace; do not replace an unknown object and lose omitted
members. Arrays inside an explicitly supplied supported fact are atomic values;
body/station member lists are partial and never delete omitted entities. Source
empty/null/missing remain distinct inputs. Unknown null patches do not erase older
extension observations. Extension histories and fact support have 256-entry caps;
overflow defers atomically. Never silently truncate support to an arrival-dependent
subset. Permutation/replay equivalence applies to successfully admitted sets;
a cap-exceeding set cannot be reported completed regardless of arrival order.
The 64 MiB system/chunk caps still apply.

Bounded import composition uses explicit SQLx `Transaction` parameters. Additive
`ingest_index_tx`, `ingest_details_tx` and `ingest_index_batch_tx` APIs may join
that typed outer transaction through savepoints; the existing connection-taking
APIs continue to require idle connections. A savepoint release never establishes
durability: the importer commits canonical writes, duplicate accounting and its
database checkpoint together in the outer transaction, then publishes any file
receipt. Literal untracked BEGIN remains refused. Cancellation/rollback must
preserve the previous complete batch and checkpoint.

Index batches contain 1–1024 whole directory/evidence pairs and at most 8 MiB of
serialized logical input. Preserve source order for repeated identities and the
same deterministic reconciliation as individual calls, within/across batches.
An all-new-identity fast path may group descriptors and bulk insert rows under the
directory lock. Any retained identity uses the normal reconciliation/move path.
Acquire directory before sorted world/root locks, then sorted cells; never hold
a root before acquiring directory. Fast paths must not create detail membership
or copy observations into the old EDDN entity name/position projection.

Promotion is source-specific Rust code, not a dynamic mapping framework. It derives
supported values from retained extension observations, preserves original support/
time, reconciles against the supported field using the same rank, and retains the
original extension evidence where conflicting/partial meaning would otherwise be
lost. No reverse demotion or silent unit conversion is allowed.

## Source field clocks and retained facts

For fresh Spansh system fields use `date`; for body/station fields use that object's
`updateTime`. A valid exact field-name entry in `timestamps` overrides the object
clock. An explicit null field clock is unknown. Invalid supplied times defer the
input. Signals, market, shipyard and outfitting use their own `updateTime`, with
missing/null unknown rather than inheriting parent freshness. Unknown nested
fields preserve their raw internal time values without guessing their semantics.

Canonical body temperature is Kelvin and materials are source percentages. Other
scientific quantities remain source-namespaced until an explicit verified mapping
exists. In particular, do not equate dump distanceToArrival with journal light
seconds, dump radius with journal metres, or unlike orbital/gravity units.
Materials are an atomic reported composition fact, not proof of survey completeness.
Normalize known material identifiers as existing readers do and preserve original
source spelling in evidence. Never substitute zero for an absent quantity.

Primary star classification is a derived projection in external system metadata.
After reconciling retained bodies, `refresh_primary_star_class` derives it from a
singular explicitly mainStar body with supplied spectralClass and that field's
clock/support. Multiple mainStar claims or an explicitly non-Star mainStar body
set the ambiguity flag and clear only the derived classification. Body facts stay
retained. Omission never deletes a body or selects another primary by name/ID.

Legacy baseline conversion consumes complete retained records and their expanded
per-field stamps, not raw dump values alone. Preserve the original winning field
time/source. The old year-1 missing-time sentinel becomes unknown with its legacy
stamp retained as evidence. Existing entity provenance's observation hashes retain
`legacy_observation` scope. For legacy baseline fields without observation hashes,
derive a stable witness from world/entity/field/value/time/original-source, labeled
as a legacy observation, not a fabricated original raw record. Preserve unsupported
original information and report already-unavailable legacy schema/raw evidence.

## Storage and transactions

`sql/details.sql` fixes relation identities and FKs. The directory is only
world/address/name/XYZ. Directory evidence uses a shared source descriptor plus a
dominant record/time stamp and sparse name/position exceptions. Each exception
preserves the full `Fact<()>` support set; source coordinate evidence is separate.
These unit-valued facts transport stamps only: directory reconciliation constructs
real name/position facts, ranks their values and carries the resulting stamps.
A unit/null placeholder must never be reconciled as an incoming name or position.
No long artifact/schema strings are repeated in every dump-wide directory row.

Migration 0043 adds `sql/system_residency.sql` without changing the existing
chunk format. In an unpacked cell, each member has either complete rows or one
`system_packed` envelope with exactly that world and address. The
`(world, region)` index groups packed systems by the classifier result on
baseline XYZ, using bucket 0 for unclassified positions. New leaves use
per-system envelopes. Existing chunk-packed cells can still be read, written
or explicitly converted as a group. An individual residency change requires a
leaf with independent authorities.

Mutable system metadata remains external in all representations. `PackedDetails` contains
only complete body/station trees and keys. Unpacked system_detail rows carry exact
body/station counts; body_detail/station_detail carry complete typed facts,
relationships and extensions. Metadata is assembled under the same snapshot, not
duplicated in a packed payload. Exactly one tree representation is authoritative
in committed application state. Packed JSONB uses LZ4/EXTENDED with catalog support
audits; compression/out-of-line placement is not guaranteed.

Physical extension encoding (lead decision from the first SQL round trip): each
Extension object carries `encoding: "source-json-v1"`; each observation's `value`
is the JSON serialization of its original Value, stored as a JSONB string. Decode
it before constructing canonical types. This preserves arbitrary numeric precision
and source numeric spelling that JSONB may otherwise rewrite, keeping conflict
hashes stable. Both packed body/station extensions and separate domain extension
columns use this same focused codec. Metadata extensions use it as well. Directory
source_coordinates stores a JSONB string containing the entire original Fact<Value>.
Other typed fields retain their typed JSONB representation. This is a storage
encoding, not another authority, source mapping engine or query wire format.
Validate market exclusion before encoding and after decoding; string encoding is
never an exemption from inspection. Enforce the 64 MiB system/chunk ceilings on
the encoded replacement as well as the logical canonical aggregate, counting all
escaping/marker overhead. Workers must use the shared storage codec, never deserialize
physical extension values directly as canonical source JSON. The first runtime
slice's SQL round trip includes exponent and high-precision unknown numbers.


Cell precision, origin, child order, IDs, root size and thresholds are defined in
the crate README/constants. Bounds remain outside payloads. Addresses are input-
order independent; the split tree may depend on history. V1 never merges cells.
Hard 64 MiB encoded ceilings include the envelope. Unsplittable overflow defers;
it never drops members or bypasses reservations. Roots use baseline retained XYZ.
EDDN remains an independent overlay until V2: it does not silently repack/move
baseline chunks. Current overlay location and baseline membership may therefore
differ; read both consistently and never assume an overlay correction has moved
the retained baseline's cell.

Writer lock order: market budget lock when commerce is involved, directory-writer
advisory lock for index/evidence changes, spatial root advisory locks, existing
chunks, then system keys. Root/world order is Rust World
order live, legacy, unknown then signed XYZ roots; chunk order is compact bytes.
Determine/recheck membership after locking roots. Coordinate corrections acquire
both old/new roots in this order. Do not acquire old entity locks while holding
new chunk locks. Independent EDDN overlay writers retain their existing lock order.
The crate exports exact global keys and `Cell::root_lock`: biased 15-bit root axes,
two world bits and disjoint 0x4544 prefix. Accepted coordinate roots fit without
hashing/collisions. Sort world/signed roots before acquiring these keys. Staging
uses `address_bits/address_from_bits`, never signed numeric truncation.


The storage transaction wrapper owns its connection/transaction and dirty-chunk
set. Before commit it validates canonical types/digests, calls `assert_chunk` for
every old/new dirty chunk, and forces deferred FKs. No worker exposes a commit path
that skips this guard. Direct owner/admin SQL corruption is outside application
guarantees. The guard is intentionally not an expensive per-body deferred trigger.
Build replacement rows/payload in the same transaction, validate, then delete old
authority and publish membership/state. Cancellation/error rolls back. Reserve old
MVCC tuples plus replacements/index growth/WAL and include their measured peak.

Facade reads own a REPEATABLE READ snapshot across index, membership, tree,
metadata and overlay. Reuse `edda_pg_session::ensure_idle_connection`; reject outer
SQLx and literal-BEGIN transactions instead of silently using READ COMMITTED or
upgrading a savepoint. Retry the whole operation on serialization failure within
the existing request deadline. No data lookup precedes the snapshot.

## Markets

`MarketHead` is the source-independent winner/no-resurrection reference reducer.
Missing/null source commodity lists emit no snapshot. An explicit empty list is an
authoritative empty snapshot. Resolve a market's head before stock filtering,
distance ordering or LIMIT, in both sparse/spatial implementations. A latest zero,
empty, unknown-stock or evicted payload must never fall back to older availability.
Preserve observation location; require inventory location to match the latest
supported position and its time to be at least that position observation's time.

Every accepted payload is younger than 30 days by observation time. Exact cutoff
is expired; future/unknown observation times are not current observations. Persist
a monotonic retention-clock high-water before expiring markers so clock rollback
cannot resurrect expired data. Reads touch LRU only and cannot extend age. History
retains original boundaries/times/support. Equivalent observations deduplicate by
world/market/kind/time/location/canonical payload while retaining support.
`MarketObservation::payload_digest` hashes only location plus commodity snapshot;
world/market/kind/time are the surrounding key. Station naming/type/docking and
position are independently reconciled `MarketContext` facts, never identity inputs.
`MarketObservation` and SQL observation rows have no station-name field. The current
view joins display naming from station_context. Adapters extract known naming
aliases into context before payload construction, rather than retaining copies in
snapshot extensions. Missing context cannot replace a known name or rehydrate an
evicted snapshot. Auxiliary observations use the same separation of context.

Eviction unit is a market across its retained snapshot kinds. Keep one latest
time/hash marker per market/kind until its 30-day age deadline; equal/older replay
cannot rehydrate an evicted current payload. At deadline all older candidates are
also expired, so markers can expire. Keep bounded coarse retention-gap metadata;
history returns gaps/age cutoff even when no payload survives. If markers plus
metadata exhaust allocation, refuse new admission rather than evict required
ordering information. No permanent unbounded tombstone catalogue is allowed.
`sql/markets.sql` enforces clock-floor and head-count ownership. Query roles select
age-filtered `retained_history` and exact-head `current` views rather than raw
observation payloads. Age uses max(statement clock, persisted floor), preserves
nanoseconds and expires exactly at the 30-day boundary.


Recognized market/shipyard/outfitting snapshots are extracted into commerce
observations; never retain copies inside chunks or extensions. Commodity snapshots
use typed values; auxiliary dump inventory retains its source-specific payload in
the same lifecycle without inventing a module registry or another commodity query.
Only companion Market.json feeds this lifecycle; other companion files retain their
existing contracts. Unknown market-like content or inspection errors defer the
source system with recoverable artifact/ordinal evidence; no hidden raw quarantine
or bypass of the market budget is allowed.

The existing API resolves its centre once, then calls the same `find_commodity`
interface. A narrowly audited query role may update only market last-access/clock
bookkeeping, not observations or commander data. Detail reads remain read-only;
commodity read-and-touch uses one owned repeatable-read transaction. No executable
SECURITY DEFINER capability or broad write grant is introduced. Reader/grant tests
must demonstrate the exact allowed columns and deny all other writes.

The allocation fields are disjoint charges; each owned inode/relation is counted
once in the overall ledger, and market bytes are a subset of that overall total.
Charge an entire retained market-bearing backup if its market allocation cannot
be independently attributed. Unknown/future-time snapshots defer with source
identity for recovery; expired snapshots receive an explicit expired disposition.
Neither is fabricated as a current empty market.

The budget is cooperative admission, not an absolute filesystem quota: serialize
market mutation/eviction, measure allocated heap/TOAST/index/file blocks, charge
pending reservations and keep 64 MiB of the 1 GiB for in-flight/replacement growth.
Single snapshot cap is 2 MiB; a write batch is at most 8 MiB encoded payload.
Post-write allocation is rechecked; stop on reserve exhaustion, excess allocation,
stale accounting or insufficient overall/free-space headroom. PostgreSQL rollback
and eviction do not shrink allocation immediately. External writes, index growth,
WAL/checkpoint behavior and sampled peak accounting remain explicit residual risks.
The overall 20 GiB margin is additional and cannot be spent as retained payload.

## Import and source integrity

Bind source SHA, classifier, parser, transformation, contract version/fingerprint,
world and independent index/detail selection. The contract fingerprint is a
pinned revision identifier. Change it deliberately when contract semantics
change. Checkpoint only committed outcomes.
SourceSeen is rebuildable UNLOGGED staging, never authoritative data: address bits
encode u64 losslessly in bigint and track first ordinal/first selected ordinal so
replay of the same ordinal is not miscounted as a duplicate. No full converted copy
or global generation scheme is required. Count staging/index/WAL peaks in admission.

After an unlogged-stage crash loss, reconstruct the scanned prefix from the pinned
source before continuing; skip canonical conversion for the already committed
prefix. Commit-before-checkpoint replay is idempotent and preserves winner/support
sets. Repeated IDs, including conflicting values across batches, use the same
reconciliation rules. Report record counts separately from unique systems.
Parser and decompressor EOF plus all required commits are necessary for completion;
invalid/deferred records keep coverage partial. Market expiry is an explicit market
outcome, not a fabricated snapshot or proof of full market coverage.

The first full-source operation is a read-only count/size preflight with bounded
reports, artifact identity/hash, versions, selected raw bytes and exceptional
records. Uniqueness stays unverified unless actually measured with bounded external
state. Collect bounded identified samples for physical index/detail measurements;
do not forecast from the old biased prefix or from synthetic distributions.

## Migration, compatibility and operator ownership

Lead alone registers additive migration 0039 (or the next available number), its
checksum/shape audit and grants. Do not edit 0036–0038 or their recorded shapes.
The new schemas have their own additive registry; old galaxy audits remain valid.
Migration registration neither converts data nor activates new application reads.

Inventory/copy all retained old baseline winners, including retained islands outside
region 18. Label them separately from the region-18 dump selection. Leave edda_catalog
and its prepared-source/hydration authority intact. EDDN capture/admission/overlay
continue with the frozen existing scope and name-resolution projection; a global
directory must not widen that scope. Query reconciliation preserves newer overlay
facts, including separate system/body/station facts, under its owned snapshot.

Conversion records the old immutable chunk/reference token per system. Recheck
changed/new references in bounded delta passes; omission/deletion of old references
does not erase canonical facts. Final cutover requires the operator to quiesce old
baseline imports/maintenance and restart old projectors with the integrated writer.
Keep capture running and pin its finite replay range; replay/checkpoint the gap.
No implementation tool stops/starts those processes. The new market writer retires
only old market projection writes; other EDDN overlay behavior remains. Common
market conversion imports old public observations plus authorized Market.json
history using observation time, including zero/empty snapshots, not receipt order.

Keep existing external API/MCP query names/arguments and authentication. Existing
read_system/read_body and API/MCP find_commodity enter the façade after explicit
operator activation. Catalogue get_system/get_body/coverage/material-search adapters
must preserve their prepared-source generation/hydration contracts; route new
retained detail access through the façade without claiming catalogue completeness
or discarding existing evidence. No-source-download query behavior remains.

Before activation, rollback leaves old authority untouched. After V1 writes, old
market projections cannot be assumed current: retain the V1 market path when
rolling back detail layout, or replay/convert new writes before any binary rollback.
Do not promise lossless old-binary rollback without that tested procedure.

Schema-only galaxy backup must include new index/evidence/metadata/chunks/membership/
unpacked tables, commerce history/head/clock/gaps/access and migration registries.
Quiesced format5 companion backup remains exact for original files/receipt clocks.
Extend runtime schema allowlists deliberately; do not claim existing runtime backup
already supports V1. Restore validates hashes/schema, reapplies age/clock/budget
rules before exposing market data, reprovisions grants and preserves retention gaps.
Artifacts/capture/checkpoints are separate backup inputs, not silently restored.

Build/test without activation. Deliver exact integrated SHA, commands, actual
validation results, measured preflight/physical storage/throughput, fresh free space,
peak/margin/stop conditions, recovery/checkpoint commands, cutover and rollback
limits before requesting substantial live-load approval. Source retirement always
requires its own explicit approval after conversion/integrity verification.


## Query interfaces and compatibility

Internal typed boundary: `CanonicalInput` from an adapter, `SystemRead` from the
snapshot façade, `PackedDetails` for tree authority, `CommodityQuery` for the one
market search. `SystemRead` reports index/detail coverage independently. A missing
detail tree with a present directory entry means indexed-only, never an empty or
complete system. Unknown facts use null/absence, never fabricated zero/time.

Existing Rust entry points retain their signatures:

```rust,ignore
async fn read_system(db: &mut PgConnection, address: u64) -> Result<Option<Value>>;
async fn read_body(db: &mut PgConnection, address: u64, body_id: u64) -> Result<Option<Value>>;
async fn find_commodity(db: &mut PgConnection, query: &CommodityQuery) -> Result<Value>;
```

Activation is an explicit connection option `edda.galaxy_layout=tiered-v1`; absent
means legacy. Reject unknown nonempty values. The operator configures the query
pool and restarts the application; migration alone never sets it. Tiered dispatch
checks this setting before any data lookup and owns the complete snapshot. No
fall-back to legacy market stock after a tiered empty result is allowed.

The system/body compatibility projection preserves existing source field names
(`id64`, `coords`, `bodyId`, `surfaceTemperature`, `materials`, etc.) and adds
independent coverage metadata. Material keys remain lowercase for read_body.
Source extension patches are materialized by `Extension::reported_value`, with
supported fields taking precedence; full original patches/support stay in canonical
storage. No market snapshots are reconstructed into regional detail responses.
For example, an indexed-only system can return:

```json
{"id64":"18446744073709551615","name":"Synthetic Contract Alpha",
 "coords":{"x":0,"y":0,"z":0},"details_available":false,
 "index_coverage":{"status":"partial","committed_records":100},
 "detail_coverage":{"status":"partial","region_id":18,"committed_records":10}}
```

These coverage snippets are examples, not whole typed receipts: the full internal
shapes are in `interfaces.rs`. All address values in new wire fields are canonical
strings; existing catalogue numeric encodings remain compatible at its boundary.
The commodity response retains `results`, `world`, `coverage`, `limitations` and
`query`. Empty results are `{ "results":[], "world":"live", "coverage":"partial" }`
plus existing query/limitations fields, irrespective of which adapter supplied the
winning observations. History explicitly reports age cutoff and retention gaps.

MCP Catalog adapters retain `system(LookupArgs)`, `body(BodyArgs)`,
`coverage(CoverageArgs)`, `resolve_center(PublicCenterSelector)` and
`search_at_generation(SearchArgs, PositionLy, metadata, generation)` signatures.
Their `edda_catalog` prepared-source generation/hydration facts stay authoritative;
tiered evidence augments retained detail resolution and does not fabricate catalogue
coverage or pagination generations. Material search retains generation checks and
never triggers downloads. Any changed resolution ordering needs a lead contract
revision and equivalence fixtures before parallel work consumes it.

Market physical Value encoding follows the same source-json-v1 convention as
focused detail extensions. Each commodity-root/per-commodity source namespace Value
is physically wrapped as {encoding:source-json-v1,value:serialized-original-JSON};
typed commodity fields remain directly queryable. Auxiliary source-specific Values
use that wrapper as a whole. Decode before semantic hashing/reconciliation/history
or query responses. Logical and encoded byte caps both apply; no hidden market
copy enters details. MarketClock::classify_observation and
compare_observation_rank are the shared age/rank kernel for all snapshot kinds;
callers bind world/market/kind before comparison. Receipt clocks preserve known
source capture/reception evidence and never establish stock freshness.
