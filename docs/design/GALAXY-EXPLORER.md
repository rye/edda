# Galaxy explorer

Status: proposed design. Nothing here is installed, built or running until its
slice merges and an operator runs the build it needs. Statements about current
behavior cite the code or document that establishes them. Sizes and durations
are estimates unless a measurement is named.

The explorer is a full-screen view in the Bun dashboard (`apps/edd-ui`) for
moving through the retained galaxy store: from the whole galaxy down to single
systems, in 2D or 3D, with a search for systems that have not been observed in
a chosen number of months.

## Summary

- **Storage:** a sparse, adaptive quadtree of binary tiles on the X/Z plane,
  stored as gzip `bytea` rows in PostgreSQL. Interior tiles hold a 64 × 64 grid
  of aggregate cells with a height summary and an age histogram. Leaf tiles hold
  individual systems with exact coordinates and a last-seen day.
- **Build:** a bounded, resumable batch command walks the heap of systems in block
  order, partitions compact records on local scratch, and writes one tile
  generation. Readers switch generations atomically.
- **Serving:** the Bun server reads one tile row by primary key and passes the
  gzip bytes through with immutable cache headers.
- **Rendering:** the browser picks tiles by projected cell size under fixed
  tile and point budgets. The same tiles serve both cameras and the CPU
  and WebGL2 renderers.
- **Staleness:** "seen" is the time of the newest report about the system. Aggregate histograms drive the hue readings and prune the search.
  Leaf days give exact results. The tiles are the staleness index; no index on
  the table of systems is added.

## The earlier page and its limits

The dashboard had a separate page at `/galaxy` before the explorer. The address
now redirects to `/explorer` and keeps the selected system. The snapshot that the
page drew is still documented in the
[coverage section](../GALAXY-SYNC.md#postgresql-import-progress-and-coverage).

This section and the next one describe that page and the store as they were when
the explorer was designed. The page drew the snapshot's X/Z grid with 371 ly cells
and eight age buckets, and a feed aggregated entity rows for finer cells. A cell
listed up to 50 systems through `GET /v1/galaxy/systems`
([reader](../../edd-galaxy-search/src/directory.rs)).

What limited it:

- Individual systems come from `edda_galaxy.entity`, one JSONB row per entity.
  A box read through `galaxy_system_xz` costs one random heap read per system,
  which is why the directory stops at 50 rows under its 750 ms timeout. A view
  needs thousands of points.
- The grids have no height. The snapshot keeps a separate galaxy-wide Y
  histogram, so nothing can be drawn in 3D.
- Age buckets are fixed at 7, 30 and 90 days, 1 year and 3 years, and exist
  only per cell. There is no list of stale systems and no search by distance.
- The live density feed aggregates entity rows per request. It is bounded to
  16,384 ly and one query at a time, and it reports `busy` under load.

## What the store holds

The design was made for the tables below. [Typed tables](GALAXY-STORAGE.md) have
replaced them, and the builder reads `galaxy.system`.

| Fact | Where | Notes |
| --- | --- | --- |
| Name, coordinates | `entity.data` on live `system` rows | Written by Spansh and EDDN patches. |
| Body count, main star class | `entity.data` | Spansh and FSS events. |
| Population, allegiance, economy, government, security, factions | `entity.data` | **EDDN only.** The Spansh patch projects name, body count, main star class and coordinates. Spansh population stays in retained chunks. |
| Field observation times | `entity.provenance` | `v` is a list of `[time, hash, source]` stamps; `x` maps exceptional fields to a stamp. |
| Stations | separate `station` entity rows | Linked by `data->'position'->>'systemAddress'`. The station's `data` holds its market, so reading the link detoasts the whole row. |
| Body signals, body values | `body_signal`, `body_value` | Sparse tables with `x`, `y`, `z` and an X/Z GiST index. |
| Name prefix, X/Z box | `galaxy_system_prefix`, `galaxy_system_xz` | Partial indexes on live systems. |

Two consequences shape the design. Filters on population or economy can only
be as complete as EDDN capture until a later slice projects the retained
Spansh values. A per-system station flag cannot be read cheaply in a heap
walk, so it also belongs to a later summary table.

## Level of detail

### Options weighed

| Option | Verdict | Reason |
| --- | --- | --- |
| Aggregate per view frustum in PostgreSQL | Rejected | Every pan would aggregate entity rows through the GiST index. The density feed already shows the limit: one query at a time, 16,384 ly, `busy` responses. Individual systems still cost one random read each. |
| Narrow relational system table, spatially ordered | Rejected for now | About 100 B per row with a name, so about 15 GB of heap at 150M systems plus two indexes. PostgreSQL has no index-organized tables, so forward inserts break the physical order that makes range reads sequential. A covering index restores it at roughly double the space. |
| Static tile files written by a batch job | Rejected | The dashboard server and PostgreSQL can run on different machines. The database connection is the only channel both are sure to share. Files would need a second distribution path and a second retention policy. |
| Tile rows in PostgreSQL, built by a batch job | **Recommended** | A tile is one primary-key read plus its out-of-line payload, so a view costs a bounded number of random reads. The store already keeps gzip `bytea` batches (`system_record_chunk`). Tiles are compact: about 16 B per system after gzip. |
| Octree instead of quadtree | Rejected | The known galaxy is a disc about 90,000 ly across and a few thousand thick. A quadtree on X/Z with height kept inside each tile matches the existing X/Z grid, index and box reads. It makes the 2D map an ordinary tile pyramid. The cost is that a leaf column includes systems far above and below the view. |

### Tile pyramid

The root square covers X from −65,536 to +65,536 ly and Z from −32,768 to
+98,304 ly (edge 131,072 ly). Tile `(level, x, z)` has edge
`131072 / 2^level` ly and covers
`X ∈ [−65536 + x·edge, −65536 + (x+1)·edge)`, and the same for Z from −32,768.
Child `i = dz·2 + dx` of a tile is `(level+1, 2x+dx, 2z+dz)`. Systems outside
the root square or without numeric coordinates are counted in the manifest and
not placed.

| Level | Tile edge (ly) | Cell (ly) |
| --- | --- | --- |
| 0 | 131,072 | 2,048 |
| 5 | 4,096 | 64 |
| 8 | 512 | 8 |
| 11 | 64 | 1 |
| 13 (maximum) | 16 | 0.25 |

A node with at most `leaf_cap` (4,096) systems, or at the maximum level, is a
**leaf** and stores its systems. Any other node is an **aggregate** and has up
to four children. Sparse regions therefore show true systems early: a rim tile
thousands of light years wide with a few hundred systems is a leaf. A leaf at
the maximum level keeps at most 262,144 systems, lowest addresses first, and
sets the `truncated` flag beyond that.

Every tile's cells are the sums of its children's cells, pairwise. A parent
can stand in for a child that has not loaded, and totals agree across levels.

```mermaid
flowchart TD
	R["Level 0 aggregate<br/>64 × 64 cells of 2,048 ly"] --> A1["Level 1 aggregate"]
	R --> L1["Level 1 leaf<br/>rim, ≤ 4,096 systems"]
	A1 --> A2["… aggregates …"]
	A2 --> L2["Level 9 leaf<br/>256 ly column near Sol"]
	A2 --> L3["Level 12 leaf<br/>32 ly column in a dense region"]
```

### Tile format 1

A payload is one gzip member. The uncompressed bytes are little-endian.

The encoder in Rust and the decoder in TypeScript must agree on every byte of
the uncompressed payload. Golden files compare uncompressed bytes; the gzip
member carries no file name and a zero modification time, but its compressed
bytes are not part of the contract. The golden set in `fixtures/explorer`
covers an empty root, the far corner of the deepest level, a full
262,144-record leaf (by generator and SHA-256), a full 4,096-cell aggregate,
every age bucket and seeded random tiles. `reject-v1.json` lists one malformed
variant per rule below, and both decoders must reject every one.

Header, 32 bytes:

| Offset | Type | Field |
| --- | --- | --- |
| 0 | 4 bytes | Magic `EGT1` |
| 4 | u8 | Kind: 1 aggregate, 2 leaf |
| 5 | u8 | Level |
| 6 | u8 | Flags: bit 0 `truncated` |
| 7 | u8 | Child mask, bit `dz·2 + dx`; 0 for a leaf |
| 8 | u32 | Tile x |
| 12 | u32 | Tile z |
| 16 | u64 | Systems in the tile |
| 24 | u32 | Record count `n` |
| 28 | u8 | Age buckets per cell `B`: 13 for an aggregate, 0 for a leaf |
| 29 | 3 bytes | Zero |

The header's level, x and z equal the row's key, and its kind and system
count equal the row's `kind` and `systems`. Unused flag bits, the three
trailing header bytes and any padding are zero; a reader rejects a tile that
sets them.

Leaf body, `23·n` bytes, records sorted by strictly ascending address
(addresses are unique within a leaf):

| Offset | Type | Field |
| --- | --- | --- |
| 32 | u64 × n | System address |
| 32 + 8n | f32 × 3n | `x, y, z` per record, in light years |
| 32 + 20n | u16 × n | Seen day: whole days from 2014-01-01T00:00:00Z; 65,535 is unknown |
| 32 + 22n | u8 × n | Flags: bit 0 population known, bit 1 population ≥ 1 |

A leaf holds `1 ≤ n ≤ 262,144` records; only an empty root may hold none. Its
child mask and `B` are 0. Without the `truncated` flag the header's system
count equals `n`; with it the count is greater than `n`. The seen day is
`floor((seen_at − epoch) / 86,400 s)`. A time before the epoch is day 0. An
unknown time is 65,535: no stamp, the missing-clock sentinel, or a time later
than the read time of the scan batch, exactly as for bucket 12 below. Flag
bits 2–7 are zero.

Coordinates are multiples of 1/32 ly in the sources, which `f32` represents
exactly at galaxy scale. Addresses stay unsigned 64-bit values; the browser
reads them as `BigUint64Array` and formats decimal strings.

Aggregate body, records are nonempty cells sorted by ascending cell index.
`a = 32 + 2n` rounded up to a multiple of 4.

| Offset | Type | Field |
| --- | --- | --- |
| 32 | u16 × n | Cell index `cz·64 + cx` |
| a | f32 × n | Mean Y of the cell's systems |
| a + 4n | f32 × n | Population standard deviation of Y |
| a + 8n | u32 × n | Systems |
| a + 12n | u32 × n | Systems with population ≥ 1 |
| a + 16n | u32 × B·n | Age counts, bucket-major: bucket `b` of record `i` is at index `b·n + i` |

An aggregate holds `1 ≤ n ≤ 4,096` records and never sits at the maximum
level. Child mask bit `i` is set exactly when quadrant `i` (cells with
`cx ≥ 32` for odd `i`, `cz ≥ 32` for `i ≥ 2`) holds a system, and that child
row exists. Every record has at least one system, populated systems do not
exceed systems, the thirteen age counts sum to the systems, and the records'
systems sum to the header's count. Mean and deviation are computed in `f64`
and rounded to the nearest `f32`.

Column-major arrays let gzip remove the zero high bytes of small counts and
let the browser view each column as a typed array without copying.

### Tile format 2

The [Rust codec](../../edd-galaxy/src/explorer/v2.rs) supports a second
generation format. The browser supports formats 1 to 3.
Select the decoder by the generation's `format` and require matching magic
on **every** tile. Format 2 uses `EGT2` at offset 0. The rest of the header,
the entire leaf body, and all aggregate columns through the age counts use
the format 1 layout and validation rules. This preserves exact leaf
coordinates, unsigned addresses, population counts and height moments.

#### Generation and band ownership

For `format = 2`, add the following required field to the [manifest](#manifest).
Require this exact array at every level, including when resuming a build.

```json
{
	"height_edges_ly": [
		-4096, -2048, -1536, -1024, -896, -768, -640, -512, -384, -256, -128,
		0, 128, 256, 384, 512, 640, 768, 896, 1024, 1536, 2048, 4096
	]
}
```

The zero-based band number is the number of edges ≤ Y. Interior bands are
lower-inclusive and upper-exclusive. Band 0 covers Y below −4,096 ly,
band 23 covers Y ≥ 4,096 ly, and all heights must be finite. The tails
retain every outlier's weight. Only leaves recover individual positions.
The 16 central bands resolve 128 ly intervals out to ±1,024 ly. Three
wider intervals and a tail on each side keep the total at 24 bands,
or 96 bytes per expanded cell. Ages and heights are separate histograms.

Count each deduplicated system once **before** limiting leaf records.
Merge corresponding bands of the four finer cells to coarsen a summary.
The [shared fixtures](../../fixtures/explorer/golden-v2.json) include
two alternatives for the same cell. Both have eight systems, mean zero,
deviation 600 ly and eight unknown ages. In `aggregate-layers-v2.bin`
the four systems at each of ±600 ly occupy bands 7 and 16. In
`aggregate-center-v2.bin` the counts in bands 3, 12 and 20 are 1, 6 and 1
for −1,200, zero and +1,200 ly.

#### Profile bytes and limits

At `a + 68n`, append one profile per cell in ascending cell-index order.
Each starts with a `u8` run count (1–12), followed immediately by that
many runs. At run offset `p` read the following fields.

| Offset | Type | Field |
| --- | --- | --- |
| p | u8 | First occupied band `s` |
| p + 1 | u8 | Number of consecutive occupied bands `k` |
| p + 2 | u32 × k | Positive counts for bands `s` through `s + k − 1`, little-endian |

The next run or profile starts at `p + 2 + 4k` without padding. Use
unaligned reads such as `DataView.getUint32(offset, true)`. Require
`k ≥ 1`, `s + k ≤ 24` and each subsequent start **greater than** the
previous exclusive end. This leaves at least one zero band between runs.
Unlisted bands are zero. Sum in at least 64 bits in Rust and require equality
with the cell's system count. Reject missing or extra bytes. The shared
[rejection cases](../../fixtures/explorer/reject-v2.json) use the same byte
edits and optional resize as format 1.

Each profile occupies 7–99 bytes. A full run costs 99 bytes and splitting
it saves at least four count bytes per two-byte run header. Check
`1 ≤ n ≤ 4096` and total length in `[a + 75n, a + 167n]` before allocating
cells. Parse runs into fixed arrays. The maximum aggregate is 692,256
uncompressed bytes, with at most 98,304 expanded counts (393,216 bytes)
or 688,128 bytes for the complete Rust cell array on the measured target.
Leaves still set the global raw limit of 6,029,344 bytes. The Rust reader
caps compressed input at 6,094,880 bytes, accepts one gzip member, and
reads at most one byte past the raw limit to detect excess output.

#### Layout comparison

Run the [comparison test](../../edd-galaxy/src/explorer/v2_tests.rs) with
`cargo test -p edd-galaxy --release --lib manual_height_layouts -- --ignored --nocapture`.
Both synthetic grids fill 4,096 X/Z cells, with either one occupied band
per cell or all 24. Each occupied band has 1–4 systems. The dense
experiment appends 24 little-endian u32 counts per cell. Both decoders
validate totals and produce identical expanded arrays. The table gives
whole-tile bytes at gzip level 6 and one release run's median time per
validated Rust decode over nine batches of 100, excluding inflation.

| Bands per cell | Layout | Raw bytes | Gzip bytes | µs per decode |
| ---: | --- | ---: | ---: | ---: |
| 1 | Format 1 | 286,752 | 29,187 | 52.3 |
| 1 | Dense experiment | 679,968 | 39,165 | 92.8 |
| 1 | Format 2 runs | 315,424 | 35,870 | 77.5 |
| 24 | Format 1 | 286,752 | 81,258 | 52.3 |
| 24 | Dense experiment | 679,968 | 124,426 | 94.0 |
| 24 | Format 2 runs | 692,256 | 130,636 | 92.9 |

Runs save 364,544 raw bytes and 3,295 gzip bytes on the sparse grid.
The fully occupied case costs 12,288 more raw bytes and 6,210 more gzip
bytes with similar decode time. Format 2 uses runs throughout to keep one
layout and bound the cost of sparse tiles. Timings vary by machine.
These fixtures do not estimate production occupancy or browser frame time.

For the streaming builder, use `v2::FORMAT`, `v2::Manifest::new`,
`Pyramid::{summarize_v2, subtree_v2}` and `v2::{aggregate_tile, leaf_tile}`. Use
`v2::CellSum::{add, merge}` and `v2::coarsen` for checked accumulation.
`parts` exposes the original full-precision summary and 24 counts for
versioned scratch storage. Restore both with `from_parts`. Format 1
summaries alone cannot reconstruct the counts. Verify stored tiles with
`v2::decode(&decompress(payload)?)`.

### Tile format 3

Format 3 adds the systems without a scan to format 2. [What counts](../EXPLORATION-POTENTIAL.md#what-counts-as-a-star-without-a-scan)
is decided by the builder, so the format only has the result. The magic is `EGT3`.
Everything that this section does not name is as in format 2.

- **Leaf.** Flag bit 2 (value 4) of a record says that the system has no scan. Bits 3–7 are zero.
- **Aggregate.** After the height profile of all systems, each cell has a second profile of the same layout for its
  systems without a scan. Its run count is 0 if there are none, so it takes 1–99 bytes. No band may have more
  systems without a scan than systems. The two profiles of a cell are next to each other.
- **Manifest.** `unscanned` is the number of such systems as a decimal string, and `unscanned_check` is `bodies`
  or `totals`. Both are required, next to `height_edges_ly`.

The [shared fixtures](../../fixtures/explorer) have golden and rejection cases for it, as for the other formats.

#### Why one set of tiles

A second set in the present format, built only from systems without a scan, could be drawn nearly as it is. The
measured sizes are from a release build of 2 million made-up systems:

| Systems without a scan | Format 2 | Format 3 | Second set beside format 2 |
| ---: | ---: | ---: | ---: |
| 10% | 53.9 MB | 54.9 MB (+2%) | +5.6 MB (+10%) |
| 35% | 53.8 MB | 55.9 MB (+4%) | +19.4 MB (+36%) |
| 60% | 53.5 MB | 55.8 MB (+4%) | +30.6 MB (+57%) |

Format 3 also needs less elsewhere:

- The share of the known stars needs both counts for the same cell. With two sets the browser would load both and
  match cells of tiles that are divided differently, because leaves end at different depths.
- Changing the color of the map loads nothing, as with the other readings.
- One generation is staged, published and rolled back. Two sets could be from different scans.

The cost is on every reader: a root tile was 8.2–8.6 KB instead of 5.9 KB. A reader that only wants another reading loads the few percent more.

### Age buckets

The build fixes `midnight`, the UTC midnight at or before the scan start, and
eleven edges `midnight − m` calendar months for
`m = 1, 2, 3, 4, 6, 9, 12, 18, 24, 36, 60`. The manifest lists the edges as
instants, so clients never recompute them.

| Bucket | Seen |
| --- | --- |
| 0 | At or after edge 1 (within about a month) |
| 1–10 | Before edge `k`, at or after edge `k+1` |
| 11 | Before the 60-month edge |
| 12 | Unknown: no stamp, the missing-clock sentinel, or a time later than the batch's read time |

"Not seen in N months" sums the buckets older than the N-month edge.
The build also stores the coverage snapshot, with the same edges. Edges fall
on UTC midnights, so the leaf's day number classifies a system into the same
bucket as its aggregate cell. Unknown ages match no threshold, as on the
current page.

### Selection and budgets

The client walks the quadtree from the root on every camera change:

1. Skip a tile whose column is outside the view, with a 6% margin so tiles
   at the edge are ready before they scroll in. The column is the tile's X/Z
   square and its own height range. Realistic 3D on format 2 takes the
   outer edges of all occupied bands, clipped to the manifest range.
   Other aggregate views use the mean ± 2.5 deviations. Leaves use exact
   heights. Each quadrant uses only its own cells.
2. Compute the tile's projected cell size in pixels from the camera and the
   nearest point of the column.
3. An aggregate whose cell is larger than 4 px is a candidate for
   refinement: its loaded children replace their quadrants, and missing
   children are requested. A leaf is always drawn as points.
4. By default, refine the largest cells on screen first, then the nearest. A step
   that would draw more than 128 tiles or exceed the view's point budget
   is skipped and smaller steps are still tried. Charge one point per
   leaf record or aggregate cell. For measured haze charge one per
   occupied band before merging, up to 98,304 per aggregate. Subtract
   hidden quadrants before charging their replacements. The frame uses
   the coarser tile for a skipped step.

When the draw range is smaller than the root tile, Realistic 3D on format 2
counts and packs only bands that could intersect the view. It bounds the
visible heights of each 8 × 8 block of cells using the draw sphere and four
side planes, with padding for rounding. The resulting band ranges are part
of the draw signature. In this mode, rank candidates by the square root of
cell width in light years divided by distance to the column. Use a minimum
distance of one quarter of the camera's distance to the pivot so crossing
a tile edge does not give one side overwhelming priority. Requests use
the same ordering as refinement. The pixel threshold still uses the actual
projected size.

Both limits are constants in the client, independent of store size. A leaf
contributes at most `leaf_cap` points, or 262,144 at the maximum level, and an
aggregate at most 4,096 cells. The root is always drawn once loaded, and no
other step may cross a budget. The default is 300,000 points. Realistic
3D on WebGL allows 360,000 at rest. Automatic orbit and the CPU renderer
retain the default 3D budget. Settled views request four tiles at a time and cancel obsolete
requests. Generation-specific URLs carry a private, immutable one-year
HTTP cache policy. The decoded LRU is scoped to generation, format and
credential. It targets 640 entries and 128 MiB of tile buffers, counting
the shared input buffer once plus 96 bytes per format 2 aggregate cell for
the expanded counts. A full format 2 tile takes at most 1,085,472 bytes
for an aggregate or 6,029,344 bytes for a leaf. Derived grids and renderer
storage are separate. Tiles read in the latest walk or arriving for the next one can exceed either limit until
the view moves on. Evicting these tiles would cause repeated reads.

In Realistic 3D, a change of more than 1° in pitch or yaw,
3% in distance or 2% of the target distance in translation switches to
6 px cells and a 120,000-point budget. Format 1 applies this only beyond
250 ly. Format 2 keeps motion detail throughout the zoom. Starting below
650 ly, each 50 ly step inward adds 10,000 points and reduces the cell
threshold by 0.25 px, up to 200,000 points and 4 px. WebGL renders the haze
at half the width and height while keeping projection and spacing in CSS
pixels. It prepares both haze targets at the initial 3D draw and on resize
so switching resolutions does not block on a framebuffer status check.
The extra R16F target takes two bytes per half-resolution pixel.
Motion discards queued reads, lets started reads finish and issues new reads
only while fewer than two are in flight. The ordinary budgets return after
200 ms at rest.

A 3D view has a draw range, measured from the eye: 2.5 times the distance to
its target when close, widening by that multiple again for every 500 ly of
the distance, and at least 60 ly. Tiles past the range are neither selected
nor loaded, and items fade out over the last 60% of it, a cell as a whole
from its center. Close to a system the
budgets are therefore spent on the systems around it instead of the disc
seen edge-on behind them, while a view of a region or of the galaxy reaches
all of it. A 2D view has no range.

### Camera, projection and height

Coordinates are the store's: X right, Y galactic north, Z toward the core,
in light years. The camera is an orbit camera with a target point, a distance,
a yaw and a pitch.

- **2D** is an orthographic top-down view (pitch 90°), +Z up, matching the
  current map. Scale is pixels per light year.
- **3D** is a perspective view with a 50° vertical field of view. Pitch is
  limited to 5°–89.9° either side of the plane so the camera never passes
  through the target.
- Toggling keeps the target and matches scale at the target distance, so the
  point under the screen center does not move.

A leaf draws each system at its own Y. An aggregate cell without a measured
profile projects as a cloud centered at its mean Y, with vertical spread
estimated from the cell's standard deviation. A selected system gets a stalk to the
Y = 0 plane, and the plane shows a faint grid, as depth cues.

In format 1 Realistic 3D, an isolated high deviation can draw a spike above
the disk. Each tile limits the haze spread to 1.25 times the average
deviation of occupied cells in the surrounding 3 × 3 square. A column
whose projected height grows from half to twice its width gradually
splits into a central Gaussian and two smaller ones on opposite sides.
The pair takes up to 88% of the vertical variance. Its fixed offsets
come from the tile and record, so the samples move with the cell.
The three weights preserve the count and mean. This is an estimate.
Format 1 cannot distinguish different height distributions with the
same moments.

In [format 2](#tile-format-2) Realistic 3D both renderers use the same
samples. A single occupied band uses the cell's measured mean and deviation.
Otherwise each occupied band contributes its full count at its midpoint
with the variance of a uniform interval (width² / 12). The manifest bounds
clip the intervals, including the open tails. These are estimates of
positions within a band. No extra sample is placed at the cell mean.

Merge only consecutive occupied bands whose first and last centers fit
within one CSS pixel. A conservative tile-wide bound on projected motion
per light year is focal length times maximum horizontal distance from the
eye divided by minimum depth squared. Round the allowed span down to a
power of two and keep bands separate across the near plane. Combine count
and weighted first and second moments before rounding into the frame.
A change of span invalidates the packed frame. The 2D and analytical
views keep cell summaries because the age and height histograms do not
provide joint counts. See [offline measurements](../../apps/edd-ui/README.md#realistic-3d-and-profiling).

### Renderer

Both renderers draw a continuous **density cloud** and **stars** over it
where systems are far enough apart to resolve. All color modes in 2D and
3D use WebGL2 where available, with the CPU as a fallback. An overlay
canvas draws labels, the grid, selection and stalks with ordinary 2D calls.

**The cloud measures projected density.** Every system adds its weight times the
square of the pixels per light year at its depth, so a cloud pixel holds
systems per square light year across the line of sight. The analytical tone curve is
logarithmic over a fixed range, from 1 system per 10,000 ly² up to 2 per
ly². Nothing is normalized to the frame, so a region keeps its brightness
while the view zooms or pans, and in 3D a distant region is as bright as a
near one of the same depth. A tilted view is brighter where the line of sight
passes through more of the disc.

**CPU rendering.** A pyramid of buffers accumulates the cloud and
collapses coarse to fine with a bilinear upsample. In analytical 2D a 4 px kernel
uses a 3 × 3 quadratic B-spline. Wider cells split into a lattice of up to
8 × 8 samples. In Realistic 2D and all 3D views, a continuous elliptical kernel separates horizontal
width from the projected vertical spread. Its weight is normalized by
area. Wider cells blend between adjacent pyramid levels to avoid sharp
transitions as the camera tilts. Leaves retain their exact positions and
use local spacing to spread their unresolved light.

**WebGL2 rendering.** The client subtracts a nearby origin from both
the star coordinates and the eye before converting to GPU floats. This
keeps close views smooth even near the galactic rim. The origin follows
when the target moves more than 256 ly along any axis. Between tile,
band grouping, styling and origin changes, camera moves update only uniforms.
Instanced quads project the ground and height variances through the local
perspective transform in 3D. In 2D only X and Z affect the projection.
The fragment shader adds each Gaussian into a floating-point texture at
CSS resolution (half resolution for flat and moving Realistic haze). Realistic uses one density channel. The other modes store
total density, the share to dim under resolved stars, dated density and
the weighted sum of ages or stale density. A full-screen pass computes
ratios after accumulation. Undated systems contribute to brightness and
pull the hue toward gray. Analytical markers use alpha blending to keep
their legend colors. Realistic adds bright cores and faint halos.
Format 1 also adds fine texture on the distant disk from a
separate buffer of root cells. Its seeded positions stay fixed as child
tiles load and fade with distance and projected area. These samples have
no pickable identity. Missing float support, shader failure, an incomplete
framebuffer or context loss selects the CPU canvas.

**Stars come out of the cloud by spacing.** For each leaf system and each
aggregate cell the renderer estimates the mean spacing on screen of the
systems around it, from a 32 × 32 count grid per leaf or the cell's count,
smoothed over a 3 × 3 neighborhood. Realistic 3D includes the projected
thickness of that neighborhood, up to its width, in the area used for
star spacing and distant speck visibility. Systems fade in as stars from
3 to 14 px of spacing in Realistic and 3 to 10 px elsewhere.
Only leaves supply pickable individual stars. Flat analytical views also
show up to eight seeded samples per aggregate cell. Realistic 2D uses
these samples only when the whole cell fits that limit. Larger cells
and all 3D aggregates stay in the cloud until leaf positions arrive. Both Realistic projections ease in
leaf stars near the budget cutoff, leaving the unresolved share in the haze.
Over 3 to 20 px the cloud under them dims to 6% of its opacity and stays
there: a resolved region is its stars on a nearly dark ground, with a trace
of the cloud where systems are dense. The default realistic view shows
stars on a near-black ground, with haze for the unresolved share. Both projections
use a cool outer haze and a warm core. Both use a 4 px threshold at rest.
The flat view keeps its 150,000-point budget at rest and uses 8 px cells
and 120,000 points in motion. It spreads thin regions
over four local spacings, capping this extra smoothing at 4 px. A view of the whole
galaxy would leave it nearly dark, so the haze is lifted with the distance
from the eye to the target: from 3,000 to 40,000 ly it comes to count each
system 8 times and to be 1.4 times as opaque, and the legend's ends follow.
In Realistic 3D the legend also follows pitch. To retain contrast along
long sightlines, the density needed to reach the bright end increases
by a factor of `1 / sqrt(0.01 + 0.99 sin²(pitch))`. The factor is one
from above and stays below ten near the plane. The density, last-seen
and stale-share readings are choices in the toolbar and in the `layer`
parameter, which is left out for the realistic view.

In 3D the cloud fades as the camera approaches its target, from full
opacity at 250 ly to zero at 80 ly. Realistic 3D uses the same smooth
transition to increase star radius by up to 18% and intensity by up
to 32%. A faint blue background brightens toward the galactic plane
according to the latitude of each viewing ray. This illustrative light
is independent of tile arrivals and carries no density weight.
Each leaf star also fades in over a stable portion of this interval.
Near the refinement limit the renderer
eases individual stars out before their tile disappears. It uses the
parent's projected cell size and estimates the cutoff from the final 30%
of the tile and point budgets. Both renderers use the same per-tile
weights. A star nearer
than the view's target is drawn larger, and in the density reading a system
known to be populated has its own color. In Realistic 3D within 250 ly,
the dashboard system search can supply up to 100 nearby main star classes.
A lossless address match on a leaf overrides the ordinary marker with a
spectral tint and illustrative radius. Tile bytes are unchanged. The
class comes from the search result, which can differ in age and coverage
from the tile generation. No luminosity measurement is inferred.

**Profiling.** The [camera profiler](../../apps/edd-ui/README.md#realistic-3d-and-profiling)
replays a 14-second disk tilt, a 72-second round trip through the stars
around Sol or a tab-local camera recording against either
renderer. The first drawn pose establishes the clock. Each following pose
uses elapsed time, so a slow draw skips ahead along the same track.
Tile-only redraws do not increase the reported frame count. Compare
repeated runs on the same view and check the recorded tile workload.

The separate Landings preset follows three eased quadratic Bézier paths
in the disk, pausing at all four waypoints. Its motion clock pauses
during tile refinement and blending. For each pose the landing clock
records the first full-budget draw, the draw with no remaining tile
requests and the last blend submission. A budget-limited view can finish
even if the pyramid contains finer levels. Moving again invalidates an
unfinished measurement. The pixel diagnostic replays individual arrivals
at fixed poses separately to avoid readback stalls in the timing run.

### Showing newly loaded tiles

While a Realistic view is stationary and waiting for tiles, keep the
rendered map before drawing labels and grid lines. When the visible tile
keys or quadrants change, crossfade between the two map images over
160 ms. A further arrival starts from the current mixture. The WebGL
renderer keeps the images in GPU textures and the CPU renderer uses
two canvases. Neither redraws the point set on animation ticks. Picking
uses the latest selection throughout.

During the 200 ms motion debounce, cache completions alone do not
redraw the moving map. The next camera pose uses the latest cache.
At rest, WebGL redraws the last moving map once to capture its discarded
framebuffer before reusing the point buffer. The CPU canvas already
holds that image. Blend to the settled map even when the only change is
haze resolution. This avoids capturing a pair of textures on every move.

Camera, renderer, size and data-source changes discard the images.
Reduced motion, analytical views and drawing buffers above 8,847,360
pixels skip the effect. The last fade releases its buffers.

### Tile updates

Tiles are a **snapshot generation**, like the coverage snapshot. The manifest
states when the scan started and completed, and the explorer shows it.

- A build writes a new generation beside the current one and publishes it in
  one short transaction. Readers name the generation in every tile URL, so a
  view never mixes two. The build then deletes generations older than the
  previous one in batches.
- Positions do not change, so a stale generation is wrong only about systems
  added or observed since its scan. It errs toward reporting a system as
  stale.
- A later slice adds an overlay of systems written since the scan (see
  [Delta overlay](#delta-overlay)). Until then a bulk import or backfill is
  followed by a rebuild.
- Without any generation, the explorer falls back to the coverage snapshot's
  galaxy grid as a single flat aggregate layer and says so.

## Interaction model

- **Route and chrome.** `/explorer` is a React route in the existing shell. The
  canvas fills the viewport below a toolbar; panels float over it. The toolbar is
  one line, or two on a phone. It shows the projection, the search and three
  menus: the color reading with its age threshold, **Fly to** and **Options**.
  **Full screen** uses the Fullscreen API on the explorer element and falls
  back to the filled viewport where the API is unavailable. `/galaxy` redirects
  here and keeps the selected system.
- **Legend and status.** The legend has only its title, ramp and marks, and folds
  to a chip. Its sentences are in **Help**. The scale, position, number of systems
  and date float over the map without a strip of their own. One button and `H`
  hide all of it, and the browser remembers that. Notices and the loading message
  are at the top left and stay. The generation, tile and point counts are at the end of **Options**, for
  the people who maintain the store.
- **Map alone.** `Shift+H` and **Hide toolbar** in **Options** hide the toolbar, the
  page's header and a phone's links, so the map fills the window. The options button
  stays at the top right, first in the Tab order, and its menu takes over the toolbar's
  choices, a search over the map and links to Search and Commander. `/` opens that search
  too. The camera keeps its target and distance. The browser remembers the choice, for
  this page only.
- **2D/3D toggle.** A toolbar button and the `2` and `3` keys.
- **Mouse.** Drag pans in 2D and orbits in 3D. Dragging right swings the
  near side of the disk to the right. Shift-drag or secondary-button
  drag pans in 3D. The wheel zooms about the cursor. In 3D, if the cursor
  ray meets the target plane farther from the pivot than the camera's
  orbit radius, the anchor weight falls as the inverse square of that
  distance ratio. This bounds the pivot shift by the change in orbit
  radius and makes it approach zero at the horizon. Click selects the nearest
  drawn system within 10 px of the press. The first 4 px of movement count
  as a click until the drag threshold is crossed. Clicking an aggregate cell
  opens its system list.
- **Height in 3D.** Drag the right-hand grip vertically to move the map
  along galactic Y. Flick to glide and touch to stop. Double-tap or
  double-click to return to Y = 0. Page Up and Page Down raise and lower
  the camera target. The URL keeps its height in the middle coordinate of `t`.
- **Orbit selection.** When enabled in 3D, selecting a system centers it,
  zooms to 60% of the current distance or 60 ly, whichever is closer, then
  orbits at 3° per second. The destination settles once for URL history and
  nearby class lookup. Navigation, replay or clearing the selection stops
  the animation. Reduced motion skips both the flight and the rotation.
- **Touch.** Drag a finger or pen to pan on the target plane in either view.
  Flick to glide unless reduced motion is on. Touch to stop. Tap to select.
  In 3D, slide two fingers side by side up toward the horizon or down toward
  an overhead view. In 2D this pans. Otherwise the midpoint pans, a pinch
  zooms and a twist turns in 3D, all around the same point. Near the horizon
  the map limits movement as the plane falls out of reach. Lift your fingers
  to switch between tilt and other gestures. Spreading two fingers over the
  selected star at the closest view takes you into its system. Pinch back out
  and keep pinching to zoom out on the galaxy map. Turn on **Map buttons**
  in **Options** to zoom in either view or turn and tilt in 3D with a single
  pointer. Hold a button to repeat. The browser remembers this setting.
- **Keyboard**, with the canvas focused: arrows pan, `+`/`−` zoom, `Q`/`E` yaw,
  `R`/`V` pitch, `0` resets, `C` flies to the commander, `T` opens the nearest
  targets, `F` toggles full screen, `H` hides or shows the legend and scale, `Shift+H` the toolbar, `/` focuses search, `[` and `]` step the
  age threshold, and `Escape` closes the inspector. A ring marks the point
  selected by Enter while the canvas has keyboard focus. **Help** in the
  options and `?` toggle map controls and the current legend even on narrow screens.
- **Fly-to.** The search box uses the existing prefix search
  (`GET /v1/galaxy/systems?q=`). Choosing a result animates the target to the
  system at a 60 ly distance and selects it. Landmark shortcuts cover Sol,
  Sagittarius A* and Colonia. **Commander** and the `C` key fly to the
  commander's confirmed location from the private commander context feed,
  read again for each flight, and select that system when its address is
  known. The button is disabled without a location, and the map marks the
  position. The flight notice reports age and journal gaps. A failed refresh
  can reuse the last confirmed position with a warning. Transient failures
  retry after 15 seconds. A refused read hides the location and stops polling.
  Animation eases over 600 ms and is skipped under
  `prefers-reduced-motion`.
- **Nearest targets.** **Targets** and the `T` key open a panel that finds the
  nearest places to explore, sell discoveries, farm or trade materials, repair or
  mine. Each kind of target is a search of the Search page with its form filled
  in, so the explorer adds no request of its own, and a link opens the same
  search there. The [API runs the searches](../GALAXY-SEARCH.md). Distances are
  measured from the commander's last confirmed position, the selected system or
  the view center, within 100 to 20,000 ly. The panel asks for 50 results and
  lists them by system, nearest first, each with the age of the report it relies
  on and a bookmark button. Farms that players reported come before the other
  bodies with a material, because a report of collecting it there says more than
  a scan. The panel says where the search was measured from, and how far it is
  complete when the time was up. The map numbers each listed system, and the
  name of a system selects it and flies there. A search runs only when asked
  for. The panel loads when it is first opened, because it brings the forms of
  all searches along.
- **Selection and inspector.** The selected system shows a ring, a name label
  and the existing inspector panel (`/v1/galaxy/system/{address}`). Hover shows
  coordinates, last-seen day and age. Leaf tiles carry no names, so hover names
  come from the inspector read for the selected system only.
- **URL state.** The route keeps the view in search parameters and writes
  them once the camera has been still for a quarter of a second, pushing one
  entry per settled view.

| Parameter | Meaning | Example |
| --- | --- | --- |
| `m` | Mode | `2d`, `3d` |
| `t` | Target `x,y,z` in ly, 0.1 ly precision | `25.2,-20.9,25899.9` |
| `d` | Distance in ly | `1200` |
| `yaw`, `pitch` | Degrees, 0.1° precision | `35`, `40` |
| `age` | Stale threshold in months, one of the manifest's steps | `12` |
| `layer` | What the map shows; left out for the realistic view | `density`, `age`, `potential` |
| `system` | Selected address as a decimal string | `10477373803` |

`system` reuses the dashboard's existing parameter, which the router already
keeps as a string so 64-bit addresses survive. Unknown or out-of-range values
fall back to defaults and are rewritten.

## Staleness search

### What "seen" means

`seen_at` is `galaxy.system.updated_at`, the time at which somebody last reported
anything about the system ([scan query](../../edd-galaxy-sync/src/database/explorer_scan.sql)).
A time later than the scan's or before the game existed is unknown.

- A plotted route does not advance it, because plotting it takes
  nobody to its systems. A system known only from routes has an unknown day.
- Every projected EDDN journal event for a system patches the system's name
  and coordinates with the message time, so jumps, scans, dockings and signal
  discoveries all advance it.
- A Spansh record contributes the system clock selected at ingestion.
- A market update writes only the station row and does not advance it.
- It is a public-source time. It says nothing about whether the commander
  visited; private journal history is a separate store.
- The directory's `observed_at` is the *oldest* of the name and position
  stamps and answers a different question. The explorer labels its value
  "last seen" and does not reuse that field name.

### No new entity index

A B-tree on a `seen_at` expression over the live system rows would need a
concurrent build across the whole entity table, about 2 GB at 47M systems,
and maintenance on every EDDN write. It still could not answer "stale and
near here": the planner would pick one of the age or space index and filter
by random heap reads. The tile pyramid already stores age with position, so
it is the index.

### Color readings

Brightness always shows density. The toolbar's color menu chooses what the
hue shows:

- **Density**: one hue.
- **Last seen**: the mean age of the systems under a pixel, on a sequential
  ramp from yellow for recent to purple for the oldest age bucket.
- **Stale share**: the share of dated systems older than the "Not seen in"
  threshold, on the same ramp from yellow for none to purple for all. Setting a threshold selects this reading, and
  leaving it turns the threshold off.

Both readings share one ramp, so yellow always marks recent reports and a
dense but old route does not look like recent activity.

Systems with no known age are gray in both hue readings. A star takes the
hue of its own system. The legend names the reading, both ends of the ramp
and what a point is. The URL keeps `layer` and `age` as before; a threshold
means the stale share whichever layer is named. All three are a client-side
recoloring of loaded tiles: changing them issues no request.

**Exploration potential** also recolors loaded tiles, but its brightness is the number of systems
[without a scan](../EXPLORATION-POTENTIAL.md), not of all systems. Scanned ones give 3% as much light, enough to see where
they are. The hue is the share without a scan, on a ramp of its own from dark blue to yellow. Two choices keep crowded places from
looking attractive:

- The low end of the ramp is dark. With equally bright colors the bubble around Sol was the brightest place
  on the map, although nearly all of its systems are scanned.
- Brightness does not follow the share alone, or a single star far out would look like a large pocket.

In 3D it is drawn as a volume with the measured height bands, and with the point budgets and tile
fades of the realistic reading. On formats 1 and 2 it takes the systems of unknown age instead, which are those
known only from plotted routes, and says so. Its nearest systems come from the same best-first tile search as the
stale ones, and one read of the catalog adds names and drops what was scanned since the build.

**Estimate unlisted systems** draws cubes with estimates from the Rust API over that. The search for them
runs only while they are switched on.

Its panel opens the [expedition planner](../EXPEDITION-PLANNER.md), which fixes the area, so
flying to a stop asks for no new estimates. The trip lies below the marks of the overlay:
a solid line for a leg of one jump, and a broken one where the way was not checked.

### List and search

The stale list shows systems older than the threshold, nearest first, with
last-seen day, age and distance. Its center is the selected system, or the
camera target when nothing is selected. Selecting a row flies to the system.

The search is best-first over the quadtree:

1. Keep a queue of tiles ordered by the X/Z distance from the center to the
   tile square. That distance is a lower bound on the 3D distance to anything
   inside.
2. Pop the nearest tile. For an aggregate, enqueue each child whose
   quadrant has a nonzero stale count in the parent's cells. For a leaf, add
   its stale systems to the results with their 3D distances.
3. Stop when `limit` results are held and the next tile is farther than the
   farthest held result, or when the tile budget is spent.

The first version runs in the browser against the tile feed, with a budget of
48 tiles and a limit of 200 rows. A search that stops on the budget reports
the radius it covered and offers to continue from that frontier. A region
search is the same walk restricted to tiles that intersect a box.

Results come from the tile generation. Rows are labeled with the build time
until the delta overlay exists.

### Filters and routes (later slices)

- **Population, economy, stations.** A small `edda_galaxy.settled_system`
  table holds one row per system with population ≥ 1 or a non-carrier station:
  address, coordinates, `seen_at`, population, allegiance, primary economy,
  government, security, station count and largest pad. The forward path
  maintains it. A backfill extractor on the existing chunk walk fills it from
  retained records, which also recovers Spansh population the entity
  projection lacks. On the order of 10^5 rows at roughly 200 B is tens of
  megabytes with an X/Z GiST index, so any filter combination is a bounded
  read. Population keeps three states: observed positive, observed zero and
  unknown.
- **Along a route.** The same best-first walk with distance measured to a
  polyline of at most 256 waypoints and a corridor radius. It runs in the Rust
  API (`POST /v1/galaxy/stale-systems`) so the MCP bridge can offer it, and it
  reuses the tile codec written for the builder.

## Data pipeline and storage

```mermaid
flowchart LR
	E[("galaxy.system")] -- "block-range scan,<br/>short transactions" --> S["scratch partitions<br/>23 B per system"]
	S -- "one partition at a time" --> B["tile builder"]
	B -- "batched inserts" --> T[("explorer_tile<br/>new generation")]
	B -- "publish" --> G[("explorer_generation")]
	T --> F["Bun tile feed"]
	G --> F
	F -- "gzip passthrough,<br/>immutable cache" --> C["browser: select, decode, splat"]
```

### Tables

```sql
CREATE TABLE edda_galaxy.explorer_generation (
	generation bigint PRIMARY KEY CHECK (generation > 0),
	started_at timestamptz NOT NULL,
	completed_at timestamptz,
	format smallint NOT NULL CHECK (format > 0),
	status text NOT NULL CHECK (status IN ('building', 'ready')),
	manifest jsonb NOT NULL DEFAULT '{}'
);
CREATE TABLE edda_galaxy.explorer_tile (
	generation bigint NOT NULL,
	systems bigint NOT NULL CHECK (systems >= 0),
	x integer NOT NULL CHECK (x >= 0),
	z integer NOT NULL CHECK (z >= 0),
	level smallint NOT NULL CHECK (level BETWEEN 0 AND 13),
	kind smallint NOT NULL CHECK (kind IN (1, 2)),
	payload bytea NOT NULL,
	PRIMARY KEY (generation, level, x, z)
);
ALTER TABLE edda_galaxy.explorer_tile ALTER COLUMN payload SET STORAGE EXTERNAL;
```

The payload is already gzip, so `EXTERNAL` storage skips a second compression
pass, as `system_record_chunk` does. The migration grants `SELECT` on both tables
to the bound public reader, like migrations 0053 and 0054. The dashboard's
database login needs the same grant. There is no foreign key: generations are
removed by the builder in batches so no single statement deletes hundreds of
thousands of rows.

### Manifest

`explorer_generation.manifest` records the constants a reader needs:

```json
{
	"root": {"x0": -65536, "z0": -32768, "edge_ly": 131072},
	"grid": 64, "max_level": 13, "leaf_cap": 4096,
	"day_epoch": "2014-01-01T00:00:00Z",
	"age_months": [1, 2, 3, 4, 6, 9, 12, 18, 24, 36, 60],
	"age_edges": ["2026-11-13T00:00:00Z", "…"],
	"systems": "47000000", "outside": "0", "without_coordinates": "0",
	"y": {"min": -5000.0, "max": 5000.0},
	"tiles": {"aggregate": 12000, "leaf": 36000},
	"payload_bytes": "1100000000"
}
```

Counts that can exceed 2^53 are decimal strings. The example values are
illustrative.

### Build

`eddington galaxy explorer-tiles build` runs three resumable phases.

1. **Scan.** Read `galaxy.system` in block ranges with
   `ctid >= $1 AND ctid < $2` (a TID range scan), one short read-only
   transaction per range under a statement timeout, with an optional delay
   between ranges. Each row yields address, coordinates,
   `seen_at` and the population state. Records are appended to scratch files
   partitioned by level-6 tile (2,048 ly squares). The next block number is
   the cursor.
2. **Build.** Process one partition at a time in memory: deduplicate by
   address keeping the last read, which is the newest version of the row,
   subdivide, encode tiles and keep each partition's cell summary. Levels 0–5
   are summed from the level-6 summaries at the end. A node above level 6 with
   at most `leaf_cap` systems becomes a leaf from its partitions' records, and
   the partitions below it are not built on their own.
3. **Write and publish.** Insert tiles in batches of a few hundred per
   transaction, then mark the generation `ready` and prune older generations.

State lives in the scratch directory and in the `building` generation row, so
rerunning the command continues from the last completed range or partition.
`--dry-run` reads ranges spread across the heap (64, or `--limit-ranges`),
reports rows per second, bytes read and the projected total, and writes
nothing. Without `--dry-run`, `--limit-ranges` bounds one invocation of a
resumable build. The [operator section](../GALAXY-SYNC.md#build-galaxy-explorer-tiles)
documents the command, recovery and measured estimates. The command checks free space on
the database volume before each write batch, like the backfill worker. It
takes no record write lock and no maintenance lease, since it reads the galaxy
and writes only its own tables and the coverage snapshot.

A block-range walk is sequential, which is the only access pattern slow
storage serves well, and it avoids one long snapshot that would hold back
vacuum during an import. Its cost is that a row updated during the walk can
move to a block already passed and be missed, or be read twice. Duplicates are
removed in the build phase. A missed row is a system observed during the scan,
which the delta overlay covers. Until that slice exists the manifest's
`started_at` is the honest bound on freshness.

### Size and cost

| Item | 47M systems | 150M systems | Basis |
| --- | --- | --- | --- |
| Leaf payloads | about 0.86 GB | about 2.7 GB | 18.3 B per system after gzip in a 16M-system synthetic build with random addresses |
| Aggregate payloads | up to about 0.3 GB | up to about 1 GB | 6.4 B per system in the same build; denser stores need fewer bytes per system |
| Tile rows | about 26,000 | about 85,000 | the synthetic build averaged 2,400 systems per leaf and 0.33 aggregates per leaf |
| Previous and building generations | twice the payload | twice the payload | the previous generation is kept; older ones are pruned after publish |
| Scratch on the build host | about 1.1 GB | about 3.5 GB | 23 B per system |
| Scan I/O | about 3.5 GB | about 11 GB | About 75 bytes of heap per row of `galaxy.system`. At 70 MB/s, 1–3 minutes uncontended |
| Write I/O | payload bytes plus about the same in WAL | same | |

Real leaf compression, aggregate sparsity and heap size are unknown until a
sample run on the target store. The builder prints them.

Serving a cold tile costs about three random reads: the heap tuple, the TOAST
index and the payload's chunks, which are written together. At about 8 ms per
random read, a cold view of 128 tiles takes roughly 1–3 seconds through the
dashboard's two pooled connections. The browser cache serves repeat views. Building on a
populated store is an operator step with its own approval.

### Delta overlay

Proposed for a later slice, in a migration of its own.

`edda_galaxy.explorer_delta` holds one row per system written since the
current generation's scan started: address (primary key), `x`, `y`, `z`,
`seen_at`, flags, and a level-13 tile key with a B-tree. The galaxy `apply`
path upserts a row when a live system entity's newest stamp advances, in the
same transaction, for EDDN sources only. Dump imports are bulk and are followed
by a rebuild instead. Publishing a generation deletes delta rows older than its
scan start.

A feed returns the delta rows for a tile range with a row limit. The client
moves those systems' seen days forward and adds new systems as extra points.
At about 70 B per row with its indexes, a million changed systems is roughly
120 MB between builds.

### Migrations

[0085](../../migrations/0085_galaxy_operations.sql) creates the tile tables. The
delta and settled-system tables take the next free number under `migrations/`
when their pull request opens, and install with `eddington galaxy migrate`.

## API surface

Native Bun feeds, authorized like the existing `/v1/dashboard/galaxy/*` feeds
(reader token, or the trusted-device session).

| Route | Response | Bounds |
| --- | --- | --- |
| `GET /v1/dashboard/galaxy/explorer` | JSON: `status` (`available`, `not_built`, `migration_required`, `not_configured`, `unavailable`), and for `available` the generation as a decimal string, `format`, `started_at`, `completed_at` and the manifest | One indexed read of the newest compatible, unwithdrawn `ready` generation; 750 ms statement timeout; 2 s response deadline; result cached in the server for 5 s; `Cache-Control: no-store` |
| `GET /v1/dashboard/galaxy/explorer/tiles/{generation}/{level}/{x}/{z}` | The stored gzip payload, `Content-Type: application/octet-stream`, `Content-Encoding: gzip` | Level 0–13 and indices within the level, else 400. One primary-key read under a 750 ms timeout and a 2 s response deadline. 404 when the tile is absent or its generation is absent or not `ready`. At most 16 reads outstanding; beyond that, and on a timeout, 503 with `Retry-After: 1`. |

The manifest endpoint defaults to format 1. The readers request
`?formats=1,2,3`. Accept any set of these once, in any order, and cache by format set.
Choose the highest numeric generation in that set with status `ready` and
without JSONB `{"withdrawn":true}` in its manifest. Return `not_built` if
none qualifies. Withdrawal takes effect on the next uncached manifest read
(the server caches for 5 s and the viewer polls every 30 s). Keep serving
tile GET and HEAD for withdrawn ready generations so existing tabs can
finish their reads.

A tile never changes within its generation, so tile responses carry
`Cache-Control: private, max-age=31536000, immutable`. 404 and error responses
stay `no-store`. `HEAD` is answered without reading the payload.

Existing routes the explorer reuses unchanged: `GET /v1/galaxy/systems?q=` for
fly-to and `GET /v1/galaxy/system/{address}` for the inspector, both with
their 750 ms timeout.

Later slices: `GET /v1/dashboard/galaxy/explorer/delta` (tile range, at most
4,096 rows) and `POST /v1/galaxy/stale-systems` in the Rust API (center or
route, threshold, radius ≤ 100,000 ly, limit ≤ 200, 4 KiB body, the galaxy
pool's existing timeouts, `no-store`).

Over a Tailscale link, a cold galaxy view is about ten aggregate tiles, a few
hundred kilobytes after gzip. The root tile alone gives a first image.
Everything after the first visit to a region is served from the browser cache.

## Phased plan

Each slice is one proposed issue. Titles name one change; criteria state what
to observe and how.

### 1. Open a full-screen explorer on the coverage snapshot

**Problem or change.** The galaxy map is a fixed-size 2D figure inside a
dashboard page, with no 3D view and no shareable view state.

**Approach.** Add the `/explorer` route with the orbit camera, the 2D/3D
toggle, the CPU splat renderer, keyboard, pointer and touch input, URL state
and full-screen mode. Feed it from the store snapshot's galaxy grid as one
flat aggregate layer. Needs no new storage or server change beyond the route.
About a day.

**Acceptance criteria.**

- `/explorer` renders the snapshot grid and fills the viewport; `F` and the
  toolbar button enter and leave full screen. Verified by component tests
  with a fixture feed.
- Toggling 2D/3D keeps the target under the screen center. Verified by a unit
  test on the camera.
- Loading a URL with `m`, `t`, `d`, `yaw` and `pitch` restores that view, and
  moving the camera rewrites the URL. Verified by a router test.
- The renderer's output for a fixed point set and camera matches expected
  pixels. Verified by a unit test with no browser.
- An operator check on a real snapshot confirms the image is legible.

### 2. Store a quadtree of explorer tiles

**Problem or change.** Individual systems cost one random read each, so no
view can show more than a few dozen.

**Approach.** The migration, the tile codec in `edd-galaxy`, and the
`explorer-tiles` command in `eddington galaxy` as specified above.

**Acceptance criteria.**

- Encoding then decoding a leaf and an aggregate returns the same records,
  and the encoder's bytes match checked-in golden files. Random tiles round-trip,
  and the decoder rejects every case in the shared rejection list. Unit tests.
- On an isolated PostgreSQL fixture, a build produces tiles whose leaf
  records equal the fixture's live systems, whose aggregate cells sum to
  their children, and whose age buckets match the fixture's stamps, including
  the sentinel and a future-dated stamp. Integration test.
- Interrupting a build after the scan phase and rerunning completes the same
  generation without duplicate tiles. Integration test.
- `--dry-run` reports rate and projected size and writes no tiles.
- A second build publishes a new generation and prunes the oldest.
- Building on a populated store is a separate operator step.

### 3. Serve explorer tiles from the Bun dashboard

**Problem or change.** The browser cannot reach the tile tables.

**Approach.** The two native feeds in the API section.

**Acceptance criteria.**

- The manifest feed reports `not_configured`, `migration_required`,
  `not_built` and `available` for the matching database states. Tests with an
  isolated PostgreSQL fixture.
- A tile request returns the stored bytes unchanged with the gzip encoding
  and immutable cache headers; out-of-range coordinates return 400 and an
  absent tile 404, both `no-store`. Server tests.
- Requests without the dashboard credential return 401.

### 4. Draw explorer tiles with level of detail

**Problem or change.** The explorer shows one coarse layer and no systems.

**Approach.** The tile decoder, the selection walk with its budgets, the
request queue and cache, leaf points with exact height, picking, the
inspector and fly-to.

**Acceptance criteria.**

- The decoder reads the golden files from slice 2. Unit test.
- For a synthetic pyramid, the selection never exceeds the tile or point
  budget at any camera, and descends to leaves when zoomed in. Unit tests
  over a sweep of cameras.
- Clicking a drawn system selects it and opens the inspector; choosing a
  search result flies to it. Component tests.
- With no generation, the explorer shows the snapshot fallback and a notice.
- An operator check on a built store confirms individual systems appear in
  2D and 3D.

### 5. Find systems not seen in N months

**Problem or change.** Stale systems are visible only as cell counts at five
fixed ages, with no list and no search.

**Approach.** The threshold control, the heat and age layers, the stale list
and the best-first search in the browser.

**Acceptance criteria.**

- For a synthetic pyramid, the search returns exactly the stale systems
  nearest the center, in distance order, and reports a covered radius when
  its tile budget stops it. Unit tests.
- A cell's stale count at each threshold equals the count of leaf systems
  below it that are older than the same edge. Unit test.
- Moving the threshold recolors without a network request. Component test.
- The `age` parameter restores the threshold from the URL.

### 6. Overlay systems observed since the tile build

Migration, forward hook in `apply`, delta feed and client merge, as in
[Delta overlay](#delta-overlay). Criteria: a system written after the scan
start appears with its new seen day without a rebuild (integration test);
publishing a generation removes the delta rows it covers; the hook's cost
appears as its own write-timing phase.

### 7. Summarize settled systems for filters

The `settled_system` table, its forward writes and backfill extractor, and
population, economy and station filters on the stale list. Criteria: the
extractor reproduces a fixture's populated and station-bearing systems with
the three population states kept apart; a filtered search reads only the
summary table. The backfill on a populated store is an operator step.

### 8. Search stale systems along a route

`POST /v1/galaxy/stale-systems` in the Rust API with a center or a waypoint
list, and an MCP tool that forwards to it. Criteria: route and center results
match the browser search on the same fixture tiles; request bounds are
enforced with HTTP 400.

### 9. Add a WebGL2 renderer

Implemented for all color modes with CPU fallback. Use the same recorded
camera track to check image stability and frame intervals on target hardware.

## Risks and open questions

Decisions marked **maintainer** need an answer before or during the named
slice.

| Topic | Risk or question | Default in this design |
| --- | --- | --- |
| Storage ceiling (**maintainer**) | Tiles add roughly 1–1.5 GB at 47M systems and 3–4 GB at 150M, doubled while two generations coexist. | Proceed; the builder checks free space and reports actual bytes. |
| Build on the live store (**maintainer**) | The scan reads the whole entity heap and competes with a running import for sequential I/O. | Run a `--limit-ranges` sample first, then the full build with a delay between ranges. |
| Meaning of "seen" (**maintainer**) | Market-only updates do not advance the system's stamps. A busy trade system could look stale if no journal event arrives. | Keep the entity's newest stamp. Counting station clocks waits for the settled-system table. |
| Rebuild cadence (**maintainer**) | Without the delta overlay, staleness is as of the last build. | Rebuild on demand, and after bulk imports. Scheduling it in the maintenance service is a follow-up. |
| Names in tiles (**maintainer**) | Hover cannot show names without a read per system. A gzip name column per leaf would add roughly 1 GB at 150M systems. | Leave names out; name the selected system only. |
| Population completeness | Entity population is EDDN-only, so the `populated` counts undercount until slice 7. | Label the counts as observed, not complete. |
| Missed rows in the block walk | A row updated during the scan can be missed until the next build or the delta overlay. | Accept and state `started_at`; do not claim completeness. |
| Leaf columns in tall, dense regions | A 16 ly column near the core could exceed the point budget on its own. | The 262,144 cap and `truncated` flag bound it; measure on the real store. |
| Headless verification | Tests cannot confirm the image looks right, or how it performs in a real browser. | Pixel tests cover the math; each rendering slice lists an operator check. |
| Lattice alignment | The game's own sectors are 1,280 ly cubes on a different origin. Aligning tiles to them would let tiles carry sector names. | Not aligned; revisit only if sector labels are wanted. |
