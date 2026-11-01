# Draft source mappings and unresolved schema consumers

These mappings describe draft canonical interfaces, not an implemented adapter.
Every mapped field keeps source/schema/transform identity, artifact and record
SHA-256, source JSON pointer and original timestamp in `Support`. Fact time is a
parsed instant; unknown stays `None`. No receipt/import time substitutes for it.
Source JSON pointers identify the original record, including raw array indices.
Canonical ordering does not rewrite the provenance pointer.

| Source / field | Canonical destination | Meaning / rule |
| --- | --- | --- |
| Spansh `id64` | directory key address | Unsigned u64, canonical decimal wire/SQL string; no signed bigint |
| Explicit adapter world argument | directory key world | Dump importer must declare live; never infer another world from a name |
| `name` | directory name | Required nonempty exact source label, no fuzzy identity |
| `coords.{x,y,z}` | directory position Ly | Actual finite coordinates; preserve exact decimal lexemes separately if f64 loses precision |
| `date` | system-field observation time | UTC source string accepted by source-specific parser; missing/null unknown |
| `population`, `allegiance`, `government` | metadata fields | Typed observed values, including zero; null/omission preserve previous winners |
| `bodies[].bodyId` | body identity game-body ID | Preferred identity scoped to world/system |
| `bodies[].id64` | body address, fallback identity | If bodyId absent; retain both if supplied; no hash/name surrogate |
| `bodies[].name,type,subType` | corresponding body fields | Observed labels; scientific values not inferred from labels |
| `bodies[].mainStar,spectralClass` | explicit body fields | Singular explicitly marked main star can support metadata classification; conflicting main-star claims remain unresolved |
| `bodies[].isLandable` | body landable | false differs from unknown |
| `bodies[].surfaceTemperature` | temperature K | Reuse bounded domain temperature type; source-specific Kelvin mapping |
| `bodies[].materials` | material percentages | Source percentages, normalize supported material keys only; retain original key spelling in source evidence |
| `bodies[].parents` | parent chain | Keep source kind and game-body ID; absence of ancestor does not invent a body |
| `bodies[].updateTime` | body-field observation time | Never inherit system time as freshness for undated body observations |
| `stations[].id`, nested `bodies[].stations[].id` | station market identity | Stable unsigned market identity; nested parent-body relationship retained |
| Station `name,type,carrierDockingAccess,services` | corresponding station fields | Timestamp from station `updateTime`; supplied empty service list remains observed empty |
| Station `market` | separate market observation | Extract whole snapshot, original market time/location/provenance; never copy into details/extensions |
| Station `shipyard,outfitting` | separate commerce lifecycle or defer | Treat inventory snapshots as market-like. No hidden chunk copy while their lifecycle contract is unfinished |
| Other fields on system/body/station | that domain's `extensions["spansh"]` | Original names, semantic JSON values and independent field provenance preserved; nested timestamps respected |
| Source `timestamps`, `signals` and other independently dated objects | independent extension facts | Do not stamp inherited fields with a parent update time; exact field-time map remains a gate blocker |

Unverified/differently named units stay source-specific. In particular, the cached
Spansh model describes `distanceToArrival` in kilometres while existing consumers
use light-second names. No V1 conversion is authorized by that discrepancy.
Radius, gravity, orbital periods/axes and other unsupported quantities remain
extensions with original names/semantics until their exact mapping is frozen.
EDDN `Radius` metres, `SurfaceGravity`, `SemiMajorAxis` and journal orbital fields
must not be equated to similarly named dump fields without verified semantics.

Unknown fields are preserved, but suspicious market-like keys/content defer the
whole source system until a separately budgeted extraction/quarantine contract
exists. The guard recognizes case/punctuation-normalized market keys, commodity,
stock/supply/demand/inventory, shipyard/outfitting and common inventory containers;
it recursively inspects objects/arrays and parseable JSON strings. This is a
conservative detector, not proof of recognizing every future schema. False
positives defer explicitly; no field is silently dropped. Deferred inputs remain
recoverable from immutable source/record identity. Operational raw quarantine
allocation and lifecycle have not been implemented or approved.

`SystemDetails` is currently a canonical aggregate interface, not the final
physical chunk envelope. Metadata's external authority, directory provenance
encoding, source timestamp exception maps, body alias resolution, station moves,
field conflict hashes, extension promotion and the exact serialization envelope
still need executable contracts before any dependent adapter/storage worker.
In particular, a station observation retained under one system does not assert
its current carrier location; market resolution must validate observation location.

Existing EDDN writes/read authority remains unchanged. These types do not implement
an EDDN adapter or change admission/retention. V1 migration and market integration
must explicitly specify which current writer paths switch at operator cutover,
how old writer quiescence/catch-up works, and how the remaining overlay is read
under the façade snapshot. No dual-writing or rollback-after-new-writes guarantee
has yet been established.

Supported fields cannot be promoted by merely deleting an extension. Promotion
must preserve original value/time/support, reconcile existing supported values
using the same deterministic time/hash rule, and preserve conflicting evidence.
Fact support is capped at 256 distinct entries; exceeding the cap defers the
incoming observation atomically. The canonical system/chunk byte caps still
apply. Database compaction/dictionary encoding is a physical implementation
choice requiring round-trip and storage measurements, not permission to discard
support or refresh old facts.
