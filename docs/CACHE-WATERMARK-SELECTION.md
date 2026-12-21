# Bounded watermark candidate selection

`cache watermark-select` explicitly selects eligible detail and saves a guarded
dry-run plan. It does not run periodically, enable eviction, alter cache policy
or delete rows. The existing `watermark-plan` command still accepts explicit
system IDs. Both preserve permanent identities and coordinates.

The selector requires current configured resource evidence and a database target
to the low watermark, plus confirmed, nongapped, nonstale commander interest.
Missing or pending-generation interest, unknown/stale resource evidence and
unavailable protection fail closed with visible status or error. It refreshes
the existing complete guard projection, including pins, the protected sphere
and active leases. Planning also refuses catalog plan-history saturation.

## Limits and ranking

Supply a limits file explicitly; these are example values, not installed policy
or default operational budgets:

```json
{
  "after_system_id": 0,
  "max_examined_systems": 1000,
  "max_selected_systems": 50,
  "max_selected_rows": 10000,
  "max_probe_rows": 40000,
  "max_logical_tuple_bytes": 67108864,
  "minimum_source_age_seconds": 86400
}
```

```sh
eddington catalog --database <dedicated-database> cache watermark-select \
  --tier body-materials --limits-file <private-limits-file>
```

The hard bounds are 1,000 examined systems, 100 selected systems, 250,000 selected
work rows, 1,000,000 cost-probe rows, and 4 GiB of logical tuple cost. Probe-row
budget must cover the selected-row budget. Minimum source age is explicitly
supplied between zero and ten years. Input documents remain capped at 64 KiB and
unknown limit fields are rejected.

Ranking version `source-age-distance-v1` considers a bounded system-ID page,
not the globally oldest or best possible eviction set. It skips guarded systems,
unknown coordinates, unknown/future source times and detail that cannot fit the
cost bounds. Source age uses the latest supplied time among affected body
observations; any unknown time excludes that candidate. Among eligible measured
candidates, older source time ranks first, then greater distance from the frozen
confirmed center, then system ID. This does not turn read time or import time
into source age, or introduce LRU evidence that Eddington does not maintain.

The catalog-owned cost port examines the same affected body, material, parent
and coverage tuples used by existing eviction work accounting. A SQL limit and
explicit one-tuple cursor fetch stop at the global probe-row limit or the first
tuple exceeding the logical-byte limit. The final over-limit tuple is counted
and cannot be selected. There is no unbounded count/sum over candidate detail
before deciding that its cost is too large. Examined-system, probed-row/byte and
selected-row/byte counts are reported separately. These are logical work bounds;
they do not measure every database page/index lookup needed to produce a tuple.

An examined candidate can consume probe budget without being selected. The
returned cursor identifies the examined page; it does not promise that every
candidate in that page was selected. A caller may explicitly revisit a page
with another finite budget. `no_eligible_within_budget`, skipped counters,
`probe_exhausted` and `more_systems` distinguish refusal/exhaustion from a claim
that all catalog detail is protected or globally exhausted.

Logical tuple cost includes rows updated for material eviction, not only rows
deleted. Comparing that cost with the observed target to low water is advisory.
`physical_reclaim_bytes` remains unknown: row removal can make database pages
reusable without shrinking filesystem allocation. A new physical observation is
required before treating space as available or planning again from new evidence.

## Frozen plan and execution

Private metadata freezes the cache policy/revision, minimum interest/revision,
catalog generation, complete guard revision, resource policy/observation/start
timestamps, ranking version, limits and selected cost evidence. It contains no
raw journal payload or resource paths. One metadata row references each saved
catalog plan, so the existing 1,024-plan history cap bounds it; existing explicit
catalog history cleanup removes the corresponding metadata through its foreign
key. Runtime roles cannot read or mutate that private table directly.

Execution remains an explicit saved-plan operation with `allow_eviction` enabled.
For unfinished selector plans it rechecks the frozen policy/interest and exact
fresh resource observation, then delegates to catalog-owned generation,
protection, pin, lease, expiry and row-budget guards. A movement, policy change,
new resource observation, stale evidence or invalidated guard requires replanning.
Planning refreshes protection, so another fresh plan can invalidate an older
plan's guard revision. No private center or arbitrary guard list is accepted
from a selector caller.

A completed plan can return its stored receipt after the original generation
argument is checked, even when a later resource observation exists. The narrow
catalog-owned completion read port grants no deletion capability; an unfinished
plan returns no completed receipt and cannot bypass its frozen checks. The
existing cache policy and pending-generation gates still apply.

Migration 33 creates only these closed ports and private plan metadata. The cache
runtime receives the selector capability; only the cache owner can call internal
catalog cost/completion and ingestion resource-evidence ports. Bound upgrades
assign/grant only new objects, preserving old ACL defects for startup rejection.
No owner membership or direct catalog/private-table DML is added.

## Acceptance

Owned isolated tests cover actual restricted cache execution, source-age and
distance ranking, protected/pinned/leased exclusion, unknown/future evidence,
page/row/byte caps, no eligible candidates, direct SQL validation and private-port
denial. Frozen evidence tests cover movement, pins, guard expiry, resource age
and replacement, policy changes, explicit permitted eviction and full history
refusal without identity loss. CLI parsing and limits-file execution use the same
restricted port. Standalone bound-upgrade tests preserve an old unsafe grant and
show that startup refuses it until the operator removes it.

The actual `pg_dump`/restore proof preserves frozen metadata and retained data,
leaves all six restored roles NOLOGIN and CONNECT closed, and refuses the saved
unfinished plan because restore invalidated resource evidence. It does not
activate a restored service, create credentials or attest the target filesystem.

```sh
cargo test -p edd-runtime --test watermark_selection --test watermark_selection_review --offline -- --include-ignored
cargo clippy -p edd-cache -p edd-runtime --all-targets --offline -- -D warnings
```
