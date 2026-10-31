# Source raw JSON validation, revision 4

The old raw readers parsed directly into `serde_json::Value`, which keeps only
the last occurrence of an object key. An EDSM public wrapper containing
`"id64":-1,"id64":7` therefore passed paired-identity validation as address 7.
Spansh also accepted a material mapping containing
`"Polonium":101,"Polonium":1.1`. Earlier supplied values had disappeared before
identity, unit and material validation ran.

Revision 4 adds a source-owned preflight over each already byte-bounded complete
record or wrapper. It rejects repeated decoded names, including Unicode escape
variants and repeats inside ignored objects. Each object has its own key set;
the same key in sibling objects is valid. A key-token scan recognizes quoted
strings, escapes and containers, then uses the existing JSON parser for decoded
key names. The unchanged complete JSON parse remains responsible for grammar and
numeric interpretation, including full unsigned values and arbitrary-precision
numbers. No consumer receives the failing record or a later suffix.

Limits are 128 container levels, 65,536 keys per object and 1,000,000 keys per
record. Total decoded key bytes cannot exceed the existing raw-record byte cap.
The preflight does not build a second normalized document. It is bounded
cooperative computation, not a guarantee that an operating-system read or parser
call can be interrupted at a specific instant.

Failures carry fixed reasons, existing stage/ordinal/offset and bounded digest
context. `duplicate_object_key` is an `invalid_record`; `object_key_limit` is an
`oversized_record`. Raw keys and values never appear in diagnostics. The EDSM
public/body role and complete-record digest remain accurate. No inferred
quarantine recovery, resynchronization or timestamp fallback is added.

Revision 4 introduced this boundary for EDSM and Spansh, with capability contract
version 2. It leaves valid normalized bytes and unit mappings unchanged.
Old format-1/revision-1 and explicit format-2/revision-2/3 manifests remain
readable with their original identities. The shared legacy revision constant
stays 2. No stored source, cache policy minimum or live deployment is rewritten.
An operator must explicitly require revision 4 when work depends on this check.
The Value-based EDSM compatibility APIs cannot attest raw evidence already lost
by their caller; the raw reader is the corrected validation boundary.

Local tests cover escaped backslashes/quotes, Unicode and surrogate pairs,
nested/unknown fields, sibling independence, malformed grammar, exact valid
output, byte/key/depth budgets, redacted diagnostics and callback backpressure.
Extractor tests prove failure removes only owned staging and publishes no
extract, even after an earlier selected row. The isolated SQL proof uses actual
measured extraction and a restricted importer login: available old revisions
1/2/3 cannot satisfy explicit revision-4 work; registering the new source wakes
and completes it while preserving permanent IDs, old observations, light-second
values and public manifest privacy. A separate revision-3 request proof remains.

```sh
cargo test -p edda-sources -p edda-prepared-source -p edda-importer --lib --tests --offline
cargo test -p edda-importer --test edsm_identity_revision --offline -- --include-ignored
cargo clippy -p edda-sources -p edda-prepared-source -p edda-importer --all-targets --offline -- -D warnings
```

EDSM now additionally uses revision 5 for conservative
[coordinate/time ownership](SOURCE-EDSM-PROVENANCE.md); Spansh stays at revision 4.
Game-edition compatibility remains unverified. Neither change guesses provider
completeness or makes licensing or redistribution claims.
