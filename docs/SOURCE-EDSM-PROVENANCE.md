# EDSM coordinate and time provenance, revision 5

EDSM normalization formerly parsed coordinates from the public-system response,
then labeled them with `date` from the body wrapper. A malformed public
`date:false` was ignored. Missing public coordinates could also be filled from
body-wrapper `coords`, despite the existing public-response-only coordinate
contract. These were attribution errors, independent of paired identity and
duplicate-key validation.

Fresh direct reads of the official [public-system API documentation](https://www.edsm.net/en_GB/api-v1)
and [bodies API documentation](https://www.edsm.net/en_GB/api-system-v1) still
returned HTTP 403 on 2026-10-25. The pinned synthetic responses establish field
ownership in this implementation, not the exact provider meaning of either
wrapper date. Revision 5 therefore records EDSM system observation time as
unknown. It does not infer that time from either wrapper, a body, receipt,
download or import. Dates remain validated as optional string/null known fields;
opaque strings are not promoted into observation-time evidence.

Coordinates now exactly follow the parsed public response. Missing/null public
coordinates stay unknown even when the body wrapper supplies coordinates. A
conflicting valid body point cannot override the public point. Known supplied
body fields retain their prior shape validation. Body `updateTime`, missingness,
units and normalized observations are unchanged.

The capability declaration explicitly reports
`edsm_coordinate_time_unknown_body_update_time_preserved_no_receipt_fallback`.
Prepared inspection records an unknown coordinate time; catalog provenance and
coverage expose null time and a nonzero unknown-time count. System identity and
coordinates can remain useful without pretending their source time is known.
An `observed_after` coordinate request must wait for a qualifying source. Body
freshness independently uses each body's supplied `updateTime`.

Only EDSM's normalizer advances from 4 to 5. Spansh remains 4 and retains its
existing source-time mapping. Historical format-1/revision-1 and explicit
format-2/revision-2/3/4 prepared extracts keep their original bytes/identities and
remain readable; re-normalizing creates a new source identity. No stored source,
policy minimum, download, live catalog or service is changed automatically.

Three raw-reader tests cover absent/null/conflicting dates and coordinates,
independent known/unknown body times, and malformed known fields with precise
public/body digest attribution and redacted diagnostics. Targeted extractor
tests assert EDSM5 output. The isolated revision-5 proof runs actual measured
extraction and a restricted importer: available old revisions 1–4 cannot meet an
explicit revision-5 requirement; current body evidence completes fresh body
work, while fresh wrapper dates cannot make a coordinate request fresh. Old
known timestamps remain as superseded observations and the selected corrected
time is unknown; permanent identities and body values remain stable. Historical
revision-3 and revision-4 request proofs remain in the same test target.

```sh
cargo test -p edda-sources --test edsm_provenance --test source_contract --test paired_identity -p edda-importer --lib --offline
cargo test -p edda-importer --test edsm_identity_revision --offline -- --include-ignored
cargo clippy -p edda-sources -p edda-importer --all-targets --offline -- -D warnings
```
