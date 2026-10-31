# Public source adapter contract

This implementation covers supplied Spansh system arrays and paired EDSM public-system/body responses. It declares what the adapter can parse and normalize; it does not certify upstream completeness, freshness, absence, deletion semantics, licensing or redistribution rights. No source acquisition, catalogue activation or live reimport is part of this increment.

## Typed declarations and private manifest evidence

`edda-sources::SourceCapabilities::for_adapter` produces a bounded, versioned declaration from fixed enums and a fixed reference list. Callers cannot deserialize an arbitrary declaration into a completeness certification. The supported adapters declare exact supplied game IDs, provider or unresolved identities otherwise, supported public fields, missing-field semantics and source-time handling. System and body names do not establish cross-provider identity.

| Adapter | Framing | Scope evidence | Mapping revision |
| --- | --- | --- | --- |
| Spansh | One JSON array of system objects; whitespace and pretty printing allowed | Unclassified supplied artifact; a full baseline and an update window are not interchangeable | 4 |
| EDSM | One public-system object paired with one bodies-response object | Point observations; a bounded API region remains partial | 5 |
| Unknown | Unsupported | Unknown | None |

All three declarations report `complete_baseline: not_established`, `deletion_guarantee: not_established` and unverified source terms. EOF only proves that the supplied stream was consumed. It does not promote an unknown artifact, a window or a collection of point responses into a complete baseline. Empty results mean no match in the supplied data.

New private format-2 extract manifests include `source_capabilities` and `source_container`. The latter distinguishes plain JSON from gzip and records the validated record limit, decoder buffer and successful decoded EOF/trailer check. Regional acquisition reports also include the EDSM capability declaration. These fields remain outside the public catalogue manifest whitelist. Existing format-1/2 manifests without them are still readable with their original revision identities.

Spansh retains supplied system `date` and body `updateTime`; EDSM retains body
`updateTime` but leaves the system observation time unknown. Neither adapter
substitutes receipt time. EDSM coordinates come only from its public-system
response, including unknown when that response omits them. Missing fields remain
unknown; an explicitly empty bodies/material/parent collection remains different
from an absent collection. Unknown additional fields are ignored. A malformed
known field fails the record, including type changes, invalid unsigned IDs,
invalid coordinates, invalid percentages and colliding material aliases. This
is a selected public projection, not a general model of every upstream field or
artifact family.

## Unit correction and revision identity

Spansh revision 2 previously labeled the numeric `distanceToArrival` value as light-seconds. The official model currently describes that field in kilometres; the actual artifact semantics have not been independently established sufficiently to choose a conversion. Spansh revision 3 therefore validates the supplied numeric shape but emits `arrival_distance_ls: null`. The raw upstream artifact and its digest are unchanged. The fixed capability explicitly records this unit conflict and omits arrival distance from supported output fields. No conversion is inferred from example magnitudes.

EDSM revision 3 tightens paired identity validation: every supplied `id` and
`id64` in both wrappers must be valid, and every identifier supplied by both must
agree. At least one shared identifier is required; a matching name never
substitutes for it. A matching game address cannot hide a contradictory provider
ID. Existing missing/null fallback and valid normalized bytes, including the
light-second mapping, remain unchanged. Its current primary unit verification
remains incomplete. See [paired identity and revision compatibility](EDSM-PAIRED-IDENTITY.md).

New manifests require the provider-specific `normalizer_revision(adapter)`;
the deprecated shared constant stays2 for its historical API reference. Legacy
format1/revision1 and explicit format2/revision2 EDSM manifests retain their
original identities and remain readable. No old extract or policy is rewritten.
Requirements that depend on corrected validation must explicitly require
revision3; an existing policy minimum2 remains an operator choice.

Both provider-specific normalizers introduced revision 4 to make raw readers reject
duplicate decoded object keys before `serde_json::Value` can overwrite an earlier
invalid or contradictory value. This applies to nested and unknown objects too;
escaped spellings of the same key are duplicates. The fixed capability declaration
advances to contract version 2 and records the raw-key policy and finite key caps.
Valid normalized values and units are unchanged from revision 3. Explicit old
revisions 1, 2 and 3 retain their original prepared identities and remain readable.
No cache policy minimum is raised: work needing this validation must explicitly
require at least revision 4. See [raw JSON validation](SOURCE-RAW-JSON.md).

EDSM revision 5 corrects coordinate/time ownership. Earlier normalization labeled
public coordinates with the body wrapper's `date` and could fill missing public
coordinates from the body wrapper. Neither is permitted by the public-coordinate
contract. Direct primary documentation remains unavailable, so neither wrapper
date is asserted to be coordinate observation time. Both supplied dates retain
string/null shape validation with accurate raw-role diagnostics, but system
`observed_at` is unknown. Independent body `updateTime` is unchanged. Old prepared
revisions 1–4 remain readable, and no policy minimum changes. Explicit revision-5
work cannot certify coordinate `observed_after` from fresh wrapper/body times;
body freshness still uses body evidence. See
[EDSM provenance](SOURCE-EDSM-PROVENANCE.md).

The disposable source-revision proof loads old/new Spansh projections in both orders. Spansh revision 3's unknown value wins while the old known observation is retained; the old value cannot win through its source timestamp. The EDSM3 isolated proof separately runs the measured extractor, keeps old format1/2 identities, proves revision3 work waits when only old sources exist, then completes through a real restricted importer with valid revision3. Selected provenance advances while old observations and permanent IDs remain. Both proofs retain EDSM's known arrival distance and exclude private metadata. No historical artifact is rewritten or automatically reactivated.

## Bounded parsing and safe failures

`stream_spansh_checked` frames a single object at a time, tracks quoted/escaped strings and matching delimiters, and enforces a caller record bound of 1–256 MiB (default 16 MiB) plus a nesting bound. It calls the consumer synchronously before reading the next separator, so the consumer controls backpressure. It never guesses another record boundary after corrupt input. Bad delimiters, malformed JSON, missing separators, trailing content, overlarge records and truncated arrays fail the entire operation.

`read_edsm_pair` bounds and fully consumes each wrapper before normalization, validates all supplied identity fields and exact common-identifier/name agreement, and uses public response coordinates. Invalid identifier values identify the offending response role, with its complete-record digest and artifact context. Conflicting common identifiers report a paired identity mismatch. The compatibility `edsm_system`/checked-value API operates on already allocated JSON values; its caller owns the input allocation bound. The new extractor uses the bounded reader API.

Each complete raw record/wrapper also receives a duplicate-key preflight capped
at 128 container levels, 65,536 keys per object and 1,000,000 keys per record,
within the existing byte cap. A narrow key-token scan decodes names with
`serde_json`; the existing full parser still validates grammar and numbers before
any consumer callback. Duplicate names return `invalid_record` with the fixed
`duplicate_object_key` reason; key-budget exhaustion returns `oversized_record`
with `object_key_limit`. Diagnostics never include the key. Already allocated
Value APIs cannot reconstruct discarded duplicates and do not attest raw-key
validation. No framing resynchronization or row skipping is introduced.

The adapter accepts decoded `Read` streams. The caller owns container detection, gzip integrity, finite network/file acquisition and transaction/output publication. The extractor buffers 64 KiB, verifies decoded EOF and gzip trailers before publishing, and removes staging output on any parse, decoder or consumer failure. The worker's separate prepared-source size/system/body budgets remain in force; this adapter does not replace those admission limits.

`SourceFailure` serializes fixed codes, stages and reasons, optional ordinal/decoded offset, validated SHA-256 references and a finite I/O-kind enum. Codes are:

- `unsupported_schema`: unsupported wrapper/framing or parser configuration;
- `invalid_record`: corrupt framing, invalid JSON or invalid normalized field values;
- `oversized_record`: the configured record/response limit was exceeded;
- `truncated_stream`: premature EOF, including an underlying decoder reporting unexpected EOF;
- `io`: another reader/decoder failure, including invalid compressed data.

Diagnostics contain no raw record, source string, filesystem path or underlying exception body. An available record digest is labeled as a complete decoded record or the consumed decoded prefix; it must not be mistaken for the caller-declared original/compressed artifact digest. Numeric ordinal/offset context and enum/digest fields have finite representations. A framing failure before a record is available can omit the record digest.

`StreamFailure::Consumer` preserves the original callback value separately from a source fault. Its display/debug output withholds the callback error text. Callers may inspect the original error through pattern matching. The legacy `anyhow` wrapper preserves that consumer error with a static `consumer_rejected` context, so output/consumer policy errors are not relabeled as bad provider records.

## Primary verification and fixtures

Checked on 2026-10-25: the official [Spansh download schema](https://raw.githubusercontent.com/spansh/elite_dangerous_schemas/main/galaxy.downloads.openapi.json) points to `MultiDumpSystem`. Its linked [model schema](https://raw.githubusercontent.com/spansh/elite_dangerous_schemas/main/model.openapi.json) describes that as an array of dump systems, documents the selected camelCase fields and supplies the conflicting arrival-distance unit description. Other search/result schemas and update artifact families are not implied to be supported. The [Spansh dumps page](https://spansh.co.uk/dumps) returned no usable text to the verification reader; no current full-dump completeness or license claim was inferred from it.

Direct reads of the official [EDSM public-system API](https://www.edsm.net/en_GB/api-v1) and [bodies API](https://www.edsm.net/en_GB/api-system-v1) returned HTTP 403 in this verification environment. Indexed official API text was available for public-system identity/optional coordinates and UTC date conventions, but that is not complete current bodies/unit/terms verification. The adapter's pinned shapes and earlier local sample evidence establish implementation behavior, with those verification limits retained explicitly.

The committed small source fixtures are synthetic records, not redistributed provider samples. They pin unsigned identity, optional/empty fields, casing normalization, selected source times and unit behavior. Tests cover schema drift, corrupt/truncated framing, byte/nesting limits, safe digests/diagnostics, response-role attribution, callback ownership/backpressure and decoder faults. No upstream data was downloaded for this increment.

```text
cargo test -p edda-sources -p edda-importer --lib --tests
cargo test -p edda-importer --test source_revision -- --include-ignored
cargo test -p edda-importer --test edsm_identity_revision -- --include-ignored
cargo clippy -p edda-sources -p edda-importer --all-targets -- -D warnings
```
