# Private companion context wire v2

Owner: lead integrator. Scope: additive, compilable wire contract and fixtures.
The server verifier, storage/receipt lifecycle and deployment gate remain open.
Compiling this module changes no collector, upload route, source file or query.

## Wire and authority

`CompanionUpload` decodes the unchanged strict v1 snapshot or a strict v2 wrapper.
V2 contains that exact v1 snapshot and an optional `MarketContextAttachmentV2`.
For this first slice it applies only to Market.json; other companion files retain
v1. The snapshot's original UTF-8/CRLF, SHA and capture clock round-trip unchanged.
Market identities are canonical decimal u64 strings, including u64::MAX. Journal
sequence references use the existing journal protocol's unsigned sequence domain.

Attachment fields bind a mapping revision, enrolled stream reference, snapshot
SHA, MarketID, original timestamp text, Fileheader/Market event references and an
immutable captured-through fence. Reference IDs attest exact original journal
file/offset/raw-line bytes through the existing event_id function. None of these
fields is a caller-supplied world, system address or commander position.

Wire validation checks format/binding only. It does not verify enrollment, journal
availability/continuity, world, source clock meaning or observation location.
Missing attachment is captured-without-proof. An unsupported positive mapping
revision may be durably captured but must defer normalization. mapping_supported
selects the initial mapping revision, not a verified observation. The future
verified-context type must not implement network Deserialize or public Serialize.

Only a server-derived SystemKey, the original Market.json/raw digest and original
receipt clocks reach the common market adapter. Private stream/event references,
collector identity and commander context stay outside normalized market rows and
responses. There remains one market store, LRU and commodity-near-XYZ resolver.
The commander's current position supplies query centre input only.

Metadata limit:16KiB encoded attachment. All metadata field and encoded-size
admission precedes both raw snapshot parsing and identity decoding, in both public
validation paths. A nonallocating bounded writer counts serialized bytes; it never
creates an unbounded Vec merely to check metadata size. Raw source length is also
checked before identity decoding. Existing snapshot max1MiB remains.
API body limits must account for escaped envelope size before v2 is enabled.
Strict envelope/attachment unknown or duplicate fields reject. Duplicate raw
observation identity fields cannot support an attachment. Raw capture compatibility
is preserved separately; this is not the strict source canonicalizer.

Shared fixture:tests/fixtures/market-context-v2.json, with independently computed
Python SHA and explicit expected transport/authority outcomes. Its well-formed
references are synthetic, deliberately not proof of a retained journal. Tests
cover original bytes/clocks/u64 maximum, v1 wire identity, fence/identity/digest
mismatch, strict fields, unsupported revision, exact reference bytes and limits.

## Server verification decisions still owned by lead

The worker's M4 intake recommends verifying the attachment against authenticated
server enrollment and the retained raw authority, independently of current
commander projection. The server must establish a complete prefix through the
fence, exact referenced identities and source-file byte continuity from a valid
header; inspect competing matching observations; preserve ambiguity and defer
unavailable/unknown evidence. A complete transport receipt is not source-schema
understanding. No current-location/name lookup may manufacture observation context.

Before releasing dependent implementation, freeze compilable verifier interfaces,
event/version mappings, candidate-enumeration/continuity limits and independent
expected fixtures. Prefer existing private journal event-kind/sequence metadata and
raw-archive integrity checks; do not rescan an unbounded history per market. Any
secondary projection must be checked against retained raw authority. Unknown or
malformed relevant events, gaps, interleaved/replaced files, clock disagreement,
world switches and conflicting candidates need explicit deferred outcomes.

The lead is considering a narrow station-specific historical proof: an explicit
Docked or docked Location record binds MarketID/SystemAddress; uncertain travel or
unknown events clear that binding; a reviewed neutral-event set may retain it.
This is a proposal, not an approved mapping. Carrier/remote UI cases must not be
inferred from current commander location. No semantic verifier is implemented here.

## Source evidence

Frontier's [Journal manual v32](https://hosting.zaonce.net/community/journal/v32/Journal_Manual-v32.pdf)
(pp4–5,14–15,43–44) documents header version data, Docked market/system identity,
and Market's identity/labels with a separate commodity file. It does not establish
a required SystemAddress on Market. Its example in that section has an unrelated
event/time, so it is not an exact timestamp-association oracle. This is a historical
2021 manual, not verification of every current game schema.

The primary [EDMC project documentation](https://github.com/EDCD/EDMarketConnector/wiki)
describes the Update14 split and associates the3.8 client with Legacy and4.0 with
Live. This supports investigating a conservative version mapping consistent with
the existing EDDN classifier; unknown/beta/future versions must remain uncertain.
A frozen version/parser fixture and evidence scope are still required. No game
payload or private journal was opened for this research.

## Rollout and lifecycle gate

Deploy dual-version server decoding before an opted-in context-bearing collector.
Capture/deliver journal prerequisites before association; continue journal delivery
while proof is pending. Bind pending references to the original raw digest and
never recompute them from today's commander state after travel. A later proof is
a separately versioned immutable attempt, not a new raw capture clock.

V1 legacy snapshots lacking proof remain durable and explicitly deferred until
unambiguous historical evidence is verified. Normalization must have an idempotent
DB/file outcome before its own receipt; a duplicate latest-file shortcut must not
skip unfinished work. New managed copies/proofs/staging/backups charge the single
1GiB market pool. Shared original journal/source and approved legacy rollback
artifacts remain charged to the overall ceiling. No old raw authority is retired
by this wire change. Backup formats and operational cutover must support the new
private metadata before activation. No worker is released on prose agreement.

The lead's subsequent test-only single-segment semantic candidate kernel is specified
in apps/edda-ingest-api/MARKET-CONTEXT-CANDIDATES.md. Its Candidate is deliberately
not an authority verdict: enrollment, raw/mirror prefix integrity and complete
indexed competing-candidate enumeration remain gated. No route/collector/file
lifecycle is switched by compiling either module.
