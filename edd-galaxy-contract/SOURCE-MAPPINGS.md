# V1 source mappings

The lead owns this mapping. Rust source-specific adapters must consume the shared
interfaces and expected fixtures; no dynamic mapping framework is authorized.
Every field carries source/schema/transform identity, optional verified artifact
digest, explicitly scoped record digest, original source JSON pointer and raw
timestamp through `Support`. Root JSON pointer is the empty string. Canonical
ordering never rewrites original array indices. Receipt/import clocks do not
establish freshness. See CONTRACT.md for aliases, conflict rules and promotion.

| Source / field | Canonical destination | Meaning / rule |
| --- | --- | --- |
| Spansh `id64` | directory key address | Unsigned u64, canonical decimal wire/SQL string |
| Explicit adapter world | key world | Full dump declares Live; EDDN retains existing client classification; companion needs trusted session world or stays Unknown. Never infer from name, coordinates or query centre. |
| `name` | directory name | Required nonempty exact label; names are not identity aliases |
| `coords.{x,y,z}` | directory XYZ Ly | Finite actual coordinates; retain source numeric values if f64 loses precision |
| `date` | system field clock | Source UTC time, missing/null unknown |
| `population,allegiance,government` | external system metadata | Zero is observed; null/omission preserve retained winners |
| `bodies[].bodyId` | body identity | Preferred game-body ID within world/system |
| `bodies[].id64` | body address, fallback identity | Retain both; promote only with explicit shared id64 witness |
| `bodies[].name,type,subType` | body fields | Source labels; no scientific quantities inferred |
| `bodies[].mainStar,spectralClass` | body fields + derived metadata | Recompute primary class after retained-body reconciliation; contradictory main-star claims set ambiguity |
| `bodies[].isLandable` | body landable | False differs from unknown |
| `bodies[].surfaceTemperature` | body Kelvin | Source-specific Kelvin mapping; reuse bounded domain type |
| `bodies[].materials` | atomic material percentages | Normalize supported identifiers as existing consumers; retain original spelling in `eddington.spansh-v1/materialSourceNames` evidence, separate from all raw Spansh field names |
| `bodies[].parents` | source parent chain | Source kind and game ID, including unresolved ancestors |
| Body `updateTime` | body field clock | Missing/null unknown; never inherit system freshness |
| Top-level/nested `stations[].id` | stable station market ID | Unsigned, world scoped; retain nested parent-body association as a stamped fact |
| Station `name,type,carrierDockingAccess,services` | station fields; name/type/docking also emit MarketContext | Station updateTime; explicit empty services list is observed empty |
| Station `market.commodities` | commerce commodity snapshot | Whole supplied list; missing/null emits no snapshot, empty emits authoritative empty |
| Market `supply,demand,buyPrice,sellPrice` | stock,demand,buy_price,sell_price | Nonnegative integral values; zero differs from unknown; other values remain market extensions |
| Station `shipyard,outfitting` | auxiliary commerce snapshot | Separate lifecycle, source-specific inventory payload; never inside detail extensions |
| Commodity `name` | normalized commodity map key | Existing symbol normalization; reject conflicting normalization collisions |
| Source `timestamps[field]` | exact field clock override | Valid exact field-name entry overrides object clock; null is unknown; invalid supplied time defers |
| Independently dated `signals,market,shipyard,outfitting` | own clock | Their own updateTime, missing/null unknown, never inherited |
| Other system/body/station fields | owning source namespace extension histories | Preserve names, semantic values, partial object patches, time/support; never drop omitted members |

Spansh's documented naive UTC timestamp format is parsed as UTC by that adapter;
canonical timestamps are RFC3339 UTC with nanoseconds. Other sources must declare
their format rather than invent a timezone. Parent/body association time uses the
source container field clock. A station metadata updateTime is not proof of a
carrier location observation: position time remains unknown unless an explicit
source position clock exists. A market snapshot has its source system location at
observation time, distinct from the market's current supported position.

EDDN and companion commodity adapters map their documented supply/Stock, Demand,
BuyPrice and SellPrice to the same values, keeping unsupported market fields in
market extensions. EDDN payload time and companion game timestamp establish snapshot
time; captured/received clocks remain receipt evidence. Strip credentials, collector
IDs, commander IDs and unrelated transport fields from normalized market provenance.
Known station/market display aliases (`StationName`, station name/type/docking
fields) go to MarketContext with their own time/support; never copy them into
snapshot value/extensions or its identity hash. Original companion files retain
their existing authorization until migrated.

Unverified/differently named scientific units stay source-specific. Do not equate
dump distanceToArrival with journal light seconds, radius with journal metres,
or unlike orbital/gravity units. Preserve the original names, units/semantics and
values in extensions until a verified forward mapping exists. Missing never means
zero. Body/station lists are partial membership observations, never deletion lists.

Recognized market snapshots are extracted at every supported system/body/station
nesting location. Unexpected nesting, unknown market-like names/content or JSON
inspection failures defer the source system atomically and report artifact/ordinal
for recovery. Recursively inspect objects, arrays and JSON-looking strings; encoded
JSON parse/depth errors fail closed. No raw quarantine bypass or market copy in
extensions is allowed. False positives are visible deferred outcomes. The detector
cannot prove recognition of every future schema.

Legacy conversion expands existing retained per-field stamps before adapting;
newer winners must survive. Preserve unavailable legacy raw/schema evidence as
explicitly unavailable, with stable hashes labeled `legacy_observation`. The old
year-1 missing-time sentinel becomes unknown, with original stamp evidence retained.
V1 does not coalesce the existing EDDN overlay into baseline chunks or change its
scope. Reconcile its current committed fields under the façade's snapshot.


Supported station commerce-clock overrides are consumed with their extracted
market/shipyard/outfitting facts; original timestamp strings remain in Support.
Remove only those consumed entries from the detail timestamp-map extension.
Preserve and inspect all remaining clock-map content. A recognized override with
no corresponding extractable snapshot remains an explicit deferred record rather
than silently losing clock evidence or inventing an empty snapshot. Unknown
market-like clock content and malformed times also defer. Explicit null clocks
still mean unknown, never a parent or receipt freshness substitute.

Generated material spelling evidence is in the reserved `eddington.spansh-v1` namespace;
a raw `materialSourceNames` field stays independently in `spansh`. The dedicated
station-parent history and late-witness coalescing rule are specified in CONTRACT.md.
The adapter exports SPANSH_TRANSFORMATION=edd-spansh-canonical-v2 for import bindings;
workers must use the executable constant rather than copying a version string.
Canonical body/station lists are ordered by canonical identity; original source
array pointers remain unchanged in provenance. Both stored detail representations
normalize to that same order before response construction.

The narrow preflight/import path may consume the strict parser's complete original
record digest through spansh_directory_with_raw_digest; it labels that witness
RawRecordBytes and does not reserialize the full body/station tree to hash it again.
The Value-only adapter retains CanonicalSourceJson scope. A projected header's hash
must never be mislabeled as the original complete-record digest.
