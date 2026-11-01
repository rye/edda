# Tiered galaxy V1: gate record

Status: **audit complete; executable contract draft started; contract gate OPEN**.
This is a decision/evidence register, not the final executable contract package.
No tiered migrations, application activation, source conversion or source retirement
have occurred. The lead owns this document and all cross-workstream decisions.

## Baseline and isolation

- Baseline: `1d813ca0268a27ebc2cb210daed9b5c6966cb622`.
- Original checkout tracked and ordinary untracked inventory: clean at audit start.
- Ignored inputs are relevant: `.edda` source/artifact manifests, import receipts,
  queues, storage configuration and private companion history. They are deliberately
  absent from implementation checkouts and must not be committed.
- Lead checkout: `/private/tmp/edda-tiered-galaxy-v1`, branch `tiered-galaxy-v1`,
  explicitly created from the baseline. No dirty parent inputs were inherited.
- Three read-only audits inspected storage/imports, queries/EDDN/markets, and
  regional assets/operational evidence. They did not implement changes.
- No Edda server or live PostgreSQL lifecycle action is authorized. Bounded owned
  PostgreSQL test fixtures are authorized by the handoff.

## Accepted decisions and ownership

| Decision | Owner / evidence | Consequence |
| --- | --- | --- |
| Initial permanent index is dump-wide; details select region 18 | User, 2026-11-01 response | Global index completion and regional detail completion are separate claims. Neither implies galaxy completeness. |
| Measure markets before proposing a byte budget | User, same response | Market storage implementation remains blocked. 32 GB is not approved. |
| Overall ceiling stays 236,990,713,146 bytes | User handoff | Changing the source pin cannot silently change this ceiling. |
| Existing EDDN behavior remains active | User handoff; lead integration boundary | Keep current capture, writer, scope, deferred/ACK behavior and world separation. Do not feed the new global directory into old name resolution. |
| Private companion data stays private | Existing authorization plus handoff | No private payload, provenance, existence or ordering marker in public-reader relations or responses. |
| Historical SQL/checksums remain immutable | Lead; existing migration audits | Only the lead registers additive migrations and catalog shape transitions. |

EDDN V1 design boundary: old writers continue updating existing `entity` overlay
tables during additive setup and conversion. The new read façade must reconcile
those committed winners with tiered baseline details under one database snapshot;
it must not require EDDN dual writing or V2 staged-state/coalescing. The existing
`scope::eddn_decision` continues consulting its existing projection, not the global
directory. Import and conversion must not widen that projection incidentally.
This boundary still needs executable query/concurrency fixtures before gate closure.

Star classification belongs in mutable system metadata, not the permanent index.
The permanent index is world + unsigned identity + name + XYZ only. Exact field
types, supported classifications, observation semantics and SQL constraints must
be supplied by the lead's executable contracts; this placement alone is insufficient.

## Reuse and compatibility findings

- Reuse Rust bounded streaming and blocking parsing/decompression with async SQLx
  ingestion. `scripts/galaxy-bootstrap.py` is supervision, not a replacement importer.
- Reuse strict framing/duplicate JSON key rejection, whole-system batching,
  commit-before-checkpoint and owned disposable PostgreSQL fixtures.
- Existing baseline reconciliation retains timestamp/hash winners, unknown fields,
  relationships and nested timestamps. Missing/null preserve known facts; omission
  does not delete members. Do not replace retained records with a dump-only rebuild.
- Existing baseline keys are lossless u64 decimal text; baseline membership is
  live-only. New keys must explicitly include world. Signed bigint is insufficient.
- Current chunks are gzip bytea batches with membership by address/ordinal. They
  are not spatial cells or V1 packed JSONB. Preserve old authority until conversion
  is validated and cutover is separately performed.
- Current galaxy spatial index is XY point GiST plus Z/exact-distance filtering.
  `edda_catalog` already has separate 3-D cube GiST machinery. Inspect/reuse it;
  neither index establishes the new directory schema automatically.
- Current baseline readers use multiple statements with default transaction
  isolation. That does not meet V1 snapshot consistency through transitions.
- Current import checkpoints bind artifact/scope but not the new classifier,
  transform and contract. They must not be resumed as V1 checkpoints.
- Migration registry understands 36 plus specialized online index steps 37/38.
  General additive table migration and its shape audit require lead coordination.
- Private latest companion state is latest received, while immutable history
  retains game timestamps. Public commodity SQL does not read companion history.
  The October 18 / November 1 discrepancy for market 4374738435 is therefore a
  real resolution gap for an authorized combined view, not permission to publish
  private observations. Regression fixtures must use synthetic values.
- Public galaxy backup is separate from format5 private companion backup. Runtime
  whole-application backup rejects the extra galaxy schema. Do not claim combined
  backup compatibility until actual restore tests pass.

## Existing entry points to cover

| Consumer | Present authority | Required treatment |
| --- | --- | --- |
| `edda_galaxy::{read_system,read_body}` | gzip baseline plus entity overlay | Tiered façade with snapshot-consistent overlay reconciliation |
| `edda_galaxy::find_commodity`, spatial and sparse SQL | public entity projections | Authorized market resolution before stock filtering/limiting |
| `POST /v1/galaxy/find-commodity`, MCP `find_commodity` | authenticated route, restricted public SQL reader | Preserve request/auth/deadline contracts; explicit private authority path required for private evidence |
| Catalog API/MCP system/body/material/coverage tools | `edda_catalog` | Inventory exact signatures; do not silently replace hydration/coverage contracts |
| Companion latest/history HTTP and MCP tools | private files and immutable history | Preserve reader authorization, exact snapshots, original receipt/observation times |
| Sync import/worker/maintenance and backup tools | old schema/checkpoints/artifacts | Separate migration registration, conversion, cutover, recovery and retirement |

## Source and classifier evidence

On 2026-11-01 stat verified the full source partial and artifact are hardlinks:
device 16777233, inode 130839277, nlink 2, logical bytes 118,495,356,573,
allocated bytes 118,495,358,976. Count that allocation once. There were 29 archive
artifacts totaling 334,398,017 logical bytes in addition to the full artifact.
Manifest sizes and completion receipts were inspected; this audit did not rehash
the source or repeat the full decompression.

Existing receipts report SHA-256
`23eec585904a3c3acde0f8b34f8acecde3ca7c75d657f1aefd1f6c43e92a47ae`,
verified gzip CRC/EOF and a previous box checkpoint of 203,339,502 scanned,
1,039,554 selected, 202,299,948 outside and zero deferred. These are historical
receipt claims, not independently repeated measurements, unique-system counts,
or region-18 coverage. The reported 620,172,171,272 decompressed bytes likewise
remain historical evidence. Source retirement is separately approved only after
conversion and integrity checks.

`assets/elite-dangerous-region-map/PROVENANCE.json` records pinned upstream Git
blob IDs and SHA-256 hashes. A fresh GitHub tree response for commit
`6c1191a58e1e593966f44f16235ab39d1ad24d84` was fetched and compared to four local
upstream files. The MIT notice is retained. `region_map.rs` is upstream reference
code, not a compiled module; its generated Rust data dependency is not vendored.
The JSON map is sufficient input for a future local adapter.

`docs/evidence/galaxy-tiered-v1/{check.py,result.json,region18-spans.json}` are
preserved **local research**, not upstream assets or new acceptance results.
The check script retains its historical absolute input paths and must not be run
as an operational command. Saved sample fractions are biased and must not be
extrapolated. No full region-18 count exists yet.

Use actual finite XYZ, X/Z community-grid lookup, and storage in 3-D. Upstream
Rust uses floor; Python truncation differs for negative out-of-map coordinates.
The future classifier must freeze arithmetic and half-open map edges, preserve
boundary regression cases, and record its version in checkpoints. ID-derived
boxel classification is a different operation and is excluded from selection.

## Capacity evidence and remaining measurements

`df -k` reported 228,000,000 KiB (233,472,000,000 bytes) available on the shared
Data volume during this audit. Refresh before any operation; filesystem free
space is not remaining allowance under the overall ceiling.

A file-stat-only measurement found 17 private history JSON files, 2,325,872 logical
bytes and 2,383,872 allocated bytes. This excludes directory metadata, latest
files, backups and all proposed SQL/index structures. It is not a market budget
or a market capacity forecast. Existing limits are 4,096 observations/256 MiB
without eviction; changing them requires the new retention contract and migration.

Existing periodic admission counts hardlinked allocation once and includes a
20 GiB margin. It is not a quota. V1 needs an immutable ceiling, complete path/
relation ownership accounting, bounded write reservations including WAL and
in-flight work, fresh checks before reservations, and refusal/stop conditions.
External writers and filesystem allocation changes remain residual risks. The
exact reservation enforcement and all peak costs must be tested before loading.

The first operational full-source pass must be read-only count-and-size preflight,
not a live import. Coordinate one pass through the lead; bound reports and record
artifact/hash, parser/classifier/contract versions, raw selected bytes, invalid or
unlocated records, duplicates policy, gzip/parser EOF and exceptional records.
Exact global uniqueness requires explicitly bounded external state; constant-memory
record counting cannot establish it. Do not create an unbounded converted copy.
Physical database overhead must be measured separately in representative fixtures.

## Contract gate blockers and next ownership

| Item | Owner | Blocks |
| --- | --- | --- |
| Canonical Rust/SQL types; field mappings, extensions, provenance and promotion fixtures | Lead | All implementation workers |
| Coordinate precision, roots/ticks, octree IDs/order/depth, size thresholds and exceptional systems | Lead | Spatial/storage workers |
| Packed JSONB with LZ4/TOAST EXTENDED support audit; external bounds; exactly one committed authority; transition SQL/locking order and snapshot façade interfaces | Lead | Pack/unpack/query proof |
| Market identity/visibility/resolution interfaces, extraction of recognized nested snapshots, exclusion from all chunks/extensions, unknown market-like quarantine, ordering-marker lifetime | Lead | Adapter extraction and markets |
| Physical market measurements covering payloads, latest/history, provenance, current projections, indexes, coverage/ordering markers, access/LRU bookkeeping and staging, with replacement/migration peaks charged overall; budget proposal | Lead, user approves number | Market storage/retention implementation |
| Concurrent conversion/catch-up, cutover barriers, grants/audits and rollback limits | Lead; operator executes later | Activation/conversion |
| Full-source count-size preflight implementation and coordinated execution | Lead | Honest capacity/load proposal |
| Executable shared fixtures and independent contradiction review | Lead + new independent reviewer | Gate closure |

No implementation workers may start until the executable package is committed,
independently reviewed, blocking findings resolved and the exact contract SHA
recorded. Every worker must verify that SHA in its isolated checkout. This audit
record's commit is not that contract SHA.

## Requirement-to-test ledger

| Requirement | Present evidence / status | V1 acceptance still required |
| --- | --- | --- |
| Streaming, strict parse, checkpoint ordering | Baseline sync: 30 passed, 2 ignored | Version-bound V1 resume and separate index/detail accounting |
| Existing isolated import replay | Named fixture: 1 passed | Duplicate/conflict outcomes within/across batches and crash tails |
| Existing field reconciliation | Galaxy library: 5 passed | Canonical extension/promotion round trips, FKs, newer retained winners |
| Region boundaries | Historical research only; unverified acceptance | Pinned-map executable negative/edge/invalid-coordinate regressions |
| Atomic pack/unpack/split | Unverified | JSONB/LZ4/EXTENDED support audit, external bounds, exactly one committed authority; concurrent readers/writers, pause between lookup/retrieval, cancellation and rollback |
| Coverage and EOF | Historical box receipts only | V1 index/detail counts, uniqueness caveats, parser/decompressor EOF, partial failures |
| Existing EDDN overlay | Read-only audit | Unchanged writers/scope, concurrent stale conversion/newer overlay, world separation |
| Existing API/MCP equivalence | Read-only inventory | Same fixture results in each state through affected entry points |
| Market exclusion | Unverified | System/body/station nesting, unknown market-like fields, extension promotion and pack/unpack preserve data without leaking market payloads into chunks/extensions |
| Market reconciliation | Confirmed resolution gap; budget blocked | Controlled clock, November 1 beats October 18; reconcile before stock filtering/limiting through authorized HTTP/MCP and both sparse/spatial strategies; newer zero/authoritative-empty cannot resurrect older positive stock; unknown/null/omission differ from empty; delayed upload |
| Market age/eviction/privacy | Blocked on budget/contract | 30-day hard age, earlier LRU, bounded no-resurrection markers, gaps, public-reader denial |
| Migration/grants/recovery | Existing immutable audit machinery | Additive migration drift/interruption, concurrent writers, restore/rebuild and rollback limits |
| Capacity and regional acceptance | Not measured; live load not approved | Physical fixtures, one coordinated preflight, peak/WAL/margin accounting and exact command |

Baseline validation commands (executed in the isolated lead checkout):

```sh
cargo test -p edda-galaxy-sync --bin edda-galaxy-sync
cargo test -p edda-galaxy --lib
cargo test -p edda-galaxy-sync isolated_worker_and_chunk_import_replay -- --ignored --exact postgres_tests::isolated_worker_and_chunk_import_replay
```

The named PostgreSQL test used only its owned disposable fixture. These results
do not demonstrate tiered V1 acceptance. The initial audit commit changed no Rust.

## Independent audit review, round 1

Reviewer inspected audit commit `5db5a3133e45e62f9be1838493b7c1f2a2854597`.
All four blocking checklist findings were accepted and added above: explicit
packed storage/support/authority assertions; market extraction and chunk/extension
exclusion; exhaustive market byte-accounting inventory; and reconciliation before
filtering/limiting in every authorized strategy with zero/empty fixtures.
These changes resolve omissions in this register, not executable acceptance.

The arithmetic discrepancy is retained as an explicit future fixture:
`x=-3251.120481927712`, map row 464. Dividing by `4096/83` yields grid X 946;
upstream Rust's multiply-then-divide yields 947. The upstream operation order is
the proposed classifier rule; the research script is not the classifier oracle.
The reviewer independently reproduced all 237 region-18 spans/46,302 cells and
verified all four local asset hashes. Subsequent test evidence must retain
sanitized command/output/version records; historical samples lack digest/version
binding and remain excluded from acceptance. Final contract review is still due.

## Executable contract draft, revision 1

`crates/edda-galaxy-contract` now provides compilable draft world/identity/directory,
cell addressing, classifier, import-binding, accounting and market-allocation
interfaces with common expected vectors. See its README for the exact lead-owned
technical choices, transition/snapshot obligations and remaining contract gaps.
It reuses `edda_domain` identity and position types. It is not linked to runtime
consumers. `draft-contract-tests.txt` records focused validation; these tests are
contract-rule evidence, not adapter/storage/query or regional-load acceptance.
The draft is not the exact final contract SHA and does not release workers.

## Independent primitive review, round 2

Reviewer inspected `7faec93c62616c26197a6dcf2e4a9ccde4130e64` and found three P2
issues. The lead accepted each: contract-address parsing now rejects leading-zero
strings without changing the old domain parser; directory positions reject nested
unknown fields; accounting rejects impossible index/detail cardinalities and
duplicate totals. New negative fixtures cover each reported case. Multi-level
compact ID and actual half-open child-boundary vectors were also added.
These responses await independent re-review and do not close the final gate.

Draft canonical aggregates now cover typed system/body/station fields, focused
source extensions, original/parsed times and source-path provenance. They are not
runtime adapters or final packed envelopes. Their validation rejects duplicate
identities, dangling retained station parents and market-like extension payloads,
including nested objects/arrays/parseable JSON strings. Suspicious unsupported
inventory defers the source record; no raw quarantine or new retention is active.
Exact source timestamp exception maps, alias/move reconciliation, directory
provenance representation, promotion and physical authority remain gate blockers.

An isolated synthetic physical fixture now measures a prototype directory/market
schema and verifies SQL unsigned-ID constraints and PostgreSQL LZ4/EXTENDED support.
See the contract README and retained `prototype-physical-tests.txt` for results and
exclusions. The unexpectedly large collinear GiST result (including after rebuild)
is a new explicit capacity blocker; it is not a global estimate. No live source
scan or database load was performed. Fresh `df -k` during this stage reported
233,600,000 KiB available on the shared Data volume; refresh before operations.
