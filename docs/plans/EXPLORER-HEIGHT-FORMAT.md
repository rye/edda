# Encode measured height bands in Explorer aggregates

Proposed change. The [tile codec](../../edda-galaxy/src/explorer.rs)
stores a mean and standard deviation of Y for each occupied X/Z cell.
The renderer cannot tell two layers apart from a single cloud with the
same moments. For example, half the systems at each of ±600 ly have
the same mean and variance as 75% at zero and 12.5% at each of ±1,200 ly.
The first cell has an empty midplane and the second has a dense one.

## Approach

Define a bounded format 2 for aggregate tiles. Keep the quadtree, leaf
positions and addresses, cell totals, height moments and age histograms.
Add system counts by Y band. Use the same boundaries at every level so
parents can sum children exactly. Include the boundaries and format in
the generation contract. Specify which band owns an exact edge and how
to represent the two tails without losing outliers.

Start by testing 128 ly bands near the plane and wider bands at large
absolute heights. Compare sparse runs of occupied bands with dense counts
using the same fixtures. Pick the layout and maximum band count from
encoded size, decoding cost and the ability to resolve the two profiles
above. Document byte order, offsets, lengths and worst-case decoded size
alongside [format 1](../design/GALAXY-EXPLORER.md). Keep format 1 readable.

## Acceptance

- The two profiles above produce distinct height counts and identical
  original summaries. For every cell the bands sum to its system count.
  The sum of child profiles matches a direct scan, including negative Y,
  exact boundaries, empty bands, extreme heights and truncated leaves.
- Shared [binary fixtures](../../fixtures/explorer) cover both formats,
  with expected values for Rust and TypeScript. Reject out-of-order or
  repeated bands, inconsistent totals, overflow, truncation and oversized
  payloads before allocating from untrusted lengths.
- [Rust tests](../../edda-galaxy/src/explorer_tests.rs) verify round trips,
  merging and bounded decompression. Record raw and gzip bytes for sparse
  and fully occupied fixtures. Existing format 1 fixtures still pass.

The [generation builder](EXPLORER-HEIGHT-BUILD.md) and
[viewer](EXPLORER-HEIGHT-VIEW.md) can use these fixtures independently.
This change needs no database access.
