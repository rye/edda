# Private commander state and ingestion boundary

Status: filesystem raw remains authoritative. An explicit opt-in SQL API branch
now has bounded metadata/checkpoints, crash-safe receipt intent, distinct scoped
read/ingest/interest sessions and quarantined backup/rebind proofs. Default live
authority is unchanged. Collector handover, database/OS credential integration,
million-record and target-platform acceptance remain incomplete. Explicit
[HTTP credential overlap](../../docs/HTTP-CREDENTIAL-ROTATION.md) now supports
bounded audience-specific rotation, including previous-reader SSE expiry. Package: `edd-commander`;
command: `eddington ingest-api`. See [acceptance](../../docs/CORE-ACCEPTANCE.md).

Optional derived-generation lifecycle now includes audited retired-payload
reclamation and [abandoned-build abort](../../docs/COMMANDER-ABANDONED-BUILDS.md).
It retains finite identity budgets and every raw/receipt/checkpoint proof;
it does not implement raw expiry or collector handover. Private
[inventory read schema2](../../docs/INVENTORY-PROVENANCE.md) preserves separate
category source/receipt evidence without inventing missing freshness. Optional
[body receipt evidence](../../docs/PRIVATE-READ-CONTRACTS.md) version1 retains
original per-event receipt clocks; absent legacy evidence stays unknown. An
optional [source-age policy](../../docs/PRIVATE-FRESHNESS.md) supplies private
read staleness independently per observation/category without changing counts,
completeness or receipt evidence.

## Ownership

Own configured commander identity, collector enrollment, durable raw-record deduplication/order, journal parsing/normalization and server-side reducer, current confirmed location, engineering-material inventory, freshness and minimal geographic interest. Own private event retention and replay checkpoints. No provider catalog ingestion or automatic private-to-public promotion occurs here.

Within this logical owner, `edd-commander-state` contains pure reduction and
bounded checkpoint codecs, and `edd-journal-archive` contains raw stored-record
types, capped codecs and generic readers. `edd-commander` retains SQL, locks,
physical authority and recovery/publication policy. The API and optional mirror
share the archive format without acquiring each other's authority; existing
commander reexports remain compatible.

Private journal positions can remain private even when no public system identity resolves. Store reported address/name/position plus optional public identity reference. Resolution is a read/link operation; it must not insert a private-only system/scan into the public catalog. Public results do not expose private records through a catalog join.

## API contract

`POST /v1/collector/events` authenticates a scoped enrolled collector over HTTPS, validates schema/limits and binds the batch to its authorized commander. Request carries collector/stream identity, batch ID, ordered transport sequence, stable file/offset/digest identities and unchanged journal lines encoded as strings. Validate the transport envelope separately from the game payload. Parse unsigned game identifiers losslessly on the server and emit decimal strings in normalized external contracts. Never trust client-provided commander scope. Response distinguishes accepted, duplicate and rejected IDs, highest contiguous durably received sequence, highest applied sequence and gaps/reconciliation needs.

Acceptance means durable private raw storage, which can precede parsing/projection if earlier records are missing. Distinguish transport receipt from journal interpretation: unknown game event types are retained within policy for future parser versions; malformed payloads are quarantined without transport retry loops. Event-specific normalization and the initial supported reducer events (confirmed movement, session context, Materials snapshots and supported inventory deltas) live here. Unknown events never become public facts or silently strengthen inventory completeness. A network retry cannot repeat a delta. Unsupported schema, invalid payload, sequence-content mismatch, unauthorized stream and capacity rejection are distinct failures. A permanently rejected event must leave projection incomplete or require explicit operator reconciliation; silently skipping it cannot preserve an exact-state claim.

## Ordering and transaction rules

Use collector stream order as primary ordering; timestamps can tie or regress. Buffer out-of-order accepted events within configured bounds and apply only a contiguous valid prefix. A complete `Materials` snapshot establishes category counts (including zero for omitted items only when the snapshot is authoritative for that category); later deltas apply once. Older delayed deltas never apply after a later snapshot. Unknown count/negative delta results invalidate confidence and request resynchronization rather than clamping silently.

Durably record event acceptance before acknowledging. Applying an event atomically commits applied marker, state revision, inventory/location changes and, for confirmed movement, the private coarse cache-interest revision. Cache reprioritization is asynchronous; no source scan or controller network call is inside this transaction. A reducer crash safely resumes from durable accepted events.

`StartJump`, route waypoints and `FSDTarget` are target context only. Confirmed movement alone changes current galactic center. Event time and receipt time both appear in private read models; recent receipt of an old backlog does not imply recent in-game position.

## Privacy, retention and read ports

The filesystem prototype now also exposes
`GET /internal/v1/commander-interest`, disabled until a separate interest bearer
is configured. That bearer grants no context, inventory, event or ingestion
access; the main bearer grants no interest endpoint access. The projection
contains only configured commander ID, source generation/revision, confirmed
coordinates, observation/receipt times and transport-gap status. It is derived
under the same store lock from the same durably accepted/applied raw prefix as
location, and replay reconstructs both together. Persistence uncertainty makes
it unavailable. Targets/names/materials/raw payloads are excluded. This does
not activate SQL authority in the default filesystem mode. The separate optional
[SQL API branch](../../docs/COMMANDER-CHECKPOINTS.md) enforces fixed profile/view
scope through distinct restricted SQL logins, with a minimum-interest pool that
cannot read context or raw data. [Explicit login enrollment](../../docs/COMMANDER-ENROLLMENT.md)
does not activate services or alter authentication/CONNECT.

`read_context(auth_scope)` and `read_inventory(auth_scope, filters)` return versioned private projections with observation time, receipt time, confidence, completeness and stale flags. SQL permissions/views enforce authorized private scope; application filters alone are insufficient. Single-commander deployment can use a view fixed to the configured commander; future multi-user serving requires stronger tenant enforcement before activation.

Retain imported raw journals without expiry initially so server-side reconstruction and testing do not require collector re-upload. Store one durable content representation with file/offset/digest metadata; ingestion staging and parsed projections should not duplicate whole journal files unnecessarily. A compressed append-only representation is permissible if exact records and replay order remain recoverable. Never acknowledge before durable storage. Keep enough durable sequence/high-water and dedup information to reject acknowledged older replays after payload expiry. Compaction must not let retried inventory deltas reapply. Raw source journal lines are required durable ingress/replay input under the new thin-collector contract. Keep them private, encrypted at rest where supported, and retained without expiry for now; irrelevant fields never enter normalized state or logs. Record parser/reducer versions and processing disposition separately from receipt. A corrected parser rebuilds a new projection generation from a valid checkpoint plus retained ordered raw records, then atomically activates it; it must not reapply deltas to the live projection. Expired raw data cannot be retroactively reinterpreted. Explicit handling/reconciliation of unknown or malformed state-relevant records determines whether the applied prefix is complete.

## Verification

Verify concurrent duplicates, out-of-order batches, missing sequence, reducer crash, authoritative snapshots, collector handover, stale backlog timestamps, negative inventory and retention/replay interaction. Invalid auth cannot choose another commander. Location plus interest commit together while cache-controller outage does not block journal acceptance.

## Optional private SQL mirror

The next sample-first increment adds a separate `eddington journal-projector` workflow, described in [private projection](../../docs/PRIVATE-JOURNAL-PROJECTION.md). It reads the durable filesystem archive and mirrors exact raw facts plus parsed JSON into `edda_private`, with a per-collector/stream contiguous checkpoint committed atomically with each bounded fact batch. Live SSE delivery is not its replay source. Restart/retry cannot skip gaps or silently rewrite earlier facts.

This is a raw-fact mirror, not a second authoritative commander/inventory reducer. The existing server projection remains the API source, and private position observations do not enter the public system catalog. No archive deletion, expiry or user-server restart is authorized by the projector's normal operation.

## Future discussion: resuming a plan

A user-raised idea is a private “where did I leave off?” briefing. Keep saved intent/next steps distinct from journal-derived facts: journals record actions, not a reliable explanation of why the commander chose them. A future plan/note would need its own author, timestamp, session/project links and completion/supersession state. It must not become public catalog data or inferred certainty. This is a discussion item, not an approved new component, MCP write scope, or current implementation requirement.
