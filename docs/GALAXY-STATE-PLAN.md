# Retained galaxy state and asynchronous updates

The approved goal is a single PostgreSQL database that retains a geographic
carve-out of the known public galaxy and supports agent questions such as “where can I buy this commodity
nearest my confirmed position?”. A full Spansh baseline, overlapping rolling
Spansh snapshots, archived EDDN observations and live EDDN observations feed the
same deterministic reconciliation policy. The local authenticated API and MCP
bridge query committed state without contacting upstream services.

## Ownership

`edda-galaxy` owns the additive `edda_galaxy` schema and public observation
reconciliation. Baseline JSON is retained in bounded compressed chunks with a
narrow system-to-chunk index. The asynchronous EDDN overlay and the narrow
system/station/market query projection are independent of regional-cache eviction.
Baseline bodies are not expanded into one wide JSON/provenance row per body. Existing `edda_catalog` identities, material search and regional
coverage contracts continue to operate as before; existing regional coverage
must not be promoted to full-galaxy coverage by the new store. The separate
`edda-galaxy-sync` application owns upstream acquisition, immutable artifacts,
durable live capture and asynchronous projection. It has no commander-write
credentials. The API and MCP have only public-read access to this schema.

This changes the earlier regional-only retention goal for this new public
store. It does not silently raise BroadScan's bounds or change its frozen
admission contract. Historical migrations remain immutable.

## Data semantics

The baseline retains selected whole system JSON, including body and station
trees. A fixed geographic filter runs before retained chunk creation. Bound
chunk sizes make decompression and replacement practical; no monolithic
galaxy-sized TOAST datum is created. The baseline is a view of reported
knowledge, not a survey of every procedural
system. A recently generated artifact can contain old observations. Individual
source observation times govern reconciliation, never import order alone.
Missing fields in a partial message do not erase known values. Rolling-window
omissions do not prove deletion. Live, Legacy and test observations must not
merge into one universe. Stable IDs take precedence over names; unresolved names
cannot establish arbitrary system identity.

New observations may introduce previously unknown systems, bodies and stations.
Market reports use `marketId`; mobile carrier identity must survive relocation.
Availability results carry observation time, stock, prices and provenance. A
market's current location must be consistent with the location of its reported
inventory. Unknown availability is not zero stock, and old observations remain
explicitly old.

## Bootstrap and maintenance

1. Begin durable EDDN capture before acquiring bulk data.
2. Freeze the operator-selected ±500 Ly box, then preflight compressed source,
   estimated database/index/WAL expansion, staging
   and free margin on every affected filesystem.
3. Download and stream the full baseline under immutable artifact identity.
4. Replay an explicit finite archive range that overlaps the baseline and live
   capture. Archive files are acquired once, with retries resuming/reusing them.
5. Project captured observations asynchronously and reconcile with periodic
   overlapping Spansh update windows. An outage longer than a window requires a
   wider window or explicit baseline repair, not an invented complete watermark.
6. Compact superseded evidence only after newer state is committed and retained.
   Preserve each winning fact and its minimal source/time provenance. Purges are
   bounded, dry-run capable and separately report unknown coverage or failures.

Queue capacity limits must be visible. EDDN has no replay cursor and applying
backpressure locally cannot guarantee upstream delivery. Record disconnect and
pressure intervals as possible gaps. Capture and projector progress, archive
completion and baseline verified EOF are distinct operational facts.

## Acceptance

Tests must exercise duplicate, reversed and delayed observations; Live/Legacy
separation; unsigned identifiers; missing fields; market relocation; interrupted
capture and import; replay after a crash; and purging without changing current
answers. Disposable PostgreSQL tests prove the query with public reader
credentials, nearest-distance ordering and stale/unknown result handling. A
small sample establishes throughput and storage measurements, not full-scale
acceptance. A production baseline is complete only after verified EOF and all
required records are committed. Backup/restore must preserve the current state
and its provenance independently of local source artifact availability.

## Back up and restore

[`scripts/galaxy-backup.py`](../scripts/galaxy-backup.py) writes a local bundle of
`edda_galaxy` and, if the database has it, the [typed `galaxy`
schema](design/GALAXY-STORAGE.md). One `pg_dump` reads both, so they are from the
same moment. It needs `pg_dump` and `pg_restore` in `PATH` and takes the
connection from the `PG*` variables:

```sh
python3 scripts/galaxy-backup.py backup --database DATABASE --bundle DIRECTORY \
	--max-bytes 1099511627776 --timeout-seconds 86400
python3 scripts/galaxy-backup.py restore --database EMPTY_DATABASE --bundle DIRECTORY \
	--max-bytes 1099511627776 --timeout-seconds 86400
```

- The limits default to 2 GiB and an hour, which is too little for a whole
  galaxy. A backup starts only if the volume of the bundle has `--max-bytes` free.
- The manifest lists the schemas in the bundle, and so does the output. Check that
  `galaxy` is there before relying on the bundle to undo a change to the typed
  tables.
- A backup can run next to imports and merges. It is one long transaction, though:
  until it ends, vacuum can't remove rows that were replaced meanwhile, and
  migrations that change a table wait.
- The manifest also lists the tables, and says which database the bundle is of and
  how many rows of each table had been written when it began. `drop-retained`
  [asks for this](../ops/galaxy-import/README.md#drop-the-retained-tables).
- A restore checks size and checksum, runs in one transaction, and refuses a
  database that has either schema. Bundles with only `edda_galaxy` still restore.
- It doesn't matter whether the tables that the typed schema replaces are there.
  A bundle has what the database had.

A bundle has no grants, statistics, source artifacts or capture queue; keep the
artifacts and the queue separately. After a restore, run `VACUUM (ANALYZE)` and
grant the readers again ([typed tables](GALAXY-SEARCH.md#a-login-of-its-own),
[dashboard](../apps/edda-ui/README.md)). The backup of the whole runtime
([BACKUP-RESTORE.md](BACKUP-RESTORE.md)) refuses a database with either galaxy
schema, so it is not a backup of the galaxy.

## Initial local measurements (31 October 2026)

The full upstream artifact's HEAD reported 118,495,356,573 compressed bytes,
ETag `"6ae43bbc-1b96dfa69d"`, last modified 30 October at 06:39:56 UTC. A pinned
16 MiB prefix yielded 18,604 complete systems and 102,533 bodies, plus 206 station
records across top-level and nested lists. This is a prefix sample, not a valid
completed upstream gzip or full baseline.

A disposable PostgreSQL import of the first 1,000 systems (3,975 bodies) used
9,175,040 schema bytes from 3,317,625 JSON bytes in 2.08 seconds. Another 1,000
systems selected deterministically across the prefix (5,573 bodies) used
12,263,424 schema bytes from 4,752,453 JSON bytes in 3.09 seconds. These include
indexes and retained provenance, not the whole cluster's fixed overhead. Neither
sample establishes global distribution or production throughput. Applying their
ratios to the observed prefix compression ratio suggests roughly 1.7–1.8 TB of
schema storage before source retention, WAL, updates and free margin. The host
had approximately 381 GiB free. These are measurements of the initial, verbose provenance design, not a reliable
global size forecast. The user narrowed retention to a box extending 500 Ly on
each axis from a frozen confirmed position and requested compact provenance.
The entire compressed baseline can be acquired locally and streamed through the
filter; only selected complete systems are retained in PostgreSQL. The definitive
regional size must be measured after that filtered scan, not extrapolated from
this prefix. Do not exhaust the filesystem based on compressed source size alone.

After replacing repeated per-field stamps with a per-entity revision dictionary
and exception map, the same spread sample used 9,109,504 schema bytes (down from
12,263,424; 25.7% smaller). Stored provenance fell from 3,739,186 to 1,078,288
bytes (71.2% smaller). Its 4,752,453 source JSON bytes are uncompressed text;
PostgreSQL JSONB, tuples, evidence, indexes and page allocation remain additional
costs. These measurements justify fixing the initial overhead, not claiming that
PostgreSQL will match raw JSON size or that prefix ratios predict the galaxy.

## Compressed baseline budget

The user additionally requires total source, retained baseline, query indexes,
EDDN overlay, capture and staging storage to remain within twice the pinned
compressed full-dump bytes. The initial artifact therefore anchors a 236,990,713,146-byte
budget. Reserve and monitor this budget independently of ordinary filesystem
free-space checks. Adoption by hard link must count the underlying inode once,
not charge twice for two names. The final storage report must separate compressed
artifact bytes, selected raw JSON bytes, baseline compressed payload, heap/TOAST,
indexes and live overlay. Measurements of the superseded per-body projection
above explain the rejected design; they are not the selected storage model.

## Compressed retention refinement

The current baseline design retains complete system JSON in compressed batches,
including bodies, rather than expanding baseline bodies into entity rows. A
small system/station projection supports queries; EDDN overlays remain separate.
The sync importer targets 512 KiB input batches (1 MiB/64-system cap), committing
before any checkpoint covering their selected records, including skipped
outside-box ordinals. See `GALAXY-SYNC.md` for restart and exceptional-record
bounds.

The accepted storage ceiling is twice the pinned compressed **full** source:
236,990,713,146 bytes for the observed pin. Persistent artifacts, partials,
heap/TOAST/index allocation, queue, overlay, staging and operational margin all
consume this ceiling. The sync worker/import admission guard samples every 30
seconds; `storage-report` exposes detailed relation and allocated filesystem
accounting. Extra filesystem sources/WAL need explicit configured paths. An explicit stable partial-source path reserves remaining pinned download bytes
even while no worker/import runs; hardlink adoption counts its inode once. Capture
with a configured budget and database URL performs background admission checks
and stops its own reader on refusal. Independent downloaders must enforce the
pinned maximum length. The default operational margin is 20 GiB. Margin covers concurrent/in-flight growth; this periodic
check is not an absolute storage quota. Full EOF measurement remains necessary
before declaring that the scoped baseline fits. No production migration or
baseline ingestion is authorized by the isolated integration proof.
