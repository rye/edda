# Public ingestion and durable work boundary

Status: local bounded extraction and an `edd-ingestion` prepared-source queue
are implemented. Verified immutable references, source waits, coalescing, fenced
leases, bounded retries and atomic scoped catalog merges/checkpoints have
disposable-database recovery tests. Closed restricted-importer merge and bounded
resource/acquisition admission also have isolated acceptance. A separate bounded
Spansh BroadScan now composes frozen cache admission, authenticated byte-block
streaming, permanent system identities, immediate partial detail merges and
durable zero-replay checkpoints. Its five disposable process/SQL tests pass;
finite reservations, backup refusal for nonempty scan history and other limits
remain explicit. Full-scale/long-running acquisition, aggregate resource
measurements and complete restore acceptance remain unfinished. See
[BroadScan](../../docs/BROAD-SCAN.md),
[durable ingestion](../../docs/DURABLE-INGESTION.md) and
[extraction behavior](../../docs/REGIONAL-EXTRACTOR.md).

## Ownership

Own artifact acquisition/manifests, source snapshots, import-run history, bounded staging, import-work queue and worker leases. Compose source adapters, frozen cache admission plans and catalog mutation ports. Do not own private journal ingestion, scoring policy or interactive search. Run as a separate process with catalog-write credentials and independent CPU/memory/I/O limits.

The SQL-free `edd-prepared-source` crate owns shared normalized manifest/JSONL
IO, checksums, finite inspection and revision compatibility; provider parsing
remains in `edd-sources`. Ingestion reexports `PreparedSource` and retains SQL
registration, resource admission and source availability. Catalog readers share
the byte format while independently enforcing identity, tier and public privacy
rules. This split changes no source identity, format or normalizer revision.

Artifact manifests record provider, URL/file identity, schema revision, content digest, retrieved time, declared observation window, bytes, and capabilities. An artifact is immutable once identified; a changed digest creates a new identity. A completed download is distinct from a completed parse, committed merge and published geographic coverage.

## Work contract

A logical request is `(system_id or bounded scope, detail_tier)`. Deduplicate/coalesce equivalent active requests. Keep requested priority and reasons, policy version, required freshness, chosen source identity, retry deadline and attempt generation. A broad scope must have explicit system/byte/work limits; it is not an unconstrained query-shaped job.

Proposed lifecycle: `queued -> leased -> complete`; `queued -> waiting_for_source`; `leased -> retry_wait -> queued`; exhausted/permanent errors become `failed`. New demands may reopen completed work if required freshness/hydration generation changed. Leases require an accessible source reference. A metadata-only job for discarded gzip records stays `waiting_for_source` until an operator-scheduled scan or accessible source satisfies it.

Use atomic claim with database locking and finite lease duration. Each claim receives a fencing generation; commits verify it so a worker with an expired lease cannot overwrite a newer execution. Retries are bounded, use backoff, and expose last error. Artifact/run identity plus observation keys make replay idempotent.

Restricted worker claims pause with a bounded resource reason when admission is
unavailable, retaining the normal finite idle/time budgets. Expired-lease fencing
remains possible; a resource pause acquires no new lease or attempt. The SQL
trigger remains the final admission gate. Fresh observed capacity can resume the
same worker; unrelated SQL failures still propagate. See [pressure recovery](../../docs/RESOURCE-ADMISSION.md).

## Streaming and transaction boundaries

1. Select immutable artifact and freeze admission regions, policy version and resource budgets for a scan.
2. Stream/decompress sequentially with bounded buffers. Import valid permanent identities/coordinates independently of detail admission.
3. Admit near/pinned/requested details to bounded staging or immediate bounded merge. Queue priority orders accessible staged work; it cannot reorder gzip traversal.
4. Merge via catalog-owned transactions, then checkpoint committed counts and provenance. Checkpoints are progress facts, not arbitrary gzip resume offsets.
5. Verify EOF/integrity and all required selected merges before publishing complete coverage. Preserve partial progress on failure.

On ordinary gzip recovery restart the same immutable artifact from zero and replay safely. Disk spool is optional; stopping admission under pressure produces partial coverage and a visible reason. Never buffer the whole decompressed source. Geographic expansion needs accessible source bytes; moving a commander does not force a synchronous full download.

## Operations and acceptance

Proposed CLI: `edd-importer import --source <provider> --input <artifact>`, `verify`, and `work`. Operator-controlled regional selection/backfill is separate from automatic demand admission. Report throughput, selected/discarded records, quarantine counts, source wait, staging usage, merge/WAL cost and completion scope.

Verify crashes before/after merge, duplicate jobs, lost leases, source replacement, failure before EOF, bounded disk/memory, random geographic ordering and absence from rolling updates. Rolling-window omissions never delete catalog entities. Snapshot retention must preserve any source still referenced by runnable jobs or mark those jobs waiting before removal.

## Indexed compressed-source proposal

Under discussion, not yet a selected implementation: retain an immutable upstream gzip plus two disk-backed sidecars built during an operator-scheduled preparation pass. A spatial lookup maps coordinates/system IDs to exact uncompressed JSON record ranges; a gzip restart index maps those ranges to compressed offsets and the decompressor state needed to resume. Raw compressed offsets alone are insufficient. Bind both sidecars to artifact digest and format version, and track verified completion before permitting indexed reads.

Hydration selects records spatially, groups nearby byte ranges, restores the nearest earlier restart state, decompresses forward under byte/CPU limits and parses the known record boundaries. Assume geographically adjacent systems are not clustered in source order. Deduplicate restart spans and measure read amplification; a small spatial request can touch many or most spans, so indexed gzip alone provides no bounded regional I/O guarantee. Enforce per-job span-count, compressed/decompressed-byte and CPU limits. On budget exhaustion retain partial progress and defer remaining work; never silently turn random reads into a full scan. Bound memory through on-disk lookup and limited workers. Validate cold reads against sequentially parsed fixtures, corrupt/wrong-artifact sidecars and incomplete index builds.

An alternative is to rewrite independently compressed geographic shards; that trades preparation and storage for physical locality. Neither option authorizes search-triggered full scans. Choose after measuring retained source size, sidecar size and random regional hydration cost. zlib's primary [zran example](https://github.com/madler/zlib/blob/develop/examples/zran.c) demonstrates restart indexing with saved decompression dictionaries; the spatial/record index is an additional Eddington responsibility.

The baseline source-order assumption is deliberately unfavorable to locality. Compare indexed original-gzip reads against geographically grouped independently compressed shards using shuffled records. If source-span amplification routinely exceeds laptop I/O budgets, prefer a geographic derived store for automatic hydration rather than increasing the read cap toward a full scan. This remains a design choice to validate, not authorization to implement or retain a second full copy. Preparation should stream and spill to disk under the total-memory envelope; shard/pack count, temporary disk and retained-source costs need explicit budgets.

## Prototype and latency constraints

Start with small representative samples before full-dataset acquisition or preparation. Include geographically shuffled records, dense/sparse regions, body-rich systems and truncated inputs; scale only after measuring database bytes, source/index/temp disk, peak aggregate memory and hydration read amplification. Operator-scheduled preparation can take hours. Background hydration may lag by minutes, and partial query results are acceptable throughout; neither duration is a measured SLA. Extra raw-source and preparation disk beyond the 32–64 GB database budget is available as needed. Measure and report expected peak use and verify free space; retain bounded buffers, staging limits and cleanup policies regardless.
