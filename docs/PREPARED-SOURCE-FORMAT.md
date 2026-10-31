# Prepared source format boundary

`edda-prepared-source` owns the SQL-free normalized extract format shared by
producers and readers. It depends on `edda-domain`, serialization, hashing and
timestamp parsing; it does not depend on SQLx, the importer, acquisition leases,
the catalog or ingestion.

The crate provides exact-byte manifest reads and digests, finite JSONL record
reads, EOF-verified stream digests, producer encodings, and immutable
`PreparedSource` inspection. Inspection retains the existing limits: a 1 MiB
manifest, 32 MiB record, 64 MiB extract, 64 exact systems and 100,000 bodies. Generic
cooperative callbacks can reject work around IO and row processing. They do not
interrupt an already blocked operating-system read. A stream error is terminal;
the reader neither resynchronizes nor certifies a suffix after failure.

`edda-ingestion::PreparedSource` remains a public reexport. Registration,
resource admission, source availability, queue wake-up and lease fencing remain
in ingestion. Catalog readers use the shared byte reader while retaining their
own format eligibility, privacy whitelist, tier masking, identity and projection
rules. The independently validated closed SQL import ports remain unchanged.
The legacy catalog operator stream still uses its prior caller-owned total
budget; the shared reader always limits each physical record.

Normal and regional extraction use the shared exact encodings. BroadScan keeps
its bounded serializer and compact manifest encoding because those have a
different per-chunk contract. This extraction changes no normalized field,
framing, source ID, manifest bytes or normalizer revision. Format 1 retains its
revision 1 fallback; explicit revision 2 and 3 format 2 extracts remain readable.
EDSM 3 and Spansh 3 keep their existing meanings, and policy revisions remain an
explicit operator choice.

The source ID still hashes the original manifest bytes, then hashes the original
manifest digest and JSON string representation of `output_sha256` separated by a
colon. The JSON quotation marks are part of that established input. Reformatting
a manifest changes its identity; extracting the format code does not.

Verification:

- Four `edda-prepared-source` tests pin format 1/2 source IDs, revision fallback,
  unsigned identities, exact output bytes, terminal framing/cancellation errors,
  manifest bounds and producer encodings.
- Ordinary catalog, ingestion and importer tests pass, including real normal and
  regional extraction, failed-publication cleanup and bounded inspection.
- The isolated EDSM 3 integration performs extraction, registration and a merge
  through an actual restricted importer login. Old revisions remain readable but
  cannot satisfy an explicit revision 3 request; the new extract completes it.
- Scoped all-target Clippy passes with warnings denied.
