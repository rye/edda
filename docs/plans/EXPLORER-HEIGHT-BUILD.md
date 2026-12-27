# Build and publish height-aware Explorer generations

The [builder](../../edd-galaxy-sync/src/explorer_tiles.rs) defaults to format 1
and publishes it automatically, unless a higher format is active: then it refuses, and `--allow-lower-format`
overrides that. Format 2 is opt-in. It measures the
[height bands](../design/GALAXY-EXPLORER.md#tile-format-2) from a new scan of
`galaxy.system`. Format 3 is opt-in too, and adds the
[systems without a scan](../design/GALAXY-EXPLORER.md#tile-format-3). It is built, verified, published and rolled back like
format 2, with `--format 3` in each command below. [What differs](#format-3) is at the end. Format 1 moments cannot recover those counts. Both formats
use the [existing tables](../../migrations/0085_galaxy_operations.sql).

A live scan, publication with pruning, or rollback requires a separate operator
decision. Record the database, sync root, scratch directory, generation IDs,
measured budget, commands and recovery plan. The examples assume an installed
schema and a configured writer connection in the environment. Use the same
sync root throughout for the Spansh coverage included in the snapshot.

An administrator can do all of this for format 3 on the page
[Map tiles](../../apps/edd-ui/README.md#map-tiles). The steps below are for the command line.

## Budget and stage

Set `EDDINGTON` to the `eddington` binary, `ROOT` to the sync root, `SCRATCH` to a dedicated
directory, `DATABASE_VOLUME` to the local PostgreSQL mount and `RESERVE` to
the minimum free bytes per volume (default 10 GiB). Check free space and RAM
before approving the build. Keep a ready format 1 generation and its matching
store snapshot as the initial rollback target.

```sh
"$EDDINGTON" galaxy --root "$ROOT" --disk-reserve-bytes "$RESERVE" \
	explorer-tiles build --format 2 --dry-run --range-blocks 128 --limit-ranges 16
```

The dry run holds its sample in memory and writes nothing. The projections
scale by the fraction of heap blocks read. Sparse samples can misrepresent
both tree depth and compression. Repeat with a larger sample when uncertain.

- `projected_payload_bytes` combines gzip leaf and aggregate bytes.
  `projected_scratch_bytes` includes overlapping 23-byte scan and spatial
  records, temporary sorting space, summaries and a 16 MiB checkpoint allowance.
  Each occupied level-5 cell costs 144 bytes in format 1, 240 in format 2 or 336 in format 3,
  plus a header per partition. The projection caps occupancy at 4,194,304 cells.
- `projected_peak_memory_bytes` estimates the largest of scan buffers, an
  address bucket and a recursive partition build including buffered tiles,
  plus 64 MiB overhead. It estimates the streaming build. The dry run itself
  can use more RAM when sampling many ranges.
- `projected_database_growth_bytes` allows 25% over gzip bytes, 512 bytes
  per row and 4 MiB for coverage. `projected_overlap_bytes` adds the current
  tile relation including TOAST, indexes and reusable space. Budget for all
  existing generations before any pruning. `projected_wal_bytes` assumes
  twice the estimated growth. Account separately for replication slots,
  archiving, full-page writes, concurrent jobs and any separate WAL volume.
- Compare `scratch_free_bytes_needed` and `database_free_bytes_needed` to
  each mount, or `shared_free_bytes_needed` when both share one filesystem.
  Each includes the reserve once. These are estimates. The runtime checks
  free space again before scratch and tile writes. A resource stop leaves the
  last checkpoint resumable.

```sh
"$EDDINGTON" galaxy --root "$ROOT" --database-volume "$DATABASE_VOLUME" --disk-reserve-bytes "$RESERVE" \
	explorer-tiles build --format 2 --scratch "$SCRATCH" \
	--range-blocks 128 --limit-ranges 16 --delay-ms 50 --statement-timeout-seconds 10
"$EDDINGTON" galaxy --root "$ROOT" explorer-tiles status --scratch "$SCRATCH"
```

Repeat to resume. A build that got a smaller range from a slow disk keeps it, also when resumed. The range limit bounds scan reads only. Reaching the end
continues through tile writes, then stops at `phase=publish`, `complete=false`.
The database row stays `building`, and the build prints the command that publishes it.
In format 3 the report has `unscanned_check`, `unscanned` and `unscanned_percent`. `unscanned_warning` is set if
no system or every system is without a scan: then something is missing in the store, so do not publish. SIGINT or SIGTERM requests a checkpoint.
On resume use the same format, leaf cap and scratch. Checkpoint version 3
binds the codec and exact edges to the generation, start time and UTC day.
An unfinished older checkpoint requires an explicit `--restart` after review.
That discards unfinished generations and this scratch. It cannot recover lost
data or roll back a publication.

The scan groups placed rows into 256 address buckets. Each bucket keeps the
last read per address before distributing rows to level-6 spatial partitions,
including addresses that moved across boundaries. A moving heap can still
miss updates. Treat the scan start as a freshness bound. The summarize phase
sorts each partition and saves full-precision statistics plus all 24 counts
for format 2 and later. Every summary has a version, format, partition and applicable
edges, with a digest in the checkpoint. Subtrees and upper tiles count all
deduplicated systems before limiting maximum-depth leaves to 262,144 records.

## Verify and publish

Use the candidate ID from status as the psql variable `candidate`. Check that
the root, leaf total, tile count and payload sum agree with the checkpoint.
The leaf total includes systems omitted from truncated records.

```sql
SELECT g.generation, g.format, g.status, g.manifest->'codec' AS staged_codec,
	count(*) AS tiles, sum(octet_length(t.payload)) AS payload_bytes,
	max(t.systems) FILTER (WHERE t.level = 0) AS root_systems,
	sum(t.systems) FILTER (WHERE t.kind = 2) AS leaf_systems,
	max(octet_length(t.payload)) <= 6094880 AS payloads_bounded
FROM edda_galaxy.explorer_generation g
JOIN edda_galaxy.explorer_tile t USING (generation)
WHERE g.generation = :'candidate'::bigint
GROUP BY g.generation;
```

Before releasing, verify the [compatible reader](EXPLORER-HEIGHT-VIEW.md)
is deployed everywhere. Requests without preferences must select format 1.
A reader supporting both formats selects the newest compatible ready generation.
**Every manifest query must exclude** `manifest @> '{"withdrawn":true}'`.
Tile GET and HEAD check readiness only, including withdrawn generations.
Check both formats and a previously loaded tile URL. Set `CANDIDATE` to the
reviewed ID. The confirmation flag attests to these operator checks.

```sh
"$EDDINGTON" galaxy --root "$ROOT" --database-volume "$DATABASE_VOLUME" --disk-reserve-bytes "$RESERVE" \
	explorer-tiles build --format 2 --scratch "$SCRATCH" \
	--publish-generation "$CANDIDATE" --confirm-compatible-reader
```

The builder streams stored tiles through the bounded decoder, checks headers,
counts, payload sizes and SHA-256 digests, and builds coverage from the same
summaries. The ready manifest and snapshot commit together. A failed check or
transaction leaves the previous pair visible. After a disconnect inspect
status first. If already committed, resuming the checkpoint finishes pruning
without inserting another snapshot.

Check the following before and after release or rollback. The first row must
match the active generation. For a rollback, both rows must match, and the
either can have any format. A legacy reader may still select a retained format 1
manifest while the global store snapshot follows the newest active generation.

```sql
WITH active AS (
	SELECT generation, format, started_at, manifest,
		row_number() OVER (ORDER BY generation DESC) AS n
	FROM edda_galaxy.explorer_generation
	WHERE status = 'ready' AND NOT (manifest @> '{"withdrawn":true}')
	ORDER BY generation DESC LIMIT 2
), snapshots AS (
	SELECT observed_at, complete, data,
		row_number() OVER (ORDER BY observed_at DESC, id DESC) AS n
	FROM edda_galaxy.coverage_snapshot WHERE kind = 'store'
	ORDER BY observed_at DESC, id DESC LIMIT 2
)
SELECT generation, format, manifest->'height_edges_ly' AS edges,
	complete AND observed_at = started_at
		AND data->>'systems' = manifest->>'systems'
		AND data->'age_edges' = manifest->'age_edges' AS matched
FROM active LEFT JOIN snapshots USING (n) ORDER BY n;
```

## Roll back one publication

Set `CURRENT` and `PREVIOUS` to those exact IDs. The command takes the builder
and store snapshot locks, uses a five-second statement timeout and refuses an
unfinished build, stale pair or snapshot mismatch.

```sh
"$EDDINGTON" galaxy --root "$ROOT" explorer-tiles rollback --from "$CURRENT" --to "$PREVIOUS"
```

One transaction marks the current manifest `withdrawn=true` and removes its
store snapshot. The predecessor and its original snapshot become current.
Both generations stay ready. No tile is rewritten or removed. Allow five
seconds for the manifest cache and the client's next refresh, then recheck the
pair and both root URLs. Later builds allocate IDs above withdrawn generations.
After publication pruning retains the newest two active generations per format
and the newest withdrawn generation, deleting obsolete tiles in batches of
2,000. [`remove-old`](../GALAXY-SYNC.md#remove-old-generations) removes those of a format that is no longer built. Store snapshots retain their separate three-entry history. Rollback
requires the immediate predecessor and its snapshot to still be present.

## Format 3

Whether a system has a scan is decided while the heap is read. `--unscanned-check` chooses how:

- `bodies` (default) looks for a star or planet in `galaxy.body`, by primary key, and only for systems without a reported total or a population.
- `totals` skips that. It costs nothing more than format 2, and also counts systems whose bodies were scanned
  before anybody reported a total.

Resume with the same choice. The manifest keeps it as `unscanned_check`.

The lookups are what the build takes longer for. With 1 million made-up systems of which 45% had no total,
everything in memory, a scan took about 0.1 s with `totals` and 1 s with `bodies`: about 2 µs for each lookup. Neighbors
in the heap rarely are neighbors in the index, so on a large store most lookups read from the disk:

| Lookups | In memory | One read each, at 0.1 ms | One read each, at 0.3–0.8 ms |
| ---: | ---: | ---: | ---: |
| 90 million | 3 min | 2.5 h | 8–20 h |

These are estimates. They are reading time only: by default the build also rests for half of it, which adds half to them.
`projected_scan_seconds` of the dry run includes the rests. Run the dry run with each choice on the target before the
build. With `bodies`, a range has 128 blocks, so that one statement has at most about 10,000 lookups. `--rest-percent`
and `--delay-ms` leave room for searches and live capture, and SIGINT stops at a checkpoint.

A format 3 generation is about 2–4% larger than one of format 2, or 0.5–1.1 bytes for each system.

Update the readers first. A reader from before format 3 asks for formats 1 and 2 only and keeps its generation. A new reader with
an old generation shows the systems from plotted routes and says that the map was not updated yet. Publishing the
first format 3 generation keeps the newest two of the other formats. Later builds have to name `--format 3` again.
Without it they are refused, because the map would lose the counts.

## Portable checks

The [builder tests](../../edd-galaxy-sync/src/explorer_tiles_tests.rs)
compare every aggregate level to direct bins, check shared fixtures and compare
the full synthetic compressed output with its projection.

```sh
cargo test -p edd-galaxy-sync --lib explorer_ -- --nocapture
```

With explicit permission to start an isolated PostgreSQL server, exercise
phase boundaries, bad checkpoints, publication failure, rollback and retention.

```sh
cargo test -p edd-galaxy-sync --lib explorer_tiles::tests::explorer_height_resume_publish_and_rollback -- --exact --ignored --nocapture
```
