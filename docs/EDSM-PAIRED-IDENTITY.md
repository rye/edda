# EDSM paired identity revision3

Revision 3 records the paired-identity correction below. New raw extraction now
uses revision 5, which includes revision 4's
[duplicate-key validation](SOURCE-RAW-JSON.md) and conservative
[coordinate/time ownership](SOURCE-EDSM-PROVENANCE.md). Historical prepared
sources retain their original identities and remain readable.

The public-system and bodies response must establish the same system before
their selected observations are combined. Previously, matching `id64` values
short-circuited the remaining identity checks. A malformed public `id` could be
ignored, or public `id:7` and bodies `id:8` could produce provider alias8 for
game address42. Both cases were reproduced as failing tests before this change.

Revision3 validates every supplied `id` and `id64` in both wrappers. Every
identifier present in both responses must agree after the existing unsigned
numeric normalization. One common identifier is still required. Matching names
do not establish identity by themselves. The existing name comparison, public
coordinates, observation times and unit mappings stay unchanged.

Missing and null identifiers remain unavailable evidence. Matching provider IDs
can still pair responses when a game address is missing, and the existing
public game-address fallback remains. A provider ID missing from the bodies
response is not invented from the public response when a common game address
already establishes the pair. Provider-only identity stays unresolved for game
address purposes. This change adds no fuzzy aliases, field precedence,
quarantine/resynchronization policy, remote call or completeness claim.

Invalid values produce bounded `invalid_record` diagnostics attributed to the
public-system or bodies response. The bounded reader attaches that complete
decoded wrapper's digest and supplied artifact context. Contradictory common
identifiers report a paired mismatch. Raw identifiers, names, paths and provider
documents do not appear in the failure object.

The EDSM normalizer revision advances from2 to3 because accepted identity
evidence changed, although valid normalized shapes and bytes can be identical.
Spansh stays3 and the deprecated shared revision stays2. New extract manifests
and regional capability declarations derive EDSM3 from the provider-specific
helper. The existing light-second mapping is retained with its previously
documented upstream verification limits; this is not a new unit claim.

Old format1 manifests still fall back to their original revision1, and explicit
format2/revision2 remains readable. Source references and observations retain
their declared revision and immutable identity. No relabeling, reimport,
activation or cache-policy change occurs automatically. Callers requiring the
corrected contract must explicitly request minimum revision3. Existing minimum2
policies remain an operator decision; a manifest revision is trusted producer
metadata rather than attestation of an arbitrary parser binary.

The local tests cover malformed values in all four identity slots, conflicts in
either common identifier, missing/null combinations, unsigned64 numeric/string
equivalence, unchanged unknown/empty fields and arrival distance, safe failure
role/digest context and absence of name-only matching.

The isolated integration proof runs the real measured extractor, then constructs
historical-format manifests over valid unchanged normalized bytes. It does not
claim to run an unavailable historical parser binary. A real restricted importer
cannot claim revision3 work when only the available revision1/2 sources exist.
Registering the valid revision3 extract wakes and completes that work through
the closed leased mutation ports. All three source/observation revisions remain,
the selected body projection is3, permanent system/body IDs remain identical,
and private capability/container/selection metadata remains outside public
source manifests. No live source, service or upstream artifact is changed.

```text
cargo test -p edda-sources
cargo test -p edda-importer --test edsm_identity_revision -- --include-ignored
```
