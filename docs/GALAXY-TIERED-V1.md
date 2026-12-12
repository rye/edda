# Tiered galaxy V1: gate record

Status: **code consolidated into main; capacity and operational activation remain unfinished**.
Continue work in `/Users/kristofer/Development/github.com/rye/edda` on `main`.
The former integration/worker isolation below records historical implementation
steps, not a direction to recreate those worktrees or restart delegated work.
This is the decision/evidence register. The normative candidate is
`edda-galaxy-contract/{CONTRACT.md,SOURCE-MAPPINGS.md,src,sql,tests}`.
Additive migrations exist in code and have run only in owned disposable fixtures.
No live migration/load, application activation or source retirement has occurred.
Earlier dated sections retain historical draft status; the current acceptance
table below governs. The lead owns this document and cross-workstream decisions.

Current durable fingerprints for the canonical contract, stage, parser, adapter,
retained conversion inputs and private market context are pinned revision
identifiers. Change the relevant identifiers deliberately when semantics change.
Review the private context keys, index and agreement together when changing an
upstream revision, starting with the canonical contract for keys. The historical
gate records below describe how the original values were generated.

## Baseline and isolation

- Baseline: `1d813ca0268a27ebc2cb210daed9b5c6966cb622`.
- Original checkout tracked and ordinary untracked inventory: clean at audit start.
- Ignored inputs are relevant: `.edda` source/artifact manifests, import receipts,
  queues, storage configuration and private companion history. They are deliberately
  absent from implementation checkouts and must not be committed.
- Initial lead checkout: `/private/tmp/edda-tiered-galaxy-v1`, branch `tiered-galaxy-v1`,
  explicitly created from the baseline. No dirty parent inputs were inherited.
- Former lead checkout: `/Users/kristofer/.t3/worktrees/edda/tiered-galaxy-v1-integrate`,
  branch `tiered-galaxy-v1-integrate`, bound at `2b66af4754c8f554c9956a9b564b2f38c2093b8a`.
  This was the redundant implementation checkout. On 2026-11-09 the user approved
  consolidation into main and retirement of the extra worktrees after preserving
  local inputs. No implementation workers are currently active.
- Three read-only audits inspected storage/imports, queries/EDDN/markets, and
  regional assets/operational evidence. They did not implement changes.
- No Edda server or live PostgreSQL lifecycle action is authorized. Bounded owned
  PostgreSQL test fixtures are authorized by the handoff.

## Accepted decisions and ownership

| Decision | Owner / evidence | Consequence |
| --- | --- | --- |
| Initial permanent index is dump-wide; details select region 18 | User, 2026-11-01 response | Global index completion and regional detail completion are separate claims. Neither implies galaxy completeness. |
| Market budget is 1,073,741,824 bytes (1 GiB), one pool | User, subsequent “Sure” approval | Includes values, provenance, indexes, history/latest copies, ordering/gap/access metadata, staging and retained market backups. Shared source/legacy rollback artifacts and WAL still count toward the overall ceiling. No live load is approved. |
| Overall ceiling stays 236,990,713,146 bytes | User handoff | Changing the source pin cannot silently change this ceiling. |
| Existing EDDN behavior remains active | User handoff; lead integration boundary | Keep current capture, writer, scope, deferred/ACK behavior and world separation. Do not feed the new global directory into old name resolution. |
| All commodity-market observations feed one store and query path | User clarification, superseding the original market-visibility instruction | No separate public/private market pools, visibility branches or queries. Dump, EDDN and companion Market.json are source adapters. Commander location and non-market companion data retain their authorization. |
| Historical SQL/checksums remain immutable | Lead; existing migration audits | Only the lead registers additive migrations and catalog shape transitions. |

The only commodity-search flow is the existing `find_commodity` interface: resolve
explicit XYZ or the commander's confirmed location, then query the same reconciled
market state. Source provenance never selects a separate query implementation or
LRU pool. Reconcile before stock filtering/limiting. Search strategies are internal
optimizations of that one semantic contract, verified against the same fixtures.
The dump-wide system directory is not a galaxy-wide market snapshot; coverage of
market observations remains independently partial and age/eviction limited.

The original private-market preservation requirement is superseded only for market
facts and their market-source provenance. It does not publish commander position,
collector credentials, commander identifiers or arbitrary companion envelopes.
Existing raw companion files keep their file authorization until explicitly
migrated; normalized Market.json observations are available to the common market
query with the same rules as dump/EDDN observations.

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
  historical resolution gap. The subsequent user decision requires all normalized
  market observations to use one resolver. Regression fixtures use synthetic values.
- Public galaxy backup is separate from format5 private companion backup. Runtime
  whole-application backup rejects the extra galaxy schema. Do not claim combined
  backup compatibility until actual restore tests pass.

## Existing entry points to cover

| Consumer | Present authority | Required treatment |
| --- | --- | --- |
| `edda_galaxy::{read_system,read_body}` | gzip baseline plus entity overlay | Tiered façade with snapshot-consistent overlay reconciliation |
| `edda_galaxy::find_commodity`, spatial and sparse SQL | public entity projections | One reconciled market resolution before stock filtering/limiting |
| `POST /v1/galaxy/find-commodity`, MCP `find_commodity` | authenticated route, restricted public SQL reader | Preserve request/auth/deadline contracts; same market resolver after centre resolution |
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
| Market identity/visibility/resolution interfaces, extraction of recognized nested snapshots, exclusion from all chunks/extensions, unknown market-like atomic deferral, ordering-marker lifetime | Lead | Adapter extraction and markets |
| Physical market measurements covering all charged structures and replacement/churn peaks | Lead; user approved one 1 GiB cap | Capacity/load plan; prototype measurements do not prove fit |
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
| Streaming, strict parse, checkpoint ordering | P5/P6 owned synthetic engine, exact-token cancellation and DB-before-file/terminal-repair proofs; R17–R19/R25 reviewed | Operational source role/ledger/transport integration and bounded regional acceptance remain unverified |
| Existing isolated import replay | Source witnesses, lost scratch, failed-first/repeated identities, missing/extra/changed witness refusal and split batch proofs | Production-scale replay cost and cutover recovery remain unverified |
| Existing field reconciliation | Canonical/codec/extension/alias/material round trips and independent clocks demonstrated; R27–R31 retained non-commerce bridge/lifecycle passed | Full retained commerce mapping/location and operational converter remain deferred |
| Region boundaries | Pinned-map/run/edge/invalid-coordinate vectors; completed coordinated preflight reports42958727 region18 records | Source identity uniqueness and upstream completeness are not established |
| Atomic pack/unpack/split | Owned LZ4/EXTENDED/authority/FK, real1025-member split, snapshot, concurrent exclusion, cancellation/rollback proofs; R8/R14/R16/R17 reviews | Combined production concurrency/cutover remains unverified; sampled fixture bounds are not quotas |
| Coverage and EOF | Real compressed/decoded EOF and integrity; synthetic source/index/detail outcome conservation and snapshot query coverage R25/R26 | No real import/database coverage; preflight counts records, not unique systems; market coverage stays partial |
| Existing EDDN overlay | Existing scope/writers preserved; retained non-commerce proof preserves newer V1/overlay facts | Exact raw envelope transport, commerce conversion and operational catch-up remain deferred |
| Existing API/MCP equivalence | SystemRead/commodity/HTTP shared snapshot coverage proofs R26; one commodity resolver retained | Full affected entry-point rollout, companion context and production configuration remain unverified |
| Market exclusion | Fresh adapter nesting/clock/unknown-field and packed/unpacked fixtures; no commerce leakage; R6/R7 fixes reviewed | Retained commercial records currently defer wholly; full extraction/pins/barriers remain deferred |
| Companion context | Wire R23, segment R30, keys R33 and raw-open scope R35 pass; bounded checked-page enumeration now tested | Independent index/prefix review, legacy adapter, physical reservations, authenticated immutable attempts/final agreement, receipts/files/transport/backup remain OPEN |
| Market reconciliation | Pure reducer + SQL current/history fixtures pass; budget approved | Controlled clock, November 1 beats October 18; reconcile before stock filtering/limiting through authorized HTTP/MCP and both sparse/spatial strategies; newer zero/authoritative-empty cannot resurrect older positive stock; unknown/null/omission differ from empty; delayed upload |
| Market age/eviction/access | Pure expiry/marker and SQL age/grant fixtures pass; one store | Full LRU churn/physical cap, gaps, transport credential/non-market data denial through affected endpoints |
| Migration/grants/recovery | Additive39→40→41 drift/fault/cancellation proofs; query/source-role denials R12/R21 and source41 coverage | Coherent backup/restore, operator conversion/cutover and rollback limits remain deferred |
| Capacity and regional acceptance | Full-source read-only preflight complete; P3 bounded details plus S9 authenticated10000-header allocation/readback measured | No dump-wide fit forecast or live load approval; complete production ledger, peaks/WAL/staging/margin and concrete approval package remain blocked |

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

## Historical executable draft, revision 1

`edda-galaxy-contract` now provides compilable draft world/identity/directory,
cell addressing, classifier, import-binding, accounting and market-allocation
interfaces with common expected vectors. See its README for the exact lead-owned
technical choices, transition/snapshot obligations and remaining contract gaps.
At that revision it reused domain identity/position values and had no runtime
consumers. Revision 3 reexports the existing commodity query type only. `draft-contract-tests.txt` records focused validation; these tests are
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

At revision 2, draft canonical aggregates covered typed system/body/station fields, focused
source extensions, original/parsed times and source-path provenance. They are not
runtime adapters or final packed envelopes. Their validation rejects duplicate
identities, dangling retained station parents and market-like extension payloads,
including nested objects/arrays/parseable JSON strings. Suspicious unsupported
inventory defers the source record; no raw quarantine or new retention is active.
At that revision, source clocks, aliases/moves, directory evidence, promotion and
physical authority were gate blockers. The revision-3 candidate now supplies their
contracts; runtime acceptance remains unverified.

An isolated synthetic physical fixture now measures a prototype directory/market
schema and verifies SQL unsigned-ID constraints and PostgreSQL LZ4/EXTENDED support.
See the contract README and retained `prototype-physical-tests.txt` for results and
exclusions. The unexpectedly large collinear GiST result (including after rebuild)
is a new explicit capacity blocker; it is not a global estimate. No live source
scan or database load was performed. Fresh `df -k` during this stage reported
233,600,000 KiB available on the shared Data volume; refresh before operations.


## Candidate revision 3 and review responses

The user's later decisions replace market budget/visibility blockers recorded in
historical draft sections: one 1 GiB pool, all normalized market sources, one
commodity query. Commander context and other companion data remain authorized.
No dependent implementation workers have started. Exact gate commit is still due.

Round 3 inspected `2b66af4754c8f554c9956a9b564b2f38c2093b8a`. All three P2 findings
were accepted: cross-counter unique-set feasibility now rejects the supplied
all-selected mismatch; JSON-looking extension parse/depth errors defer; fixture
logical versus allocated footprint labels are separated and allocated blocks include
directories/inode deduplication. README records the historical measurement erratum.
Additional regressions reject unattributed failures and inaccurate complete duplicate
counts. This response is subject to the next independent review.

New contract SQL fixtures prove a paused REPEATABLE READ membership/detail lookup
survives another connection's unpack, a commit guard rejects two authorities,
cancellation/rollback preserves committed state, and a competing root lock is
excluded. Market fixtures cover newer positive, zero, empty and unknown-stock
snapshots, no history fallback after eviction, exact 30-day cutoff, monotonic
clock, head-count ownership, narrow bookkeeping grants and denial of raw legacy
market/private non-market data. They are contract proofs, not the full runtime
acceptance suite. `semantic-roundtrip.json` independently specifies the upcoming
adapter/storage/query slice, including preserved extensions and newer overlay facts.

`spatial-distributions.txt` records small synthetic line/plane/coincident/grid/scatter
experiments. One-tick padded cube keys avoid the observed degenerate-line point
GiST growth while preserving exact radius results. This selects an internal index
contract; representative capacity and operational peaks remain unverified.

Still blocked from claiming implementation completion: the end-to-end runtime
slice, split/domain concurrency, importer replay/EOF, migration/audits/restore,
existing HTTP/MCP equivalence, market retention/admission churn, representative
physical measurements and coordinated full-source preflight. Live-load acceptance
and source retirement remain separately unapproved.


Candidate validation (2026-11-01, this worktree): 22 pure contract tests passed;
owned SQL authority and market tests each passed; five existing galaxy library
tests and the allocated-footprint hardlink/symlink test passed. Four PostgreSQL
contract tests are ignored by default; authority/market were explicitly run and
spatial has its separately retained diagnostic transcript. The historical physical
prototype was not rerun as a final-schema proof. Clippy passed with `-D warnings`;
`cargo fmt --all` and `git diff --check` passed. Commands/results are in the evidence
directory. Fresh shared-volume availability was 231,200,000 KiB; this is free space,
not remaining allowance under the fixed ceiling, and must be refreshed for loads.


## Independent integration contract review, round 4

Reviewed SHA `f6fdc084e873877b827f3df328543aa86e9f7781`. Two P2 contradictions
were accepted; the gate stayed open and no dependent implementation started.

- A(value1, Oct18), B(value2, Oct19), C(value1, Nov1) retained different support
  in different arrival orders. Revision 4 now unions support only for the exact
  winning time/value pair, replacing older support even when a value repeats.
  Tests cover all 24 permutations with a fourth equal-instant witness, replay,
  equal-observation support-cap overflow in both orders and newer replacement.
- Station name was erroneously hashed into market identity. Revision 4 removes
  it from canonical/SQL observation payloads; display naming is a separately
  reconciled context fact. Six source/context permutations, equivalent provenance
  union, strict observation wire and evicted replay tests cover named, unnamed and
  renamed observations. The SQL current view obtains naming from station_context.

These are lead-owned contract changes affecting adapters, legacy conversion,
storage, query display and market reconciliation. The executable bundle fingerprint
and draft version change, so old bindings cannot resume under the revised rules.
Independent review of the new exact commit remains required before gate closure.

Revision-4 validation: 25 pure tests passed (9 canonical, 6 market, 10 rules);
explicit owned authority and market SQL proofs passed, including external naming
before/after eviction. Clippy `-D warnings`, fmt and diff checks passed. Exact
transcripts: `contract-draft4-tests.txt`, `authority-draft4.txt`,
`market-sql-draft4.txt`. Four database tests stay ignored by default; the historical
physical prototype and spatial diagnostic were not rerun for these non-spatial
fixes. No server, source scan, live migration or load action occurred.


## Independent gate review, round 5: PASS for the small slice

Exact contract commit: `7a4c3c6b96bb4e56f54f01d23e2473add5b1d9b5`.
Reviewer checked the full candidate against baseline and recorded R1–R4 responses;
no blocking contradictions remained. Both R4 fixes, SQL alignment and null-stamp
boundary were accepted. Reviewer reran 25 prebuilt pure tests and diff checks,
without rebuilding or running PostgreSQL; prior SQL evidence was inspected only.

The lead now owns the small adapter/index/packed/unpacked/existing-read slice in
this checkout, which contains the exact contract commit. No independent workers
are released before that slice demonstrates its acceptance cases. Regional
capacity, activation, live-load acceptance and source retirement remain unapproved.


## Lead-owned E2E slice

The implementation checkout contains the passed contract commit 7a4c3c6. The lead
implemented `edda_galaxy::tiered` without delegation or worktree changes: a Spansh
adapter, canonical reconciliation, narrow directory/evidence dictionary, external
metadata, transactional packed/unpacked rows, and a repeatable-read façade. Existing
read_system/read_body dispatch only with the explicit connection layout option;
default legacy behavior remains covered by the old compressed-baseline fixture.
No application pool has been configured or restarted.

The shared semantic fixture now demonstrates temperature/material/relationship/
extension preservation, partial-list and null semantics, separate commerce output,
newer EDDN overlay winners and equal packed/unpacked compatibility reads. Additional
SQL tests prove index-only outside-region data, world separation, no growth of old
EDDN name projections, a paused snapshot during cross-root movement, replacement
failure rollback, in-flight cancellation rollback and competing-writer exclusion.
All SQL is installed only in the owned test cluster; additive registration/audits
are deliberately not yet implemented. The fixture remains bounded to 256 MiB and
120 seconds; its allocated footprint is a test result, not a capacity forecast.

Lead technical decision discovered by the SQL proof: JSONB can rewrite numeric
spellings, so unknown extension Value payloads use an explicit source-json-v1
string encoding inside focused extension columns/payloads. Canonical/query values
remain unchanged. The contract now specifies the encoding and counts its overhead;
arbitrary precision and exponent spellings survive actual pack/unpack. This
contract addition changes the bundle fingerprint and will be independently reviewed
with the slice before any worker consumes it.

Remaining slice limitations block activation: no split implementation beyond
bounded leaf targets (overflow defers), no live admission/capacity machinery, no
import checkpoints/coverage promotion, incomplete overlay-only entity discovery/
compatibility mapping and no catalogue routing. Markets are explicitly returned
as pending commerce observations, never stored in chunks or falsely reported as
committed markets. Migration/grants/backup/cutover and full HTTP/MCP equivalence
remain later acceptance work. No production or substantial load is authorized.


Slice validation: 8 library/pure tests passed, including the original five tests,
shared semantic adapter fixture, alias promotion/conflict rejection and compiled
Send-future requirements. The explicit owned PostgreSQL E2E test passed with
41,484,288 allocated cluster bytes (including fixture allocation), below its
256 MiB sampled bound; this is not a dataset overhead estimate. The existing
compressed-baseline fixture passed under default legacy reads. All 25 shared
pure contract tests passed. Clippy `-D warnings`, fmt and diff checks passed.
See `e2e-pure-tests.txt`, `e2e-slice.txt`, `contract-slice-tests.txt`, and
`legacy-chunk-compatibility.txt` for exact outcomes. Test-only fault/wait triggers
exist solely in the disposable cluster and are removed during the proof/cleanup.

The opt-in layout explicitly refuses commodity search until its market backend is
installed, rather than silently consulting older legacy stock. Default commodity
search remains operational and unchanged. The setting is not configured on the
user's application, and no restart/activation has been performed. Full V1 work,
including market implementation, still remains; this is the required thin proof.

The existing `retained_pipeline_postgres` owned fixture also passed, covering
legacy commodity resolution, world/fact reconciliation and restricted-reader
behavior under the unchanged default layout. Its exact output is retained in
`legacy-pipeline-compatibility.txt`. Fresh shared-volume availability was
229,600,000 KiB; it is not available allowance under the ceiling. No source scan
or live database query/load was performed during the slice.


## Independent slice review, round 6 and accepted fixes

Reviewed `056464f2a31ac7b855cfb03f98b45515c78d0b2d`; baseline held for three P2s.
No workers were released. All three findings are accepted and fixed:

- Late witnesses now coalesce both retained body identities, preserving all
  fields/support and parent foreign keys. The shared adapter-regressions fixture
  covers six three-record permutations and replay, including equal-clock parent
  observations that only become equivalent after the witness. Their original
  bounded relationship history is retained so promotion recovers both sources.
- Generated material-name evidence moved to an implementation-owned namespace;
  the unknown raw materialSourceNames field remains independently preserved.
- Recognized commerce clock overrides move with extracted snapshots. Remaining
  unknown clock-map content is still inspected; orphan/malformed clock evidence
  defers explicitly. Tests cover commodity, shipyard and outfitting overrides.

The reviewer accepted the codec design by inspection but requested an input-to-
first-database-read assertion. That assertion now compares the full source-adapted
aggregate with its first stored read, including exponent/high-precision numbers
and the generated-name collision, before checking unpacked read equivalence.
The same owned SQL fixture additionally exercises all six late-alias permutations
through packed/unpacked records and foreign keys. Canonical list normalization
covers numeric IDs 2/10 whose PostgreSQL text ordering differs from numeric order.

The transformation constant advances to edda-spansh-canonical-v2; source mappings,
relationship-lineage contract and bundle fingerprint change accordingly. These
lead-owned cross-boundary fixes require independent re-review at the next exact
commit before bounded implementation workers start. No live activation/load,
server actions, source payload scans or source retirement occurred.

Revision-7 validation: 11 library/pure tests passed (including the original five),
plus all 25 shared pure contract tests. The explicit owned E2E fixture passed,
covering six late-alias permutations through packed/unpacked storage and foreign
keys, first-read exactness, collision preservation, normalized member ordering,
and all prior snapshot/rollback/cancellation checks. Clippy `-D warnings`, fmt and
diff checks passed. Evidence: e2e-r7-pure.txt, contract-r7-tests.txt and e2e-r7.txt.
Older legacy/default-path SQL proofs remain valid evidence from the prior slice;
they were not rerun for these adapter/reconciliation-only fixes. No broad suite or
full V1 acceptance is claimed. The baseline remains held pending independent review.


## Independent slice review, round 7: bounded baseline PASS

Exact reviewed implementation/contract baseline:
`92a0a7862c92e3ae5c3b3c3fecc3df3074120cfc`, containing original contract gate
`7a4c3c6b96bb4e56f54f01d23e2473add5b1d9b5` and all accepted refinements.
Reviewer found no blocking findings against the R6 slice. The reviewer ran 11
prebuilt library/pure tests and 25 prebuilt contract tests, checked the R6-to-R7
diff and clean HEAD, and inspected rather than reran the PostgreSQL evidence.
All R6 fixes and the first-read assertion were accepted. Full V1 and live
activation acceptance remain deferred; the baseline can now support bounded workers.

The lead retains migration registration, shared contracts/APIs, integration,
operator procedures and acceptance. Worker assignments are in
GALAXY-TIERED-V1-WORKSTREAMS.md. No new implementation checkout is created until
the earlier promise to ask before additional worktrees is resolved with the user.


## Worker dispatch and subsequent input inventory

User explicitly approved the three worker checkouts from dispatch
`d87e6bb223b3856b5b0edde37d171661457fef09`; the earlier worktree-creation
question is resolved for these three. Lead remains in tiered-galaxy-v1-integrate.
All workers use the inherited codex/gpt-6.1-sol high/default settings. Lead verified
actual HEAD d87e6bb and both reviewed ancestors in each checkout:

- S: t3/octree-membership-codec at /Users/kristofer/.t3/worktrees/edda/t3-63ca1f79.
- P: t3/galaxy-preflight-binary at /Users/kristofer/.t3/worktrees/edda/t3-8d0507d0.
- M: t3/market-lifecycle-query at /Users/kristofer/.t3/worktrees/edda/t3-39c002c8.

Only the bounded S/P/M scopes in the committed briefs are delegated. Local test
wiring in root mod.rs may be proposed as an uncommitted exact additive patch;
workers must report it separately and commit only owned files. Lead owns final
wiring, migration registration and combined verification. No source scan or live
load is delegated.

Read-only integration inventory found original main independently advanced to
`c98d85467a809d46c5100cc22c54baee8c99a0d8`: Replace per-message galaxy queue files
with a durable SQLite spool. Its tracked/ordinary-untracked status is clean. This
existing committed input changes Sync Cargo.lock/Cargo.toml, main/storage/budget,
new spool.rs/spool.sql, queue migration scripts and GALAXY-SYNC.md. It is not our
work and must be retained as an integration dependency. No source payloads or
private history were copied/read. P was notified; parser and canonical adapter
files were unaffected. Lead will integrate the queue change before wiring final
imports/EDDN market projection; the worker baselines remain explicit and unchanged.

## Lead additive registration proof

Migration 0039 copies the frozen executable detail/market DDL verbatim, after an
explicit cube extension requirement. Its embedded contract comment describes the
pre-registration source; this file is now the additive registration source. Old
0036–0038 bytes and checksums remain unchanged. `migrate_tiered` requires a
dedicated idle connection, takes the historical migration lock, checks old
history, refuses pending online-index intent and untracked/partial new schemas,
and registers all new DDL plus its checksum/catalog shape in one transaction.
`audit_tiered` uses an owned read-only repeatable snapshot. Neither sets the
application layout or provisions grants, converts data, or starts any service.
PostgreSQL 14+ and actual LZ4/EXTENDED column support are checked; compression and
out-of-line storage are not promised for every value.

The operator CLI is explicit and has not been run against an application database:

```sh
cargo run --release -p edda-galaxy-sync --bin galaxy-schema -- install
cargo run --release -p edda-galaxy-sync --bin galaxy-schema -- audit
```

These commands take `DATABASE_URL` from the operator environment (hidden in help)
or an explicit argument. They refuse PostgreSQL maintenance/template databases.
Installation needs the database owner. Named application grants remain a separate
lead-owned step; any PUBLIC schema/table/column/routine/default capability fails
the structural audit. The CLI does not inspect or create a sync spool.

The explicit owned 256 MiB/120-second PostgreSQL fixture passed: idempotence,
historical checksum/shape preservation, committed drift rejection (including
column grants, routines, triggers and compression), unregistered-object refusal,
outer-transaction preservation, and rollback/retry after a mid-DDL injected fault.
Sampled cluster allocation was 70,914,048 bytes. Evidence: tiered-migration.txt.
Twelve pure library tests passed; two PostgreSQL fixtures were ignored by that
pure run (the migration fixture was separately executed). Clippy with warnings
denied, CLI help, formatting and diff checks passed. Cutover grants, conversion,
concurrent catch-up and backup/restore acceptance remain outstanding.

## First worker integration and independent review R8

Preserved the user's existing queue commit c98d854 as a merge dependency, then
integrated S ba2d48f, P 2a4d4d1/0a7c67d/357fcec and M fa4ffe5. Root exports and
the additive lockfile dependency are lead-owned. M's auxiliary/numeric follow-up
continues in its original checkout; its current backend is not activated.

R8 inspected the immutable S/P commits, contracts and test sources, verified
ancestry and git-show checks. No tests were independently rerun. No S blocker was
found. P2 finding: inherited parser framing accepted form-feed as whitespace.
Lead resolved it using only JSON space/tab/LF/CR and gzip regressions before,
between and after records, including vertical-tab refusal and valid whitespace.
Seventeen preflight tests and five legacy parser tests passed after correction.
Two preflight Clippy findings (checked division and an unnecessary non-Drop drop)
were also corrected without changing semantics. No actual source scan has run.

Combined explicit PostgreSQL run passed all four owned fixtures serially: market
lifecycle, additive migration, spatial transitions and the R7 E2E slice. Evidence:
combined-spatial-market-migration.txt. Allocations are sampled fixture peaks,
not regional forecasts; logical refusal can still leave allocated database pages.
Eighteen pure library tests passed (four PG tests ignored in that run); combined
Clippy with warnings denied, formatting and diff checks passed. Next S2 scope is
typed transaction composition and bounded bulk directory writes so import commits
can include their database checkpoint. This is a lead-owned internal interface
decision recorded in CONTRACT.md and WORKSTREAMS.md; no coverage/load is approved.

## R9 review, market follow-up and façade integration

R9 reviewed exact 5e9bc4617bfeca4b0def78371384ad8f446110e9 and found no new
actionable blockers. R8's whitespace objection is closed. The reviewer inspected
immutable migration/market sources, ran prebuilt 19 pure library and 17 preflight
tests, and inspected the older combined SQL transcript without rerunning it. Those
binaries were not independently rebuilt/bound to the SHA. M2 SQL execution is now
separately recorded in markets-m2-integrated.txt, including auxiliary/numeric/
receipt/position guard assertions; three market tests and seven contract tests
passed. Historical evidence trailing blank lines are formatting hygiene, not tests.

Lead extended the existing `find_commodity(db, query)` dispatch under explicit
tiered layout. It consumes a bounded measured `edda.market_ledger` JSON session
setting and refuses missing/stale charges. No legacy fallback follows a tiered
empty result. Existing response fields and camel-case prices remain, with explicit
canonical-support-v1 provenance; market/index/detail completeness is never inferred.
Application configuration/grants and ledger refresh are still separate integration
work; no operator setting or running application was changed.

Nearest search unions indexed baseline and unchanged legacy overlay geometry,
then applies the same Rust field reconciliation as system reads in one repeatable
snapshot. This avoids missing a newer position inside the search radius or ranking
by stale baseline coordinates. Candidate transfer uses 32-row keyset pages; every
eligible candidate is considered before selecting nearest results. Serialized
nearest-result canonical data is bounded to 8 MiB; exceeding it refuses rather than
truncating semantic fields. Reads update only last-access and clock-floor columns
and retry complete serialization failures at most three times. They never move
baseline chunk membership or widen EDDN name admission.

The new owned PostgreSQL façade proof passed through the existing entry point:
overlay movement into/out of radius, shared detail-read geometry, concurrent change
between candidate/directory lookup, zero-stock newer than retained positive stock,
delayed replay, prices/support and outer-transaction refusal. Fixture sampled
41,811,968 allocated bytes. Five combined owned PG fixtures passed serially;
19 pure tests passed, five PG tests explicitly ignored in the pure run. Clippy with
warnings denied, formatting and diff checks passed. Evidence: commodity-facade-
snapshot.txt, commodity-facade-integrated.txt and commodity-combined.txt.

## Read-only full-source preflight in progress

After R9, the lead started the first real-source operation: one read-only streaming
preflight using the release executable built at 5e9bc46. No importer adoption,
database connection/write, checkpoint or source modification occurs. The exact
executable hash, arguments and pre-start inode/free-space evidence are recorded in
preflight-run-5e9bc46.json. Original `.part` and artifact alias still share device
16777233/inode130839277, two links, 118,495,358,976 allocated bytes counted once.
Filesystem free space before start was 237,009,330,176 bytes; this does not establish
remaining total-ceiling allowance. `nice` could not set priority in the environment;
the scanner continued. No priority reduction is claimed.

The report destination is /private/tmp/galaxy-preflight-region18-5e9bc46.json, bounded
to 16 MiB including at most 128 whole regional records and 10,000 narrow headers.
The bounded progress transcript remains an owned untracked input while running;
do not commit a moving partial transcript as final evidence. Parser/classifier/
transformation/fingerprint and exact original record witnesses bind the report.
No EOF, digest verification, unique identity count, regional storage fit or full
source completeness is claimed until the pass finishes. Preserve the finished
bounded report deliberately before temporary-file retirement. Substantial live
load and source retirement remain separate approval steps.

## Typed import storage composition

S2 focused commit c18b46f5c42b01219d38a3d3f22831129b752449 is integrated as
6c63e4d. The three explicit typed-transaction APIs now allow canonical writes and
the lead importer's database checkpoint to share an outer commit. Existing idle
connection APIs keep their refusal of outer transactions. All-new distinct index
batches group source descriptors and bulk insert; retained/repeated identities
use normal reconciliation. Input is bounded to 1024 rows/8 MiB, and source order
for duplicate records is preserved. No query projection/coverage policy changed.

The integrated owned fixture passed checkpoint/index/detail durability, outer
rollback and cancellation, replay/permutations, mixed descriptors/world/u64 keys,
retained moves, exact bounds and scalar/bulk equivalence. Sampled allocation was
101,384,192 bytes. At 1000 synthetic rows, scalar/bulk savepoint timings were
1111.56/248.39 ms, excluding outer commit/readback. These are diagnostics, not a
dump-wide forecast. Clippy with warnings denied and formatting passed. Evidence:
import-storage-integrated.txt. Actual importer recovery/EOF remains outstanding.

## R10 and application query integration

R10 inspected exact 3d960a05bdd6ec66f424ac8a7c2d6f24a60ba2bc, contracts and
transcripts. No new blocker was found in commodity geometry/snapshot/pagination or
S2 transaction/bulk/locking paths. No builds/tests/DB fixtures were independently
run. Full V1, capacity and activation remain unaccepted.

The explicit API `--galaxy-market-ledger <path>` cutover option requires existing
database/user options. Absence preserves legacy read-only behavior. The flag selects
tiered layout on new query-pool connections after an operator restart. Each new
connection audits the complete role closure and historical/additive schema; each
acquisition loads at most 64 KiB of strict ledger JSON. Missing/stale/unknown or
exhausted charges refuse queries. Ledger production/refresh is still outstanding;
this is not activation-ready and no live configuration was changed.

Explicit `galaxy-schema grant-query-reader --role` grants reads and exactly
UPDATE(last_access)/UPDATE(clock_high_water). It creates no role/credential, sets
no role default and activates nothing. Raw expired market payloads, old market-
bearing entity/chunk tables and private non-market data remain unavailable to the
query role. The inspector uses the redacted overlay view, preserving the old scoped
name/ambiguity domain without copying dump-wide names into EDDN admission.

An operator-set temp_file_limit of at most 64 MiB is required on the query role;
startup rejects unlimited sessions. Pool work_mem is 4 MiB, two connections maximum,
with existing request deadlines. The owned role fixture forced a spill and observed
PostgreSQL error 53400. This limits per-backend query temporary files, not heap/WAL
or the filesystem; overall admission still needs the complete measured ledger.

Owned role and in-process HTTP proofs passed: transitive/NOINHERIT capabilities,
column/table/raw/private/definer denial, unchanged legacy audit, schema audit as the
query role, commander/explicit centre, collector denial, zero-before-LIMIT, ledger
expiry/refresh/malformed/oversized cases, and redacted inspector behavior. Post-query
allocation samples were 41,844,736 and 41,877,504 bytes, excluding the earlier spill
peak. No Edda server was launched. Evidence: tiered-reader.txt and tiered-http.txt.
An API build exposed a non-Send SQLx raw-statement future; single-statement queries
fixed it, and the compile-time Send fixture now covers find_commodity.

Galaxy/catalog/sync Clippy passed with warnings denied. Broad API Clippy found
three pre-existing dashboard findings: collapsible_if at database.rs:89 and the
dashboard.rs candidate loop, and drain_collect at dashboard.rs:229. They remain
intact. API Clippy passed with those two lint classes allowed; no unqualified broad
lint-clean claim is made. The focused pure galaxy route test passed with two PG
tests ignored; the new owned one was separately run. The old live-cluster
TestDatabase fixture was not run.

P3 be07e15 is integrated as 6fe9536. Four pure report/allocation checks and one
synthetic owned measurement passed; sampled cluster/WAL peaks were 43,073,536 /
8,388,608 bytes. Seven detail round trips, one conversion refusal and nine market
clock deferrals are diagnostics, not capacity evidence. No real report was consumed.
M3 b57a486 is integrated as adcfa93: five tests passed, including twelve three-source
cases through the existing façade for market 4374738435, positive/zero/empty/unknown
stock, replay, worlds/aliases/raw witnesses/numeric extensions/credential exclusions.
Transport/file lifecycle wiring remains outstanding.

## Current requirement-to-test acceptance

| Requirement | Current evidence | Status / remaining work |
| --- | --- | --- |
| Identity/world/fields/extensions/provenance | Shared fixtures, R5–R7, exact first reads and alias permutations | Bounded slice demonstrated; full-source shapes unverified |
| Spatial cells/classifier | Pinned assets, boundary vectors, S1 depth20/size splits; verified preflight selected42,958,727 records | Classifier/count evidence demonstrated; uniqueness unverified |
| Exactly one committed detail authority | Domain FKs/assertions and transitions | Bounded fixtures demonstrated |
| Concurrency/rollback/cancellation | R7/S1–S4 and paused commodity lookup; actual CLI-token and task-abort importer proofs | Bounded fixtures demonstrated; retained conversion/catch-up pending |
| Dump-wide index/regional coverage | Reviewed receipt projection, S6 SQL loader and actual system/commodity/HTTP responses | Bounded end-to-end coverage demonstrated and R26 reviewed; no live import claimed |
| Import checkpoints/duplicates/EOF | P5/P6 engine: seven resume boundaries, lost UNLOGGED scratch, all-witness gate, terminal repair, CRC/JSON/EOF refusal | Bounded engine demonstrated; real throughput and regional acceptance unverified |
| One market lifecycle | M1/M2/M3 head/zero/empty/replay/age/auxiliary proofs | Backend/adapters demonstrated; transport/files pending |
| Companion observation authority | R23/R30/R35/R36/R38/R39 test-only wire/raw/index/agreement composition; bounded owner proof | Physical reservation, durable attempts, legacy adapter and production lifecycle remain open |
| Commander commodity entry point | Existing Rust façade and in-process HTTP | HTTP demonstrated; combined MCP equivalence pending |
| Retained facts/unchanged EDDN admission | Verified read/field bridge; non-commerce mapper and guarded island round trips; source resume/split regressions | R27–R31 reviewed bridge/mapping/bound progress/test-only lifecycle; commerce and operational catch-up remain pending |
| Migration/drift/grants | Fault/shape and restricted query/source-role proofs; R11/R19/R20 security refusals | Fixtures demonstrated; no live grant provisioning or cutover |
| Backup/restore/rollback after new writes | Design and historical inventory | Implementation unverified |
| Full-source accounting/uniqueness | Verified read-only EOF/SHA/CRC:203,339,502 scanned,42,958,727 selected records | One pass complete; uniqueness remains unverified; no SQL ingestion |
| Capacity/fixed ceilings | Synthetic measurements plus bounded identified real headers/details; shared ledger/consumer proofs | Sparse samples do not establish full fit; production inventory and capacity/load proposal pending |
| Regional/live-load acceptance | None | Not passed; measured approval package due |
| Source retirement | None | Separate explicit approval required |

## Independent review R11: external-schema definer blocker and response

R11 reviewed 49ddc046e407a4a60d88899394bb6300df812857 and found one P1:
market-mode routine auditing enumerated only known application namespaces.
A permitted definer in an unrelated `reporting` schema could expose expired raw
observations, while the two registered-schema audits would still pass. This was
a database capability gap, not a demonstrated HTTP exploit. The reviewer performed
immutable source/diff/contract/evidence inspection only; no tests were rerun.

Lead accepted the finding. Market mode now rejects executable SECURITY DEFINER
routines in every namespace except the PostgreSQL system namespaces pg_catalog
and information_schema. Those retain server-provided privilege checks; no new
application exception is added. Reachability still checks every transitive role,
including NOINHERIT paths. Legacy-mode policy remains unchanged.

The expanded owned fixture actually reproduced a definer returning one expired
synthetic raw snapshot while the retained-history view returned zero, and verified
that structural auditing alone still passes. Direct, PUBLIC and latent transitive
NOINHERIT execution grants each make the market capability audit refuse; revocation
restores acceptance. The in-process HTTP fixture independently proves that a new
query pool refuses the external-schema PUBLIC definer capability with HTTP 503.
No application server or live/private payload was involved.

Both scoped owned fixtures passed; post-test allocation samples were 41,844,736
and 41,877,504 bytes. Catalog Clippy with warnings denied passed; API Clippy passed
with the previously documented two baseline lint classes allowed. Formatting and
diff checks passed. Evidence: tiered-reader-r11.txt and tiered-http-r11.txt.
This response awaits independent re-review; activation and full V1 remain gated.

R12 independently reviewed exact c0fee5ca682f62416f5d3abcf5e31399482df128 and
closed R11's P1 for that scope with no new blocker. It inspected immutable sources,
fixture assertions and both transcripts, and checked the diff; no tests or database
fixtures were independently executed. Full V1/activation/load acceptance is pending.

## Atomic market/import transaction boundary

Lead added `markets::ingest_tx` to join the typed storage APIs in an outer import
transaction, sharing the existing validation, reducers and admission checks. Existing
connection-owned ingestion remains idle-only and commits only after the shared
body succeeds. Savepoint release is not a checkpoint/durability boundary. The
outer importer takes market before directory/root locks; an attempted reverse
order is refused. No schema, identity, clocks, visibility or retention changed.

The explicit owned fixture passed atomic index/detail/market/checkpoint visibility,
rollback, cancellation after nested market release and reverse-order refusal.
Sampled allocation was 41,877,504 bytes. All 31 galaxy tests (including eight owned
PostgreSQL fixtures) passed serially after the refactor, and Clippy with warnings
denied and formatting passed. Evidence: import-market-transaction.txt and
import-market-combined.txt. Import source-deferral persistence, UNLOGGED rebuild,
durable accounting/EOF and operator load controls still need implementation/proofs.

## R13 transaction-mode blocker and response

R13 reviewed 476244f1bd55f2ef91c16de87079535d202818cc and found one P2:
SET CONSTRAINTS ALL IMMEDIATE survived market savepoint release, changing unrelated
outer transaction modes. The reviewer inspected immutable implementation/contracts/
fixtures/transcripts and diff only; no builds or tests were rerun.

Lead accepted it and reused storage's rollback-only constraint probe. Validation
still checks the current transaction, but rolling back the empty inner probe
restores the caller's prior modes before releasing the market savepoint. New
regressions insert an unrelated child before its parent after successful market
ingestion, and separately prove that an explicitly immediate FK remains immediate
(error 23503 for a missing parent). Atomic commit/rollback/cancellation and lock
order assertions remain in the same fixture. It passed at 41,918,464 sampled
allocated bytes; Clippy with warnings denied, formatting and diff checks passed.
Evidence: import-market-r13.txt. Independent re-review is pending.

## S3 and P4 integrated evidence

S3 cf50c14 is integrated as a8ec79e. After directory exclusion proves all batch keys
new and distinct, the index-only bulk path bypasses spatial lookups/locks, touching
no chunk authority or membership. Retained/repeated paths keep their original
locking/reconciliation. Four integrated storage tests passed, including committing
new keys under a held existing detail-root lock and blocking/cancelling retained
keys under that same exclusion. Sampled allocation was 101,384,192 bytes, not a
peak estimate. Timings include complete ingest calls but exclude setup, adaptation,
outer BEGIN/commit, readback, allocation sampling and rollback; no forecast is made.
Evidence: storage-s3-integrated.txt.

P4 d0de8e1 is integrated as 32751c9. `galaxy-ledger` implements the frozen explicit
category/reservation and F-D-E accounting contract in WORKSTREAMS.md, reads metadata
only, deduplicates inodes across all roots, accounts physical/SQL market allocation,
WAL/tablespaces/temp/directories, and publishes bounded fresh charges atomically
under a producer lock. Other writers need not honor that lock; this is not a
coherent filesystem snapshot or quota. Unknown/unaccounted costs refuse publication.
Nine integrated tests passed, including its owned PostgreSQL fixture. Synthetic
F/D/query-temp measurements were 45,129,728 / 507,904 / 3,166,208 bytes; sampled
cluster peak was 45,125,632 bytes. Clippy with warnings denied and formatting passed.
Evidence: ledger-p4-integrated.txt. No actual source/history/live ledger was read or
published. Operational inventory, continuous refresh, old admission integration,
source importer and activation remain lead-owned work.

R14 reviewed exact 0a8f61ca26790813d1b0b24b1d4d6f0dd660c937 and found no new
actionable correctness issue in P4, S3 or the R13 fix; R13's P2 is closed. It
inspected immutable sources/contracts/transcripts and checked the diff, and ran
eight available prebuilt pure ledger tests (one PG test filtered out), without
independent SHA binding or builds. No PG tests were independently rerun.
It identified an evidence gap: the committed S3 transcript lacks the worker's
reported failing pre-change run. S owns a bounded red/green evidence follow-up
in the same checkout; do not label that control demonstrated until retained.

## Fixed legacy admission ceiling

Lead aligned the old budget guard with the independently fixed user ceiling:
236,990,713,146 bytes regardless of full-source manifest size. Source size still
controls remaining-download reservation. An anchor larger than the ceiling is
refused. Heap/TOAST/index accounting now includes edda_galaxy_v1 and edda_market
beside the legacy schema; qualified relation names distinguish them. Filesystem
inode deduplication, queue behavior, EDDN scope and field writers are unchanged.
Complete production-ledger workflow wiring remains outstanding; the old explicit
paths still must cover other relevant storage and WAL without double counting.

Nine budget tests passed, including the explicit owned database proof: smaller,
historical and larger synthetic anchors cannot raise the ceiling, near-limit
admission/overflow are checked, and all three schemas' relation costs are charged.
The database sample was 41,582,592 allocated bytes; the 118/190 GB source sizes
were reservation metadata for a one-byte synthetic file, not allocated files.
Clippy with warnings denied, formatting and diff checks passed. Evidence:
fixed-budget.txt. The initial broad filter also selected the opt-in retained-tree
benchmark, which refused for missing EDDA_BUDGET_BENCH_PATH before any walk.
That failed selection is retained as fixed-budget-initial.txt. The corrected
command excluded it; no actual filesystem benchmark or source scan was rerun.


## S3 red/green evidence closure

Integrated focused worker evidence 7ad5bb6 as f64a434. The same fixed S3 test
failed with exit 101 under pre-change storage from 16548fb (held-root timeout in
Write::root) and passed with restored cf50c14 storage, exit 0. Source/test hashes,
commands and cleanup observations are retained in s3-red-green-provenance.md and
its two transcripts. No temporary implementation change was committed. The two
sampled allocation maxima were 41,889,792 and 101,539,840 bytes, below 256 MiB;
these periodic samples are not physical peak guarantees. This closes R14's
missing runtime control evidence without changing the reviewed implementation.

## Source-run recovery extension and migration 0040

Lead owns the additive import_protocol module, IMPORT-RECOVERY.md, shared
import-recovery.json fixture and import_recovery.sql. SourceRunBinding binds the
base selection contract plus a separate stage fingerprint, compressed length,
parser implementation digest and adapter/reconciliation/codec implementation
digest. The base preflight fingerprint remains dbbae1aca0254da56cdb7225e8abff48776e4158304cd8fa140a73bf85967a31.
Raw identity accounting reuses spansh_system_key even when header adaptation fails.

The pure reducer tracks first occurrences separately from first index/detail
success, counts repeated failed IDs, attributes source refusals and rejects append
after EOF or noncontiguous ordinals. Unknown IDs do not manufacture duplicates.
Migration 0040 adds success flags to rebuildable UNLOGGED scratch and logged
ordinal/address/raw-digest/refusal witnesses. It preserves logged runs and all
canonical state, clears only incompatible scratch and refuses an active global
import lock. Registration validates historical checksums and the installed shape
before upgrading, then audits the new shape. Audit retains 0039 compatibility;
new source-engine writes require the upgraded schema. No activation/grants occur.

Demonstrated: 28 non-ignored galaxy tests pass (nine PG fixtures skipped in that
command); separately named owned recovery, migration and atomic market/index/
detail/checkpoint fixtures pass. Recovery rebuilds identical counters and flags
at all nine boundaries of eight synthetic records, proves batch rollback and
rejects changed ordinal/address/raw witnesses. Its 41,689,088 allocated-byte
sample does not include canonical ingestion; the existing transaction fixture
separately passed canonical atomicity/cancellation at 41,984,000 bytes. Upgrade
preserved old logged progress and historical migration records and refused an
active importer; its sample was 71,053,312 bytes. These remain below each owned
fixture's 256 MiB bound. Final Clippy with warnings denied, formatting and diff
checks pass. An initial test-only Clippy type-complexity finding was corrected;
its transcript is retained. Automatic review refused a broad ignored-suite
invocation before execution; only the explicitly named owned fixtures were run.

Unverified/blocked: actual source engine/checkpoint publication, persisted
tripwire enforcement (one million deferral rows / 128 MiB allocation), real crash
rather than simulated scratch truncation, combined batch root/cell exclusion,
source recovery/EOF, retained-data conversion, transport/file lifecycle, backup/
restore/cutover, real ledger integration and regional capacity. The new extension
awaits independent review before dependent engine workers; it is not a load or
full V1 acceptance claim. Evidence: import-recovery-{pure,contract-final,
migration-final,transaction,clippy}.txt. No additional user decision is requested.


## R15 and combined source-batch proof

R15 independently reviewed exact 79c3605578d8d1c1a7160a9783f9cbf7f54aa1c7:
scoped PASS, no blocking contradiction. It inspected immutable code/contracts and
evidence, verified both S3 transcript hashes and ran seven unbound prebuilt tests;
no builds or PostgreSQL tests were independently rerun. It correctly kept the
combined source-engine gate open and identified absent missing/extra-witness
regressions. Lead added the mandatory verify_rebuilt_accounting gate and SQL
regressions deleting a required ordinal and injecting an extra ordinal beyond the
checkpoint: both refuse resume. Normal nine-boundary reconstruction still passes.

Lead's new ingest_source_batch_tx reuses Write and the existing index bulk path.
It prelocks all incoming/prior/member roots before mixed/detail writes, rejects an
already entered directory/root context, preserves source order and exposes incoming
detail-write results independently of retained-detail moves. The exact owned SQL
fixture passed u64/world separation, scalar equality, first-read precision/extension
and raw-digest preservation, an observed low-root lock before a held high-root wait
despite reversed source order, cancellation, and fault after an earlier record
write. The nested savepoint rolled back both records while unrelated outer work
committed. Sampled cluster allocation: 55,394,304 bytes, below 256 MiB. This is a bounded
semantic/locking proof, not source throughput or capacity evidence.

spansh_record_with_raw_digest uses the same projection as the original value-only
adapter, preserving that legacy scope while making every domain/commerce fact from
a source record use its original complete raw digest. Its shared semantic fixture
test passes directory/full equality and all supported fact scopes. RunProgress now
has explicit market observation disposition counters separate from system records.
The source-run fingerprint includes the combined boundary and extended normative
document; the base preflight fingerprint remains unchanged. No dependent source
engine worker is released before independent review of this exact boundary.

The M transport intake audit found no observation-time world/system proof in old
CompanionSnapshot envelopes or current commander location projection. Lead accepts
that old snapshots without historical proof must defer normalization; neither
current commander XYZ nor station/system labels establish original identity. The
EDDN queue currently hashes reserialization, not original envelope bytes. Preserve
its existing scope/worker behavior while designing an explicitly scoped witness
upgrade. These are lead-owned technical integration contracts, not a new private/
public market split or an unresolved budget decision. No payloads were opened.

Final validation for the combined boundary: 29 ordinary galaxy tests passed, ten
owned PostgreSQL tests skipped in that command; the named source-batch and witness
fixtures were separately executed and passed. Witness allocation remained
41,689,088 bytes. Clippy with warnings denied, cargo fmt --all and code diff checks
passed. Evidence: source-batch-{storage,pure,clippy}.txt, source-raw-witness.txt and
import-recovery-witnesses.txt. Source batch proof is a first-write/read check, not
merely a comparison of two stored representations. Its duplicate extension
expectation explicitly includes both original observations.


R16 reviewed exact e188b1b37c4382925fc84b658dc1e900a05441c6 and permits a
bounded synthetic source-engine implementation. It found one P2: the source
wrapper's singleton 64 MiB exception delegates index-only singletons to a bulk
API with an 8 MiB limit. Writes safely refuse, but exceptional index support is
not demonstrated. Lead owns the correction; delegated synthetic index inputs
remain below 8 MiB. R16 otherwise found no gate blocker and ran the unbound
prebuilt galaxy binary (29 passed, ten ignored); no builds/PG tests were rerun.
The bounded engine brief is edda-galaxy-sync/TIERED-IMPORT.md. The lead keeps
schema, exceptional input, ledger integration, retained facts and operational
activation/capacity work; real source ingestion is not delegated or approved.


## R16 singleton and P5 fresh-market composition corrections

Lead accepts R16's P2. Oversized singleton index input now uses the existing
guarded scalar writer; ordinary index-only batches retain the unchanged 8 MiB
bulk path. A real 9 MiB original coordinate decimal underflows to finite zero,
but its complete original coordinate evidence must survive storage. With the same
fixed regression test, pre-fix code exited 101 on the delegated byte cap; corrected
code passes. See source-singleton-{red,green}.txt and provenance note for hashes,
commands, result sizes and owned fixture bounds. No new numeric budget is granted.

P5 identified a real lead contract contradiction before dependent composition:
market savepoint validation cannot precede insertion of a fresh source directory
because market observations/positions reference it. The corrected existing-API
sequence is empty market ingest (admission/clock/MARKET lock), one source storage
call, actual market ingest, then source checkpoint and outer commit. Lock order
is unchanged. Constraint probes remain rollback-only; no API/schema/constraint
weakening is introduced. The owned composition fixture explicitly reproduces the
old order's 23503 on an empty database, then passes corrected fresh-system commit
and rollback while preserving unrelated deferred/immediate constraint modes and
cancellation/reverse-order refusal. Its allocation sample is 41,984,000 bytes.
The normative source/recovery docs now specify this sequence. Worker remains on
independent streaming/recovery work until the focused committed correction lands.


P5 also identified the all-refused source batch boundary. Lead accepts zero
storage calls only when no record has an eligible index/detail write. Its
witnesses, any Seen state, counters and checkpoint still commit atomically with
fresh admission/tripwire checks. Any eligible write still requires exactly one
combined storage call. The nonempty storage API is unchanged. The normative
brief/recovery contract now require a worker all-refused-batch regression; that
engine test remains pending rather than claimed passed here.

Singleton green validation sampled 41,852,928 allocated bytes, below 256 MiB. Final
Clippy with warnings denied and formatting passed; the same immutable test failed
before the focused code change and passed afterward. Full V1/exceptional source
capacity and real-source acceptance are not inferred from this synthetic case.


R17 independently reviewed exact 0259e5d1350aada5c83e902a62f07974fd11360a:
PASS for dependent bounded synthetic engine composition, no blocking findings;
R16 singleton P2 is closed. It verified all five singleton provenance hashes and
inspected source/contracts/relationships/evidence without running tests or PG.
The cancellation portion of the existing transaction proof uses older manual-lock/
detail composition; it is not exact-sequence cancellation evidence. P5 must add
that proof and the pending all-refused-batch test. The focused correction was sent
to P5 and its composition gate released. No full V1/load/activation approval follows.


P5 terminal-publication clarification accepted by lead: exact-binding verified
terminal DB progress can repair a lagging/missing bounded file receipt without
source payload reads, scratch rebuild, canonical/market/DB-progress changes or
append. Both EOF flags and consistent columns/accounting are required; an ahead or
conflicting file still refuses. Partial EOF runs remain partial. The normative
brief/recovery extension now require this path and a final-commit/file fault test;
the worker's runtime proof remains pending until supplied.


The lead added a shared bounded ledger reader and read-only audit for terminal
receipt repair. It reuses the full existing allocation/freshness policy without
calling a write savepoint or bypassing capacity. An isolated-build owned fixture
passed the audit in a READ ONLY transaction and proved clock equality before and
after, then retained the existing fresh-system atomicity/constraint/cancellation
checks (41,984,000 allocated-byte sample). Its bounded strict wire unit test passed.
Evidence: terminal-ledger-{readonly,wire}.txt. This helper does not activate the
in-progress optional legacy ledger binding or complete operational inventory.


## Integrated bounded engine and adversarial storage work

P5 7c15a708 is integrated as bad1d67: six new command/engine files only, no parser,
queue, schema, contract or codec changes from the worker. Required dispatch and
contract ancestors were verified. Worker reports exact owned resume (8.32 s;
134,782,976 sampled allocated bytes), atomic/cancellation (5.64 s; 151,781,376) and
terminal READ ONLY/no-source-read (2.51 s; 41,984,000) proofs, each <=256 MiB/240 s,
plus three focused pure tests, CLI help and Clippy. These reports await combined
lead validation with the decoder correction. The initial broad unit selection ran
an inherited generated 10,050-header fixture outside P5's 64-record bound; no real
data was touched and its peak was unmeasured. It is recorded as a deviation, not
P5 acceptance; subsequent P5 selections were exact. Initial terminal setup also
correctly failed the auditor's idle boundary; its final proof uses session-default
READ ONLY. The importer requires role permission to suppress source-derived SQL
error/statement logging; provisioning remains lead-owned and unexecuted.

S4 ac3f6cb is integrated as 9ca65e0, with its exact cfg(test) module wiring added
by lead. Worker evidence records an actual 1,025-member split from unpacked state,
all-member/FK/bounds checks, precise first reads of nested shared fixtures, stale/
repeated moves, RR membership/detail snapshot barriers and cancellation/rollback.
The named proof passed 85.50 s, sampled 115,261,440 allocated bytes, cleaned only its
owned cluster. No runtime change was needed. Its recorded worker evidence is
s4-source-adversarial.txt and s4-source-adversarial-provenance.md. This is not a
capacity or activation claim. Combined validation remains lead-owned.


## Verified full-source preflight and integrated numeric correction

The single read-only full pass completed with parser, gzip/CRC, compressed EOF,
SHA/length and final descriptor/path identity verified. It scanned 203,339,502
records: 42,958,727 region-18 selected, 160,380,775 outside (four unclassified),
zero invalid/unlocated. All records passed the narrow directory projection;
uniqueness is unverified. Selected original object bytes: 178,139,388,200;
compressed source: 118,495,356,573; decoded stream: 620,172,171,272 bytes.
Elapsed time was 10,756,185 ms. This publishes no database coverage.

The source's two hardlinks still share dev/inode 16777233/130839277 and are charged
once (118,495,358,976 allocated bytes). The bounded report is 3,453,192 bytes,
SHA-256 a0f58abe2382834f083eea6147ea3df2f74b1049f9e4814e748273d281cfa0aa.
It is deliberately preserved under ignored .edda/tiered-v1/preflight-5e9bc46.json,
hardlinked to its temporary report; it was not copied into the original checkout.
The tracked preflight-verified-summary.json contains aggregates and identity only.
The frozen progress log stopped at its 32-entry limit and is not final accounting.

The first bounded report-driven physical proof found a real canonical-hash defect:
serde_json's in-memory typed deserializer can turn Value number 0.000007 into 7e-6.
The source-json-v1 physical string was correct; the final typed conversion changed
its spelling. The focused decoder now reconstructs typed records through bounded
JSON bytes, preserving arbitrary-precision source Values. Detail and market paths
share it. Physical format, source mapping and hash rules are unchanged. Pure and
owned-market red/green proofs are retained, with an input-to-first-read assertion.

After correction, the owned report-mode measurement passed in 138.71 s: 1,000
hash-ranked narrow headers and all 128 retained regional raw samples, first reads
plus unpack/pack/unpack equality. Sampled cluster allocation was 55,951,360 bytes;
allocated WAL files peaked at 14,680,064. The 256 MiB checks are periodic, not an
absolute quota or guaranteed transient peak. The 128 samples contain no commerce.
Their fixed-size slots excluded 156,699 larger records representing 32,458,741,075
selected source bytes. They do not characterize those systems or market capacity.
The detailed measurement and failed diagnostic are retained under preflight-physical-*.

Capacity is still unverified. Directory relations grew 499,712 allocated bytes
between 100 and 1,000 sampled headers. A purely illustrative all-unique linear
extension is about 112.9 GB for 203,339,502 records; adding the retained source and
20 GiB margin already exceeds the fixed ceiling before details/queues/WAL. This is
not an accepted forecast: uniqueness, page density and scale behavior remain
unmeasured. It prevents a fit claim from this small proof. No second source scan,
conversion, live load, source deletion or altered index scope is authorized here.

The integrated source engine's exact owned proofs pass with the decoder correction:
resume/witness gates 9.60 s (134,545,408 sampled allocated bytes), exact-sequence
atomic cancellation 6.73 s (151,781,376), terminal READ ONLY/no-source-read repair
2.66 s (41,984,000). All use generated <=64-record, <=2 MiB streams, one owned
cluster at a time, 256 MiB periodic bounds and 240 s timeout. The HTTP in-process
proof also passed in 4.01 s (41,934,848 allocated bytes), including ledger refresh/
expiry, commander/explicit-centre equivalence and external-schema definer refusal.
No application server was launched. Isolated lead build outputs prevent reuse of
another checkout's uncommitted crate metadata. Galaxy and sync Clippy passed with
warnings denied; independent review and remaining V1 acceptance are still required.


## Optional shared-ledger integration and combined proofs

Legacy sync roots can explicitly bind the shared measured ledger. Default legacy
configuration is unchanged. Bound roots require fresh full F-D-E admission instead
of adding the old partial filesystem/SQL sum, preserve stricter operator margins,
and refuse missing/malformed/unknown/expired/over-cap input. Capture requires its
DB and expires its prior admission while background refresh is pending. The two
pure strict-binding/timer tests pass; the exact owned PostgreSQL consumer proof
passes in 2.88 s (41,652,224 allocated bytes), including refresh/expiry, marker
loss, no double counting and unchanged market clock. The in-process HTTP proof
passes with the shared loader. No root was bound operationally. See
GALAXY-TIERED-V1-OPERATIONS.md for command, enforcement and residual risks.

The first shared-cache Clippy attempt failed because concurrent checkout output
metadata omitted newly integrated exports. That failure is retained as
ledger-consumer-clippy.txt and is not a passed check. Dedicated lead target/build
directories resolve the collision; final sync and galaxy Clippy pass with warnings
denied. API Clippy passes with only its previously recorded baseline exclusions
collapsible_if and drain_collect. Formatting and owned code diff checks pass.

The combined S4 fixture also passed after the numeric decoder correction: 81.04 s,
1,025 retained systems, sampled allocation 115,310,592 bytes. It exercises the real
split, first-read nested witnesses, stale/repeated moves, snapshot barriers,
cancellation and atomic commerce/checkpoint rollback. s4-source-adversarial-integrated.txt
records the isolated-build execution. Full V1/capacity acceptance remains pending.


R18 reviewed exact 3b3e018028f813b9c41c6c2b774ce89548f4c847 and found one P2:
the CLI signal path only sets Cancel, while a blocked SQL batch and EOF publication
can continue. Existing task-abort evidence does not exercise that token. Lead
accepts the finding and dispatches focused P6 in the same source worker checkout;
original cancellation semantics are unchanged. R18 otherwise found no blocker in
numeric fidelity, resume/witness/integrity/terminal paths or shared ledger consumers.
Review was immutable inspection only, no builds/tests/fixtures/source access. Full
source-engine release is held pending token-path correction and independent review.


## R18 correction and source role preparation

P6 e59e0940 integrates as f75f3ae. Actual CLI cancellation now races only the
invocation's dedicated connection establishment/SQL future, drops its reader and
hard-closes that socket without queuing cleanup SQL behind a blocked statement.
Checks surround batch/EOF/terminal publication; commit-won progress remains DB
authority for recovery. Reader teardown has a separate private stop token so an
ordinary failure retains its cause. The exact named token proof passes in the
lead isolated build: 3.15 s, sampled allocation 71,843,840 bytes. It keeps MARKET
held until after client cancellation returns, preserves ordinal3 and then proves
idempotent resume. Server-side disconnect/session-lock cleanup may wait for the
blocked statement to unwind; no backend cancellation/other-process action occurs.
The worker reported a meaningful pre-fix red, but retained no log or immutable
pre-fix source/test hashes; it is a worker report, not a preserved red transcript.
The lead's green transcript is source-engine-token-integrated.txt. Independent
re-review remains required; prior task-abort proofs are not relabeled token tests.

Lead-owned ACCESS.md and compiled grant/audit helpers prepare a dedicated source
writer without superuser on PostgreSQL15+. An actual restricted fixture connection
successfully suppresses source SQL logging, audits schemas, writes a fresh combined
source/market transaction and reads it. Private/outside columns, migration and
conversion writes, CREATE, role membership, external definer execution, dangerous
parameter grants and delegation refuse. The final owned fixture passes 0.76 s,
42,008,576 sampled allocated bytes; repeated grants preserve structural audit.
No actual role/grant/server was changed. Public query credentials are not reused.
Operator commands are documented separately; source capacity/activation remain open.


The actual P5/P6 engine also passes under that dedicated restricted role, beyond
isolated backend grant checks. The exact source_engine_restricted_role_resume_and_terminal
proof writes a three-record prefix, loses only rebuildable scratch, resumes to the
shared eight-record accounting and first-read provenance expectations, then repairs
a terminal receipt with session-default READ ONLY. It passes 1.42 s, sampled
42,057,728 allocated bytes with 256 MiB/240 s bounds; no owner bypass is used by
the engine connection. Owner access only provisions the fixture and verifies data.


R19 reviewed428eebd and accepted the R18 cancellation correction within scope.
It found two P2s in source grants: column-level writes bypassed the protected
migration/conversion check, and database CREATE bypassed schema CREATE checks.
Lead accepts both. The same new regression fails before the fix (all22 capability
checks accepted) and passes after it (all22 refused), including real restricted
UPDATE and CREATE SCHEMA demonstrations in the owned fixture. Protected checks
now include INSERT/UPDATE/REFERENCES at column level on all three relations;
database CREATE includes effective PUBLIC grants. Evidence and immutable hashes
are recorded in import-writer-r19-provenance.md. Source grants also explicitly
provision/check CONNECT rather than relying on the database's default PUBLIC ACL.
No real grants changed; independent re-review remains required.


R20 accepted the two original R19 corrections but found one remaining P2:
database CONNECT WITH GRANT OPTION was absent from the no-delegation audit.
Lead accepts it. A fixed new owned test demonstrates actual restricted delegation
on a PUBLIC-closed fixture database; audit/provisioning both wrongly accept before
the correction and refuse afterward. The unchanged test/runtime hashes and logs
are in import-writer-r20-provenance.md. The no-delegation inventory now includes
pg_database.datacl. All22 R19 cases remain green, final allocated sample42,008,576B.
R19 cancellation acceptance is unchanged. Independent re-review is still required.
No real database ACL changed. Current free Data-volume space after removing only
the lead's owned compiler incremental cache is222,400,000KiB; this is filesystem
availability, not remaining capacity under the fixed overall accounting ceiling.


R21 independently reviewed exact11d93458edd1da4cad234614f2155fdc46034dc6:
scoped PASS for database delegation refusal; no remaining R20 blocker. It checked
immutable source/test/provenance hashes and fixture logic, without builds/tests/
fixtures or source/private reads. Source-role and cancellation corrections now
have scoped review passes; no load, activation or full V1 acceptance follows.

S5's bounded backup intake recommends reusing runtime backup's endpoint/file/role/
subprocess controls, with Pythonformat2 and runtimeformat6 components sharing one
exported snapshot. Market and galaxy/core archives need separate attributable
storage, one atomic SQL restore, empty rebuilt Seen/lease, closed/inert restored
roles and postrestore audits. Lead still owns a compiled manifest, reservation/
freshness protocol, role inventory and publication gate; no backup worker has
started implementing those decisions. Existing formats are unchanged.

M4's bounded intake proposes a private v2 wrapper around the unchanged v1 snapshot,
with journal references rather than claimed world/location. Lead added compilable
wire types and an independently hashed shared fixture in edda-journal-protocol.
No route/collector consumes them yet. Original v1 bytes/clocks and full unsigned
IDs/sequences remain. Wire validity is explicitly not observation authority.
Server mappings/private-prefix verification, file/outcome lifecycle and rollout
remain gated; see COMPANION-CONTEXT.md. Primary historical Frontier manual and
EDMC documentation were inspected without any game/private payload. No current
commander position is used to infer a market's original location.


Final additive wire validation:10 pure edda-journal-protocol tests pass (eight new
context cases and two existing journal identity cases), Clippy with warnings denied
and cargo fmt --all checks pass. No runtime consumer was switched. The protocol
reuses the private journal's full u64 sequence domain (its SQL mirror uses
numeric20), rather than imposing a signed-bigint restriction. Shared fixture
expectations explicitly say transport-valid does not establish normalized authority.
The next independent gate is wire-only; complete server verifier and file lifecycle
contracts still block dependent companion implementation. Base preflight semantics
and fingerprint inputs are untouched, so no repeated full-source pass is required
by this additive private-wire work.


R22 reviewed exact5c95127 and found one P2: attachment metadata bounds followed
snapshot/identity parsing. Lead accepts it. The same instrumented public-path
regression first observes both validators decoding identity for a16,385-character
stream ID and fails; after correction both refuse without entering identity decode,
while a positive fixture still decodes. Metadata field/encoded-size admission now
precedes all raw parsing, using a nonallocating bounded writer. All11 pure protocol
tests pass. The original wire and consumers remain unchanged. Red control delta,
base/source/test hashes, commands and logs are retained in companion-context-r22-*
(the exact red patch is encoded as a JSON string for reproducibility). Independent
wire re-review remains required; semantic verifier/lifecycle gate is still open.


R23 independently reviewed exact7a0c575b3bfc519ee99fd52fc0a2b745273aac09:
scoped wire PASS. Metadata precedes raw parsing in both public paths; encoded-size
writer retains no output. It reconstructed the red delta in memory and verified
all source/test/patch hashes plus the synthetic raw fixture digest. Validation was
immutable inspection/hash reconstruction, not builds/test execution. Semantic
verification, transport/file lifecycle and backup rollout remain open.

Lead query integration found durable import receipts still have Unknown response
placeholders. New COVERAGE.md, compiled test-only coverage helpers and independent
fixtures define explicit/unambiguous world-scoped receipt selection, hash/column/
EOF/accounting/witness integrity, exact software compatibility and separate index/
regional detail statuses. Unknown remains distinct from measured zero; unsupported
software cannot claim completeness. Counts stay source-run records/identities,
not table totals or market coverage. Query metadata must share the request snapshot.
Four focused pure tests pass; Clippy and formatting pass. S6 SQL assignment is
prepared but no dependent worker is released before independent review. No runtime
reader, GUC, source fingerprint or verified preflight input was changed.

R24 reviewed exact5bf91d4 and blocked S6: generic Accounting validation permits
independent stages, so it did not conserve combined source outcomes. Lead accepts
the finding. A new shared source-specific validator checks index successes/refusals
against scanned records, detail successes/refusals against selected records,
failure attribution, first-known identities and the SQL ordinal domain. Generic
staged accounting is unchanged. Query projection and source progress save/load
reuse it; unsupported software is identified before current outcome interpretation.
No source/base/stage/parser/adapter fingerprint input changed.

The independent seven-case pure regression fails against the old projection and
passes with the shared validator. A separate owned two-record terminal-repair
regression proves the old loader would publish an impossible receipt when its
derived file is missing; the corrected loader refuses without changing canonical
state, progress, market clock or the absent file. Restoring the original valid
metadata permits terminal repair without reading source payloads. An earlier
control left a same-ordinal file present and was already refused by file consistency;
that passing control is retained and is not counted as red evidence. Exact commands,
source/test hashes, logs and bounded resource samples are retained in the R24 and
source-outcomes evidence. S6 remains held until independent re-review of the fix.

R25 scoped PASS at exact969e8d4a3764fe73c5bfa4e67b24873e9d834ac0 closes R24
and releases bounded S6 SQL-loader development. The reviewer independently ran
six coverage and two outcome pure tests from the existing binary, verified all20
fingerprint inputs against both revisions and reconstructed the red test delta.
Its executable SHA was2cb4051aeb4e102fafb04c4f99b22d38c08bb6dee5af6896568bbdbe09fba51b;
compilation-to-commit binding was not independently established. PostgreSQL/Clippy/
fmt results remain lead evidence. Lead reruns passed resume8.44s/134,782,976 sampled
allocated bytes, terminal repair2.36s/41,984,000 and restricted-role recovery1.41s/
42,057,728. Every owned fixture remained under its periodic256MiB/240s bound.
S6 still owes SQL corruption/snapshot/byte-limit/READ ONLY/restricted-role tests;
lead owns runtime wiring and cross-entry-point validation. No live operation is
authorized by this scoped gate.

S6 delivered loader2c6a1f1 and proofs f63a1e2, integrated as be5846d and2f57022.
It consumes the existing request transaction, validates isolation, bounds metadata
by UTF-8 bytes, applies explicit/unambiguous world selection and shared receipt
validation, and performs SELECT only. No schema or grants changed. Lead connected
SystemRead and the commodity response's private page inside their existing owned
transactions. The public Vec-returning commodity backend still uses that one
resolver; it discards only the coverage metadata at its compatibility boundary.

Combined validation passed six exact owned PostgreSQL fixtures, sequentially:
S6 integrity/roles1.86s (41,910,272 allocated bytes), byte limits0.76s (41,689,088),
actual request snapshots0.96s (41,951,232 sampled peak), source-to-facades1.67s
(41,984,000 sampled peak), seven-boundary source recovery9.14s (134,422,528 sampled
peak), and in-process HTTP4.18s (41,967,616 allocated bytes). New request fixtures
use three/two synthetic source records; the existing resume fixture uses eight.
Periodic bounds are not absolute transient peaks. No application server started.

The system reader pauses after lookup while a real source-order transaction
publishes changed details and progress: the old request sees old data/counts and
the next sees new data/counts. The commodity proof observes its source writer
waiting on MARKET, returns the old consistent page, then verifies the new page
after the writer commits. The real bounded engine proves partial-prefix and
complete-artifact metadata through typed and existing system/commodity facades.
HTTP proves Unknown for unreceipted direct writes, then index-complete/details-
partial metadata from controlled receipts through both commander and explicit
centres. Controlled HTTP receipts are not claimed as source EOF evidence. Market
coverage remains partial in every case; an indexed-only system gets no invented
detail tree.

Default galaxy library tests:40 passed,16 ignored. Those ignored cases are not
counted as passed; named proofs above were selected explicitly. Strict galaxy and
source-bin Clippy passed. API Clippy passed with only its two recorded baseline
exclusions; formatting and diff checks passed. Provenance binds code, test binaries,
commands and logs, and confirms all20 fingerprint inputs unchanged. The initial
no-run build needed the existing tempfile3 dev dependency for the reused footprint
helper; that build correction is recorded, not red/green behavior evidence. Only
the lead's owned idle incremental cache was reclaimed; binaries and logs remain.
Independent integrated coverage review remains required. Companion semantic/file
lifecycle, retained conversion, coherent backup, capacity and cutover are unfinished.

R26 scoped PASS at exact977697f9e8bfddf871a4e4a0d062655a7ec3b341 closes the
integrated query-coverage review. No actionable blocker was found in selection,
bounded metadata, compatibility, integrity or request snapshot composition. The
reviewer independently checked13 code/test hashes,10 evidence logs,three binaries,
all20 unchanged fingerprint inputs and ancestry, and ran eight exact prebuilt pure
tests. Binary compilation-to-commit binding was not independently established;
PostgreSQL/build/Clippy/fmt results remain lead evidence. Retained conversion,
companion semantic/lifecycle work, coherent backups, capacity and operator cutover
remain unfinished. This scoped pass authorizes no live operation.

Focused P7 read-only conversion intake confirmed the reusable boundary is the
unoverlaid expanded legacy Record, not old query projections or a fresh Spansh
clock mapping. Its checkout stayed clean at e59e0940. Legacy keyed stamp paths
differ from array pointers; unstamped containers and independently stitched
commerce leaves require explicit treatment. No private/source payload was read.

Lead added a compiled read/field-evidence contract prototype, LEGACY-CONVERSION.md
and a shared synthetic fixture with independent Python witness hashes. The joined
RR/serializable read verifies a bounded single gzip member, CRC/EOF, exact decoded
chunk SHA, lengths/count/ordinal/identities and lossless current stamp-envelope
expansion. Field evidence verifies actual-pointer versus identity-keyed-stamp
agreement, uses each retained winning clock/source and preserves the year-1 unknown
sentinel. Stable legacy witnesses exclude chunk/ordinal/array position; no source
label is promoted to verified artifact identity. The support path names the legacy
stamp map explicitly. A full canonical mapper and commerce/relationship decisions
are still separate work; this prototype is compiled only under tests.

Four pure tests pass. The owned two-baseline/one-overlay SQL proof passes in0.78s,
sampled allocated peak41,730,048 bytes: old and new snapshots retain consistent
reference/value/stamp triples, while the old query projection separately sees a
newer overlay name. Query request regression passes in0.96s with41,951,232 sampled
bytes. Both use one owned256MiB/180s fixture at a time. Strict Clippy/fmt/diff pass.
Initial fixture setup used a Rust float literal instead of an original JSON token,
and an initial helper path was wrong; both were corrected before final evidence.
Initial Clippy rejected a duplicate monitor module; one shared test-only monitor
now serves both proofs, and its failed log remains retained. No runtime baseline
function changed: only test wiring was appended. All20 source fingerprint inputs
remain unchanged. No conversion, schema change, server action or retirement ran.

R27 scoped PASS at exactf0d2c581870dfc6e237a77cf0213880b6e2860bf closes the
read/field-evidence boundary review. The reviewer verified ancestry,seven source
hashes,five logs,one binary,all20 unchanged fingerprint inputs,original runtime
prefix and both independent witness hashes, and ran four prebuilt pure tests.
PostgreSQL/build/Clippy/fmt remain lead evidence; independent compilation-to-commit
binding was not established. No runtime consumer changed. This permits lead work
against the bridge; full canonical mappings/commerce/relationships still need their
executable fixtures before delegated converter work or operational use.

Lead added the next compiled non-commerce legacy mapper and LEGACY-MAPPINGS.md.
It maps retained field stamps into the existing canonical types, preserves raw
identity/clock/unknown fields in focused extensions, normalizes materials with
separate spelling evidence, merges explicit body aliases and preserves original
parent lineage with unknown relationship time. A private immutable Ready packet
couples the canonical input and old reference. Recognized commerce defers the
whole record with that reference; no payload is hidden or silently discarded,
and no conversion marker advances. This temporary boundary still blocks final
commercial conversion/cutover acceptance.

The first storage attempt correctly demonstrated ordinary source admission does
not admit new outside-region details. Lead retained that behavior and added a
separate guarded, test-only retained admission. Existing production writers keep the Region18 admission policy, including
retention of existing members; the conversion guard requires the old reference/exclusion, MARKET,
repeatable snapshot and no earlier directory/root lock. The fixture acquires old
session exclusion before BEGIN, so reference checks use a fresh snapshot. No source
selection, EDDN scope, schema or grants changed. Initial regional-path failure is
retained as diagnostic evidence, not a matched red/green production bug claim.

S7's read-only migration intake confirms conversion_progress lacks a contract
binding. Lead accepts a nullable checked32-byte per-row digest via a future additive
0041, with strict current fingerprint/reference/membership skip eligibility. NULL
or incompatible rows cannot skip. Registration must apply39→40→41 sequentially,
preserve old checksums/shapes, audit the exact41 delta, explicitly retain40/41 source
coverage compatibility and keep legacy-presence semantics separate. Source-import
credentials remain denied raw legacy access/progress mutation. The descriptor,
registration, wait/snapshot proof and operational wrapper remain gated; this proof
intentionally writes no conversion_progress row and claims no completed conversion.

Four mapper pure tests pass. The actual old-store→bridge→mapper→packed/unpacked
proof passes in0.75s with42,057,728 sampled allocated bytes, including rollback,
independent field times, first-read equality, unchanged old authority, newer overlay
and canonical winners, regional admission and retained guard refusals. Exact source
resume and the existing1,025-member split proof also pass after the admission
refactor; the latter takes77.54s with115,253,248 sampled bytes. Strict galaxy/source
Clippy and formatting pass. Initial fixture ID-string assumption and map/slice
syntax mistakes were corrected to match the numeric-only legacy parser; initial
test-only clone lint remains retained. No full-suite or real-data capacity claim.
All20 source/base/stage fingerprint inputs remain unchanged; no source scan ran.

R28 scoped PASS at exact4757c1d629cd4fcd7e5d133e5cca0903b6ccbbb6 closes
the non-commerce mapper/guarded-admission review. The reviewer verified ancestry,
seven source hashes,eight logs,two prebuilt binaries,all20 fingerprint inputs and
unchanged0036–0040, and ran four exact prebuilt pure mapper tests successfully.
Compilation-to-commit binding was not independently established; SQL/build/Clippy/
formatting remain lead evidence. Operational conversion, commerce composites,
version-bound progress/session lifecycle, coherent backup, capacity and cutover
remain open. This does not release operational converter workers or any live load.

Lead added the compiled retained-conversion descriptor/pure skip contract in
LEGACY-PROGRESS.md and additive0041, without an operational converter. The digest
binds the non-commerce policy, mapper/read bridge/legacy codecs, canonical contract,
reconciliation, retained admission, physical codec and separate progress SQL.
NULL/old bindings force revalidation. Current binding, matching verified reference
and target membership are all required to skip; missing source never deletes facts.
The implementation remains test-only until its lifecycle consumer is reviewed.

Registration now applies39→40→41 sequentially, checking each predecessor. 0041's
exact nullable32-byte column/check delta is normalized back to saved40 shape; old
ledger/checksum/shape rows remain unchanged. Owned SQL tests cover40→41,
idempotence, source/old-writer try-exclusion refusal, mid-DDL failure and actual task
cancellation rollback, preserved NULL rows, invalid lengths and forged latest-shape
attempts with column-default/check drift. Existing39/fresh-registration proof also
passes. No live migration was executed; operator quiescence/capacity/cutover remain
separate steps. Source-role tests refuse INSERT/UPDATE/REFERENCES on the new column;
no source credentials gained baseline/progress access. Coverage explicitly accepts
40/41 with40 present and retains the existing NULL-progress legacy-presence meaning.

The owned snapshot-order negative control truly waits for the old exclusion from
inside RR, then observes the stale reference after the writer committed. The
positive path acquires its old session exclusion while idle before BEGIN and sees
the new reference. This proves the ordering contract, not a complete converter's
cleanup/skip/checkpoint implementation. Atomic bound progress/detail publication,
compaction revalidation, deferred-commerce markers and an operational cancellation
boundary remain required in the later bounded lifecycle worker. Existing source
resume passes against41; all20 source fingerprint inputs and0036–0040 remain fixed.
Initial sandbox initdb refusal, missing synthetic FK setup, a test-only equality
compile error and a zero-test filter selection are retained as diagnostics; none
are passing acceptance evidence. No new source scan or capacity forecast was made.

R29 scoped PASS at exact4046c586ba3fe5564df70822b6c57041d30a27b7 releases
bounded synthetic dedicated-connection lifecycle implementation against the reviewed
binding/0041 contract. Reviewer verified13source/15log/twobinary hashes,20 unchanged
fingerprint inputs,five historical migrations, reconstructed base/binding digests,
and independently ran the two exact prebuilt pure selections successfully. No
independent compilation or PG execution; SQL/Clippy/format remain lead evidence.
This pass does not establish atomic lifecycle publication or release a real command.

Lead added a test-only private semantic candidate kernel for a single header-to-
Market segment. It checks wire/raw binding, same-file byte/sequence continuity,
reviewed version/world policy, original normalized clock equality and an explicit
matching Docked/docked-Location station anchor. Travel, unknown events, session/
world uncertainty, malformed identity and conflicting addresses cannot manufacture
location. Current commander position and labels are unused. Candidate is not
serializable and cannot authorize normalization; authenticated retained authority,
complete indexed competing-candidate enumeration and receipt/file lifecycle remain
open. No new route/collector/market query behavior is activated. Historical Frontier
v34 and EDMC source facts are linked with their limits; no game/private payload read.

R30 scoped PASS at65fd9dd51b3adb3383e9365b56e5b903acfdef89 approves the bounded
single-segment candidate kernel only. Reviewer verified ancestry,6source/3log/
binary hashes,20 unchanged inputs and independent fixture hashes/offsets, and ran
six exact prebuilt pure tests successfully. No independent build/PG/Clippy/fmt.
Compilation-to-commit attestation remains limited. The authority/enumeration and
route/collector/file/backup gates remain OPEN; Candidate never authorizes promotion.

P8 lifecycle worker delivered78eeeb94858da60b3e9e90a7449fd1fc9b7ea2a5,
integrated dependency-first as7c835c25c0fc089f2b6f1af0ce2bc752689ce872.
Lead applied only the approved cfg(test) module wiring. Dedicated owned connection
validates idle/unlocked/Live, suppresses payload logging, audits41 and strict fresh
allocation, then acquires the old SESSION exclusion before BEGIN RR. Current
binding/reference/membership decides skip; NULL/old rows force verified mapping.
Ready detail reconciliation and bound progress publish in one outer commit. Missing
source/commerce deferral preserve authority/progress/clock. Token cancellation races
SQL and closes only the owned socket; commit-won errors retain DB truth for retry.

Lead rebuilt and ran both exact owned fixtures sequentially: binding/admission
1.85s with42,000,384 sampled allocated bytes, atomic/token/taskabort/commit-race
1.06s with41,967,616. Both use256MiB20ms periodic/240s bounds and synthetic<=64
records/2MiB artifacts. Strict all-target galaxy Clippy, fmt and diff pass. Worker
source/test/wiring hashes match integration;20 source inputs and0036–0040 unchanged.
Its true-wait snapshot control is retained worker evidence, not rerun in this
integration. Initial restored-membership expectation failure is a fixture diagnostic,
not a production red/green claim. Independent integrated lifecycle review is next.
No operational converter, full commerce, coherent backup, capacity/cutover, live
load/activation or source retirement acceptance is claimed.

R31 scoped PASS at4d043209c78e3bd4872121893477f829cd1b1ffa approves the
integrated test-only retained lifecycle. Reviewer compared ancestry/worker/cherry-
pick/frozen sources, verified4source/20fingerprint/5historicalmigration/3leadlog/
10workerwrapper+raw/wiring/twobinary hashes, and ran two exact prebuilt pure tests
successfully. Dispatch-to-review diff check passed and checkout stayed clean.
Independent compilation/PG execution were not performed; the two integrated SQL
transcripts and snapshot control/Clippy/fmt remain inspected lead/worker evidence.
The composition can support later operator-command work after remaining contracts;
no real conversion, activation, normalization or full capacity acceptance follows.

Next authority reuse audit targets the actual edda_commander::OnlineArchive verified
processed-page/tick ports already used by SQL API construction secondary state,
and the legacy API's existing raw archive index. The optional edda-private-journal
mirror is not assumed to be the active application authority. Any new candidate
index must bind the existing authority/generation/fence and account its retained
market metadata; source facts never enter a redundant unaudited mirror by default.

M5 and S8 read-only findings are retained under docs/evidence/galaxy-tiered-v1/
legacy-commerce-m5.md and context-authority-s8.md. Lead accepts active application
OnlineArchive/legacy Store reuse; no redundant private mirror. Full authority/index
contracts still need scoped epochs, all-key candidate enumeration, uncertainty and
accounted bounded page/cursor publication. Atomic legacy entity markets have useful
independent field clocks, but neither labels/current position nor batch hashes prove
historical location. Whole-record commercial deferral remains until verified
location, stale-inventory barriers and durable rollback references/pins are frozen.
New metadata counts in1GiB; no new archive/budget exception or grant is authorized.

Lead compiled a bounded atomic-entity-market read bridge (LEGACY-ATOMIC-MARKET.md),
without promotion or location inference. It reuses actual provenance expansion/
compression, requires lossless dictionary round trip, selects the market exception
stamp, preserves original legacy clock/hash/source and independently seals retained
field state. Unrelated name/position changes do not refresh it. Reader never joins
current location or substitutes evidence's batch-maximum clock. Year1 remains unknown,
zero/empty/null differ, and malformed/oversized evidence refuses without writes.

Two pure tests and one owned snapshot/byte-limit/world proof pass. The latter takes
0.78s with41,648,128 sampled allocated bytes under256MiB20ms/120s bounds; it compares
actual old-writer field time with a different batch evidence maximum and observes
old/new atomic snapshots, empty/null and separate worlds. No new market observation
is created. Exact SQL transfer limits are tested, with server materialization limits
explicitly distinguished. Initial Value array-repeat compile typo is retained as
non-passing diagnostic evidence. Strict galaxy all-target Clippy/fmt/diff pass.

S9's read-only intake identified the P3 helper's1000-return clamp. Lead added a
compiled headers-only mode returning<=10000 headers and no whole values, retaining
shared metadata/statistics/rank/digest/slot checks. It explicitly does not reparse
unused whole bodies or re-establish their header/region correspondence; S9must
authenticate the exact retained report SHA. P3default behavior stays unchanged:
three old pure regressions plus the new mode test pass. Strict helper-target Clippy
passes. The committed S9brief bounds synthetic/actual modes, one owned256MiB/240s
fixture, observed-only output and fixed scopes; actual10000-header measurement has
NOT run. It cannot silently narrow the dump-wide decision or claim storage fit.
All20 source inputs and0036–0040 remain unchanged. Independent review is next.

R32 scoped PASS at2d583269a3fe1d32aeef83d17ba7e10e1a6bc65a closes the atomic
reader and S9helper/resource-brief gates separately. Reviewer verified ancestry,
8source/6log/20unchangedinput/5historicalmigration/twostablebinary hashes and the
independent Python field seal, and ran all six exact prebuilt pure selections
successfully. Frozen diff and before/after clean status passed. No independent
compilation/PG/Clippy/fmt; their retained results remain lead evidence and binary
identity is not compiler-to-commit attestation. No location/promotion or fullcommerce
release follows. S9may now implement the bounded measurement, not claim its future
results accepted. Actual retained report measurement and capacity remain unverified.

S9 merge escalation resolved by lead: use exact dispatchd86fb050 versions of
coverage_io.rs and coverage_io_tests.rs for substantive add/add conflicts with the
worker's old S6 versions. These already implement reviewed40/41 support and named
conversion-progress inserts; the older40-only behavior is not retained. Worker
keeps its focused history and the verified saved old wiring patch. No new coverage
policy, schema or implementation assumption is introduced by this resolution.


S9 worker32773b50741bc5b6da0fa3be8b437ce0ed03cf37 is integrated as
ac414175388d04c51e7fbc924f82cbdbbb7da69b with unchanged shared helpers. Both
worker exact fixtures pass: synthetic1000 records/997 identities with replay and
conflicting repeats; authenticated retained-report10000/10000 identities. Every
distinct identity is read through the actual facade at100/1000/10000 checkpoints;
no details or market observations are created. Worker allocation including all
focus heap/TOAST/indexes is204800/712704/7331840 bytes. Sampled cluster peak is
56270848 bytes, not an absolute peak. Lead rebuilt and reran the exact actual proof:
8.61s fixture time, 10000 identities, allocation204800/720896/7274496 bytes, cleanup
confirmed. Physical index variation is retained honestly. Strict focused Clippy
passes. Full worker aggregates plus bounded lead duplicate receipt total59294 bytes,
below64KiB; duplicate lead stdout is hashed, not retained in full. These authenticate
the pinned report measurements only; no fresh source scan, representativeness,
capacity forecast, scope change, storage-fit or live-load acceptance follows.

Lead added a test-only companion key/uncertainty contract. Keys contain MarketID
and lossless original instant, never world/system filters. Malformed or incomplete
keys retain wildcard uncertainty; only fixed reviewed non-Market kinds can be
excluded. Full input remains in existing authority. Four pure tests plus all six
R30 candidate regressions pass; focused API Clippy passes with only the established
collapsible_if/drain_collect baseline exceptions. Root-object framing is explicit,
including valid-looking array and null-duplicate regressions. No authority cache,
backend adapter, enrollment certification, reservation amount, route/collector or
normalization behavior is implemented. All20 source fingerprint inputs remain
unchanged. Complete indexed selection and accounted lifecycle remain OPEN. Exact
independent review of both bounded gates is next.


R33 scoped PASS at2b5bac403d537e8148d7f87d4a87398a8ce663cb closes the
integrated S9 measurement and companion key/uncertainty gates separately. Reviewer
verified24source/6log/20unchangedinput/3binary hashes and preserved helpers,
coverage40/41, historical migrations and R31 lifecycle. Four exact key and six exact
candidate tests passed independently on the stable verified binary. PG/build/
Clippy/fmt remain inspected evidence, with no independent compilation-to-SHA
attestation. Two worker raw transcripts retain nonblocking EOF blank lines. No
actual report/source/private payload was opened by review. Complete authority,
index/accounting/scheduling, receipts/files/backups, commerce conversion, capacity
and cutover remain OPEN.

Lead added the versioned PROCESSED-READ.md boundary to the existing OnlineArchive.
The three new Rust methods capture an opaque private processed-prefix fence and
return a checked page or selected record using the unchanged established locator/
artifact verifier. Scope includes enrollment/profile, SQL authority/generation,
physical root/lock, database/backend and backend/server-start metadata. Only an
idle already-owning Ingest connection is accepted; reads do not acquire a new
session lock or write canonical/receipt/progress state. An older fence clips newer
records; changed live scope during retrieval refuses. No new SQL/grant/schema,
second raw store, route/collector or application caller is introduced.

Exact three-record owned proof passes in0.78s: empty/old/new/unprocessed fences,
full unsigned selection limits, fresh slot/artifact tamper detection, borrowed and
outer-RR refusal, old-fence/new-backend refusal, default READ ONLY restricted login,
raw-table denial, and an actual held-table-lock authority-change race. Final check
rejects the mixed authority, then exact restored bytes read successfully. Sampled
allocation41132032 bytes under256MiB20ms/120s cooperative bounds; owned cleanup
confirmed. Strict commander all-target Clippy, fmt and diff pass. Initial missing
optional-profile fixture setup failed and is retained as a diagnostic, not a red
control. Existing OnlineArchive runtime is byte-identical after removing the three
additive child-module/export lines;20 source inputs and0036–0041 are unchanged.
Compiled methods have no application consumer. Independent review is next; this
boundary alone does not establish candidate enumeration, charged reservations,
legacy Store equivalence, original-file context, receipt lifecycle or normalization.


R34 found one P2 at a77d032bb9e952f5c4524535fd92c5f4d8bc4d7a: a retained
fence survived closing/reopening the archive on the same PostgreSQL connection.
The backend/authority scope was unchanged. Lead accepts the finding. A fixed
regression against exactly the frozen runtime reproduced all four invalid outcomes:
same_authority=true, stale page accepted, stale selected record accepted, and stale
empty-prefix page accepted. Exit101 is retained with pre-execution source/test
hashes and exact lossless output, not merely inspection-derived red evidence.

Each successful OnlineArchive open now creates one private reference-counted
incarnation. Captured fences retain that allocation and compare its identity;
while any old fence exists its allocation cannot be reused by a new open. No
serialized identifier, durable generation, SQL/grant/migration or caller setting
is added. The identical regression now passes, including fresh-fence exact readback
and every prior raw/scope/readonly/race assertion. Red and green each take1.01s;
sampled allocation41103360/41132032 bytes, owned cleanup confirmed, under the same
256MiB20ms/120s/three-record bounds. Strict commander all-target Clippy/fmt/diff pass.
Evidence wrappers/input hashes/stable green binary are retained under processed-
read-r34. No independent compiler-to-SHA attestation or retained red binary is
claimed. The prior historical online-code comparison now permits only the three
module/export lines plus the new field and initializer; all old methods otherwise
remain byte-identical. All20 source fingerprint inputs remain unchanged.
Independent re-review is required before this raw-read gate can pass. Complete
context/index/accounting/consumer/receipt/file/backup/capacity work is still OPEN.


R35 scoped PASS atd51e964c57102f6483b534657d20d9d5948a838f closes R34's
same-session archive reopening P2. Reviewer verified per-open Arc identity/lifetime,
ancestry, source/input/wrapper/raw-log/green-binary hashes, exact red reconstruction
as parent runtime plus the same regression, unchanged20 inputs and0036–0041, old
method preservation and clean diff/inventories. Read-only review ran no tests,
builds, PG or services; no red binary/compiler-to-SHA attestation exists. The raw
boundary now supports further bounded composition, not normalization or activation.

Lead implemented a test-only bounded context index over those actual checked pages
(MARKET-CONTEXT-INDEX.md). Fixed-size slots preserve exact key/pattern, event hash
and full-segment hints; all intervening records drive continuity. Two-pass page
admission publishes slots/cursor together, page skips/replay refuse, and capacity
or scope loss invalidates completeness. Selection itself checks live raw authority,
filters only by the immutable original fence and bounds examined/matching slots;
no world/system filter, truncation or age pruning exists. Matching uncertainty or
missing full-segment evidence blocks output. Enumerations retain the exact fence
and remain metadata, not VerifiedMarketContext. Historical at_prefix can only
narrow a checked extent, supporting delayed attempts without widening/reviving
old authority. No index raw mirror/second market store/LRU or application consumer.

Two new pure tests and ten existing key/candidate regressions pass. Actual checked
archive pages, split/whole equivalence, skipped-prefix/partial Building, capacity
rollback/invalidation and exact logical guard, unknown-clock/time/global patterns,
delayed old-fence isolation, same-session reopen/rebuild and fresh raw segments
are demonstrated by one14-record owned fixture. Both matching events remain:
R30 returns Live/903847364995 and Legacy/222, so selecting a favorable attachment
cannot make them agree. This demonstrates enumeration and existing semantic calls,
not a final all-agree verifier or normalization. The final fixture passes1.54s,
sampled allocated41447424/logical41017761 bytes. Separate three-record raw-prefix
and R35 regression proof passes1.15s, sampled41132032 bytes. Both are sequential
owned256MiB20ms/120s fixtures, <=64records/2MiB artifacts, cleanup confirmed.

Strict commander Clippy and focused API Clippy (only the established two baseline
exceptions), fmt and diff pass. Initial unused import and chunks_exact lint are
retained diagnostics, not red/green production controls. Evidence is22698 bytes
before final name-list metadata; all20 source inputs and0036–0041 unchanged.
New index/keys fingerprints deliberately evolve private-cache semantics only.
Its logical8192-byte fixture guard is NOT physical/allocation admission or an
approved sub-pool: borrowed fence/allocator/raw/proof/replacement costs and fresh
aggregate reservation remain mandatory and OPEN before production. Legacy Store
adapter, owning-worker scheduling, immutable authenticated attempts, receipts,
collector/API/files, coherent backups, capacity and cutover remain unaccepted.
Independent review of this index and narrowing boundary is next.

S10 read-only cost intake completed in the existing S checkout32773b5 without edits
or payload/report reads. Saved S9 aggregates attribute worker7331840 bytes to
system_index4481024, directory_evidence2801664 and descriptors49152; ordinary
directory indexes3432448 bytes and evidence heap2138112 dominate. Lead/worker
57344-byte difference lies entirely in directory ordinary-index allocation, without
per-index block attribution. Source digests320000 bytes and zero exception/source-
coordinate rows are logical diagnostics, not per-column physical allocation.

Lead accepts two independent diagnostic directions for later contract freeze:
compact physical world/address keys (preserving full unsigned/world semantics),
and a fused directory/evidence heap retaining current text keys. Neither is a
production decision, combined redesign or permission to alter schema/import
compatibility. Existing evidence encoder/decoder, cube geometry and full-fact
round trips must be reused; fresh per-index block, column-size and churn/WAL
measurements plus Seen allocation are needed. No timestamp-interning assumption,
reindex remedy, source rescan, forecast/fit or scope/budget change is adopted.


R36 scoped PASS at84a72ec81190ba36a5dc7f724e8e1a864488e60e closes two bounded
gates: test-only checked-page candidate enumeration, and at_prefix narrowing.
Reviewer verified parent/ancestry,43 declared source/input hashes,10 wrapper/raw
hashes, both stable binaries, unchanged20 SourceFP inputs and0036–0041, plus exact
parent reconstruction after declared raw-reader additions. All12 authorized exact
pure tests passed independently with binary hashes checked before/after. PG/build/
Clippy/fmt remain inspected lead evidence, without compiler-to-SHA attestation.
Clean inventories and diff passed. Physical reservations/scheduling/legacy adapter,
immutable authenticated attempts/final agreement, receipt/files/transport/backup,
capacity and cutover remain explicitly OPEN; no normalization follows.

Lead prepared the S10 test-only helper/shared-fixture/assignment gate. An opt-in
snapshot_scoped accepts only closed distinct subsets of v1/market/edda_cost and
attributes actual table/index/TOAST files and main/FSM/VM/init/other fork blocks
using the existing inode-deduplicated walk. Individual and grouped bytes partition
the SAME allocation, not additional charges. Existing snapshot keeps its default
scope/output. Three focused pure tests pass (fixture clocks/full-u64/raw witnesses,
closed schemas, hardlink/no-follow accounting). One owned1000-row helper proof
passes0.77s, sampled41672704 allocated bytes, validating index attribution, grouped/
object/fork equality, default-equivalent output and schema refusal. Existing S9
synthetic1000 proof rerun passes1.65s/997identities/1replay/2conflicts, every distinct
readback; sampled42926080 bytes. Both sequential256MiB20ms fixtures cleaned up.
Strict helper/S9-target Clippy, fmt and diff pass. No actual report/source read.

The shared fixture's first draft wrongly treated fresh explicit year1 as the old
retained synthetic missing-time sentinel. Existing canonical/source contracts
support explicit years0001–9999; corrected only the fixture expectation/label.
Failure is retained as a diagnostic with no immutable initial snapshot/red claim.
The fixture now binds original spellings, independent nanosecond clocks, null
clocks, precision-sensitive coordinate tokens, full raw hashes and equivalent
support in all worlds. This changes neither adapters nor frozen canonical semantics.

S10-PHYSICAL-DIAGNOSTICS.md freezes independent compact-key and fused-heap models,
synthetic900 initial+100 update observations, Seen persistence control, unchanged
private encoder/merge/reader and exact bounds. A deliberate owner-only diagnostic
READ-view adapter reuses the existing decoder in separate owned databases; those
databases MUST fail normal shape audit and are never writable compatibility or
activation targets. Test wiring is a grandchild of an existing test module, so
runtime storage/lib/binding inputs need no change. No alternative DDL has run.
All20 SourceFP inputs, retained-binding inputs and0036–0041 are unchanged. Gate
evidence18994 bytes stays below24KiB; future worker output<=40KiB keeps combined
cost evidence<=64KiB. Independent gate review is next. This permits no production
physical adoption, scope/ceiling change, source rescan, forecast/fit or live load.


R37 scoped PASS at3b5463b789e13ab246f09a80aaba81ae33502cf5 releases ONE bounded
S10 implementation worker under S10-PHYSICAL-DIAGNOSTICS.md. Reviewer verified
ancestry/13-file diff,4source/5raw-fixture/evidence hashes and18994-byte evidence,
actual20SourceFP/12retained-binding inputs and0036–0041 unchanged. All three exact
pure tests passed independently with stable executable hashes. PG/Clippy/fmt/S9
results remain inspected evidence, with no independent compiler-to-SHA attestation.
Clean before/after inventories and diff passed. The two layouts, unchanged decoder
view bridge with required audit refusal, full-u64/world/fact/geometry/accounting
obligations and worker bounds are frozen. No future measurement, production schema
adoption, capacity, activation or source retirement acceptance follows.


Lead recorded the M6 primary-source audit against6cff0b8 in
[companion-source-shapes-m6.md](evidence/galaxy-tiered-v1/companion-source-shapes-m6.md).
LoadGame version fields are documented but not guaranteed present by the inspected
consumer; EDMC uses a broader4.0.0 threshold, and exact Market journal/file time
equality is not established. Current numeric3.8/4.0, mandatory classifiable
LoadGame and exact normalized-time rules remain explicit conservative availability
policies, not upstream guarantees. Historical station-address anchors remain
required. No mapping revision, tolerance, current-position substitution or market
normalization follows. Reported source pins are retained; the lead did not
independently re-fetch those sources.

Lead added the generic additive raw-read work allowance documented in
[PROCESSED-READ-WORK.md](../edda-commander/PROCESSED-READ-WORK.md).
A logical256-record/4MiB result may require several encoded artifact reads;
budgeted calls now charge each cache miss before I/O, read at the published
artifact length, and retain charges across failures/retries. One non-cloneable
operation budget caps page attempts, artifacts and encoded bytes plus sentinels.
Old callers retain their previous behavior; no route/normalization is activated.
Full parent archive/online bytes reconstruct exactly after the declared additive
refactor removals. Scope/capture code,20SourceFP/12retained inputs and0036–0041
remain unchanged. Ephemeral context-index fingerprint includes the new source.

Fourteen exact pure/filesystem tests passed, plus the existing three-record owned
raw-reader SQL fixture with cache-hit/re-read/clipped-result/limit/grown-file and
restricted READ ONLY assertions:0.98s,41,132,032 sampled allocated bytes, cleanup
confirmed. Strict commander Clippy and API Clippy with only its existing two
baseline exceptions passed; fmt/diff passed. Evidence/provenance totals33084 bytes
under64KiB. Initial descriptor-comparison compilation and fixture-only metadata
query failures are retained as diagnostics, not behavioral red controls. Copied
executables establish identity, not independent compiler-to-commit attestation.
Independent review remains due. This work bound is not a physical reservation,
allocator quota, deadline or new market allowance; scheduling, durable attempts,
complete semantic agreement, legacy adapter, receipts/files/backup and capacity
gates remain open.

S10 delivered0e295f12d7054b1c4d385bcd85808376d67377dc and was cherry-picked as
bd00c8c with its exact approved test-only wiring. Worker two exact synthetic SQL
proofs passed: layouts9.47s/78,782,464 periodic sampled bytes; Seen0.66s/41,885,696.
Lead verified worker source/wiring/helper/fixture,20SourceFP/12retained hashes and
raw evidence, and ran strict integrated galaxy all-target Clippy. No duplicate
lead PG run is claimed. All897 identities round-tripped through the unchanged
decoder, with query-set/FK/rollback/task-abort/old-new snapshot assertions.

For this synthetic input only, active directory/evidence/descriptor allocation at
900 observations was reference704512/compact720896/fused573440 bytes; after100
churn attempts plus rollback/cancellation rehearsals it was1007616/1138688/868352.
All scoped tables, including renamed empty originals, remain separately visible
in the aggregate. Compact keys did not lower these observed costs; fused rows
used fewer bytes in these independent frames. Neither is selected for production.
Seen+lease at1000rows measured logged155648/unlogged180224 allocated bytes,
including init forks. UNLOGGED is not a disk-free durable recovery substitute.

The Seen explicit snapshot42057728 exceeds its periodic monitor41885696, and the
UNLOGGED phase had no timer sample (reported0); the lead summary distinguishes
those observations instead of calling the monitor an absolute peak. Combined
gate/worker/lead cost evidence62489 bytes stays below64KiB. Experimental row SQL
and baseline bulk timing are not throughput comparisons. No summed savings,
reclamation, population forecast/fit, production migration/encoding adoption,
scope/ceiling change or activation follows. Independent result review is due;
full physical adoption/capacity and operational gates remain open.

R38 scoped PASS at ac295ac6708e0e1b69a27e54b990763f37dbca20 closes both the raw
read-work bound and S10 synthetic diagnostic integration gates. Reviewer verified
ancestry, parent online/archive reconstruction, unchanged scope/capture prefix,
all20SourceFP/12retained inputs and0036–0041; independently executed all14 exact
hash-verified copied tests, all passed. Allocation-frame replay reproduces all
six lead totals/object/fork partitions and62489-byte evidence bound. PG/Clippy
remain inspected evidence; executable identity is not compiler-to-SHA attestation.
Before/after HEAD/status clean. Neither pass selects a physical layout or releases
normalization, live load/activation, source retirement or full V1 acceptance.

Lead developed the next test-only ephemeral composition in
[MARKET-CONTEXT-AGREEMENT.md](../edda-ingest-api/MARKET-CONTEXT-AGREEMENT.md).
It accepts immutable original inputs and a separately supplied server fence,
checks enrollment/fence metadata before raw parsing, enumerates every matching
candidate AND uncertainty, reads full segments under ONE shared R38 budget,
reuses R30 unchanged, and requires unanimous world/system plus original digest.
The hint cannot choose away competitors. Final live authority is rechecked;
old original fences remain stable after later conflicting evidence. The output
is no VerifiedMarketContext or normalization capability. All wiring is cfg(test).

Fourteen exact pure tests passed (two new, twelve unchanged). One exact26-record
owned PG proof passed1.20s/41,152,512 sampled allocated bytes, cleanup confirmed:
one/two agreeing/equivalent-time observations, either hint, world/system conflict,
matching uncertainty, missing anchor, future version/revision, empty/unknown-time
lookup, enrollment/fence/reference mismatch, all finite work/segment/selection
refusals, changed raw authority, READ ONLY/no writes and same-session reopen.
API Clippy passed with only its two prior baseline exceptions; fmt/diff passed.
Evidence29362 bytes<64KiB; initial warning control and earlier pre-guard PG pass
are disclosed separately, without a behavioral red claim. Frozen helpers,
20SourceFP/12retained inputs and0036–0041 are unchanged. Independent review is due.
Borrowed immutability/enrollment consistency does NOT establish durable original
attempts or HTTP authentication. Physical reservations, owner scheduling/read
slots/deadlines, legacy authority, receipts/files/transport/backups, production
normalization, capacity and cutover remain open. No real/private/source/report
payload or live service/operational command was used.

R39 scoped PASS at fb21c9fdbf5ad49d4fe8e17efaba2dc054cc356f closes the ephemeral
agreement gate only. Reviewer verified exact parent/ancestry, all source/input/
wrapper/raw/binary hashes,20SourceFP/12retained/8raw-reader/6migration inputs and
29362-byte evidence. All14 authorized exact tests passed independently with binary
hash checked before/after. PG/Clippy/fmt remain inspected evidence, without an
independent compiler-to-SHA attestation. Clean before/after. Physical reservations,
fair production scheduling, legacy authority, durable authenticated original
attempts, receipts/files/transport/backup, normalization/capacity/cutover stay open.

Lead added test-only [context work ownership](../edda-ingest-api/MARKET-CONTEXT-WORK.md).
One shared permit count covers fixed-key queued jobs, active work and buffered
replies. Caller timeout/drop/actual task abort cannot release a running owner's
capacity or cancel its socket. Active-owner abandonment permanently closes
admission before returned permits can be reused. Cooperative agreement checkpoints
stop subsequent work and discard late results; the R39 no-op wrapper reconstructs
the original body exactly after declared checkpoint removals. Existing production
SQL/legacy read/upload workers and authority helpers remain byte-identical.

Seventeen individually exact async/pure tests passed, including synchronous work
on a blocking owner while single-thread Tokio heartbeat progresses, queued limits,
single-item turns, buffered replies, deadline/task-abort retention and owner poison.
The extended26-record real-SQL fixture passed1.52s/41,152,512 sampled allocated
bytes, cleanup confirmed: hold fixture raw_index lock, observe actual owner wait,
timeout/abort caller while capacity staysBusy, release only fixture blocker, observe
cooperative cancellation, then reuse the same READ ONLY owning connection for
exact agreeing retry. No backend/process cancellation or normalized write occurs.
API Clippy (only prior two baseline exceptions), fmt/diff pass. Evidence36911 bytes
under64KiB includes initial fixture lifetime compile diagnostics without a runtime
red-control claim. Source20/retained12/raw8/migrations0036–0041 are unchanged.
Independent review is due. This bounds work ownership, NOT physical memory;
allocator/reservations and production actor/fairness/durable lifecycle remain gated.

R40 scoped PASS at223638234fd57d6dd8b051ad61740bacad5a97a7 closes the bounded
work-ownership gate. Reviewer verified exact parent/ancestry, seven source hashes,
20SourceFP/12retained/8raw/6migration/9runtime inputs, all wrapper/raw digests and
36911-byte evidence; reconstructed full R39 body/prefix/root. All17 permitted
exact non-PG tests passed independently with stable binary hashes. PG/Clippy/fmt
remain inspected evidence, not independent execution/compiler-to-SHA attestation.
Clean before/after. Physical accounting, fair production actor integration,
legacy authority/durable attempts/lifecycle, normalization/capacity/cutover stay open.

P9 read-only [allocation intake](evidence/galaxy-tiered-v1/context-prepayment-p9.md)
confirmed the additive formula and actual audited allocation port. Lead accepts
an initial cohosted single-owner, constant prepaid epoch under operator quiescence;
no live broker or further user budget choice is introduced. Unknown physical
coverage remains a genuine blocker. The existing producer lock cannot fence old
usable ledgers/cached GUCs; no current owner/allocator admission follows.

Lead implemented the [prepayment arithmetic/wire seed](../edda-galaxy-sync/CONTEXT-PREPAYMENT.md).
Non-filesystem R is added only to aggregate staging, entering market and overall
checks once while preserving F-D-E, backend64MiB reserve/margin/free-disk checks.
Existing calculate always suppliesSome(0); its entire parent source reconstructs
after declared additions are removed, preserving old bytes/audit/CLI behavior.
Strict test-only descriptors bind finite configuration, declared envelope, epoch,
endpoint/database and policy/profile to exact ledger SHA plus staging components.
WireMatched is data only: no supported allocator, fresh DB audit, owner, file
publication, active-latch or activation API exists. Current CLI cannot host an
active epoch. Synthetic4096-byte values are not an operational allocation.

Four new exact pure tests and the old exact formula test passed, including exact
both-cap edges/+1 refusal, unknown/overflow, zero compatibility, rehashed old
undercharged ledger and strict bounded/duplicate/null/mismatch cases. Strict
ledger-test Clippy/fmt/diff and help-only CLI passed; no PG/resource fixture or
real ledger/source/report/private payload was used. The intentionally optional
snapshot_scoped TEST helper gains one targeted dead_code attribute for legacy
default-only harnesses; its full body reconstructs unchanged. No runtime/contract
lint exception added. All source/retained/raw/runtime/migration inputs are unchanged.
Independent seed review is due. Physical envelope, epoch exclusion/publication,
fresh capability audit, startup/receipt/file/backup lifecycle and operational
acceptance remain open. No operational R is selected; load/activation stay unapproved.

R41 scoped PASS ataae01b296424a31fbbba028b3de669240683068f closes the arithmetic/
wire seed only. Reviewer checked parent reconstruction, all source/input/log hashes,
27470-byte evidence and five exact hash-verified prebuilt tests, all passed. Builds/
Clippy/fmt/help remain inspected evidence, without independent compiler-to-SHA
binding. No operational R, supported allocator or physical owner follows.

Lead added the ordinary producer's durable stop-marker refusal: acquisition,
staging and pre-rename checks reject ANY .<ledger-name>.context-epoch.json entry
under checked private-parent/producer-lock identity. Marker data is never trusted,
expired or removed; releasing the lock cannot refund it. Actual common FS helpers
prove refusal/preservation and absent-marker compatibility; three prior exact
filesystem/formula controls pass. Freshness remains in the async public wrapper;
this round does not execute full DB publication or create an epoch owner. Every
future owner transition must honor the same producer lock. This is cooperative
namespace protection, not arbitrary filesystem-mutation detection or a quota.

S11 intake identified a child-test seam reusing independent S10 models and decoder,
plus explicit edda-sources/libc dev edges. Lead froze
[S11-RETAINED-HEADER-COST.md](../edda-galaxy-contract/S11-RETAINED-HEADER-COST.md),
shared S9's authenticated opener, and compiled Galaxy's test-only support without
opening the report. Parser/report-validator/footprint/S10 model bodies remain
unchanged. Two owned-file exact tests refuse wrong path/hash/type/size/mutation;
header-only regression and S9 helper regression pass, strict Clippy/fmt/diff pass.
The unchanged S9 actual opener is factored, not a second parser or source authority.
Targeted optional-parser/report dead_code annotations are test-only and explicit.

Independent gate review is due before worker release. S11 permits only the pinned
retained report after release: full10000 target, all-identity readback and native
query equality across three independent layouts;256MiB/240s one owned cluster,
combined64KiB aggregate evidence. No initial report read or PG fixture was performed
for this gate. Measurements would not establish representativeness, fit or adoption.
Physical reservation/profile/owner/fresh-audit ports, production fairness, legacy
context authority/durable attempts, receipt/file/backup lifecycle, commerce conversion,
capacity/cutover and full V1 remain OPEN. No new user decision or live approval follows.

R42 scoped PASS at c8875236ced1031d4d86815162f742d35b1946ad closes ordinary-
producer refusal (A) and releases bounded S11 implementation/retained-report
measurement (B). Reviewer independently executed all ten exact copied tests and
verified all 55 unchanged inputs, source/log/binary hashes, parent S10 reconstruction
and evidence sizes 9,562 / 14,352 bytes. Builds/Clippy/fmt remain inspected evidence,
without compiler-to-SHA attestation. Both inventories were clean. No physical
owner/profile, full V1, capacity, load, activation or retirement acceptance follows.

S11 reuses its existing approved checkout, merge ac6decd, and owns the sole PG
fixture slot. Generated development passed in 1.52s with all three layouts, full
readback/query equality and cleanup; the report remained unopened. It correctly
escalated the brief's separate authentication/validation timing requirement. Lead
adds authenticated_headers_timed -> (Samples, Duration, Duration), retaining the
samples-only wrapper and all admission bodies. Authentication covers bounded
file/hash admission; validation includes directory projection and every shared
report check. This is an additive diagnostic correction, no weakened requirement
or parser duplication. Focused tests/strict Clippy are recorded with the correction.

P10 read-only [component intake](evidence/galaxy-tiered-v1/context-domain-p10.md)
identified the retained fixed Slot store as the narrow useful mapping seam. Raw
artifact/decoder/page allocations cannot be replaced by copying into another arena;
cache replacement and clipped-page overlap remain real external costs. Lead added
a Unix test-only [typed mapped component](../edda-ingest-api/MARKET-CONTEXT-SLOT-STORAGE.md)
as an unused child of the index. Existing ContextIndex Vec, two-pass reducer,
selection and all authority/queue/resolver bodies reconstruct unchanged. A private
mapped store checks page/alignment/capacity before mapping, initializes Slot values
with typed writes, admits a whole append before mutation and exposes only a borrowed
initialized prefix. It cannot grow, reset, serialize, export pointers or refund.

Three exact component tests and all 17 exact prior API compatibility controls pass;
Clippy passes with only the two prior API baseline exceptions. Every actual mapping
in a component proof is <=1MiB, at most two coexist; there is no PG or data-file use.
Full page-rounded requested span is reported regardless of used length, not RSS/
residency/kernel overhead or a process quota. The prototype is NOT a supported
physical profile and is not wired into ContextIndex or admission. OS/Rust primary
references and unsafe-site invariants are documented. Next storage-adapter/checked-
page integration requires its own gate. All external parser/SQLx/fence/channel/
output/allocator/retired costs remain unknown and block whole-profile support.
Independent component review is due. Source/dump/retained/raw/migration inputs
remain unchanged; the private index/agreement policy fingerprint changes because
of the appended test module declaration. No operational numeric R is selected.

R43 scoped PASS at 628115d3cccc9a6ab21a6cf3349d99db860e3f9d closes the unused
typed mapped-slot component and additive S11 timing compatibility gates. Reviewer
independently executed all 22 authorized exact tests and verified three copied
executable hashes before/after, source/log hashes, 54 unchanged inputs, exact full
parent index reconstruction and five additional unchanged kernels. Evidence sizes
match 29,633 / 22,147 bytes. Build/Clippy/fmt remain inspected evidence, without
independent compiler-to-SHA attestation. Native mapping failure and physical
reclamation were not exercised. Both inventories remained clean.

The current ContextIndex still uses Vec. A checked-page storage adapter, whole
physical profile, epoch owner/reservation, operational R and production adoption
remain unaccepted. S11's pending timing question is answered: use the committed
3261fdd49b3a17144d3e1b357580e8a99e07a457 additive timing port, preserving separate
measurements. Its actual comparison/evidence remains worker-owned and outside R43;
the worker retains the sole owned PG slot until it reports cleanup and release.
No live load, activation, retirement or full V1 acceptance follows.

S11 worker commit 5d357202623d925433b75debfd3b215dbf978e55 is preserved as lead
cherry-pick 68b94c7. Its generated 100-record comparison passed in 1.52s with full
readback/query checks. The actual 10,000-header proof FAILED at the unchanged
240-second entire deadline; no actual aggregate, phase marker or accepted layout
measurement exists. The worker stopped without retry/target reduction/resource
extension. Owned timeout cleanup unwound; post-run inventory found no fixture
roots. Strict Clippy/fmt/diff passed; these are worker results, not lead reruns.
The sole PG slot was released. Gate22,147 + worker22,898 = 45,045 retained bytes;
worker's earlier 44,286 total used the older21,388-byte gate snapshot.

Lead integrated only the reported S11 child wiring and investigated the candidate
lookup issue in a new generated-only plan fixture. With 900 observations/897
identities, the unchanged projected Compact directory query scanned both tables,
removing896 rows per table for its selected hit. Two explicit address-expression
B-trees changed both access paths to indexed lookups; every identity round-tripped
before/after and runtime audit still refused the diagnostic schema. All additional
index allocation is retained in scoped frames. This is a different compact
compatibility variant, not acceptance or a hidden alteration of pure Compact.
It does not establish the timeout stage of the failed actual run.

The compiled helper and separately labelled
[S11b follow-up brief](../edda-galaxy-contract/S11B-INDEXED-COMPACT-MEASUREMENT.md)
require stage markers, unchanged full target and resource limits, explicit extra
index accounting and equal prefix-statistics controls for all models. A new actual
proof requires independent gate review first. Original failure evidence/source and
all S10 functions remain unchanged after child wiring removal. New gate<=8KiB and
new worker<=12KiB keep ALL S11 attempts within the original64KiB combined allowance.
No real source/report was opened by the lead's generated plan work. Physical
adoption, population capacity, normalization and live approval remain OPEN.

R44 scoped PASS at 3bac3899ee703bd3e094794b7cd743f88be606ea released one existing
S worker for the separately labelled S11b variant. Reviewer independently executed
all three authorized exact pure tests and verified source/log/hash reconstruction,
helper/index charging and the cumulative evidence allowance. It did not rerun SQL,
build, Clippy, actual measurement or protected payload reads. The original timeout
stage/cause remains unestablished. Production adoption and capacity remain open.

S11b worker commit d80d44e9003a355c4b2d2ceee9e9c00777017795 is preserved as lead
cherry-pick50eaa17; its sole reported child wiring is integrated. Both exact proofs
passed once, with explicit cleanup and fixture-slot release. Lead verified the
bounded XZ archive, each file/log/source hash, original S11 body reconstruction,
complete model/prefix counts, equal semantic/query digests, all physical fork/object
partitions and active subsets. Both added indexes are present even in the empty
frame. The raw XZ transport is a disclosed change from preferred gzip-base64;
all original logs remain losslessly verifiable and the cumulative packet stays
within its original allowance. No new measurement artifact or repeated actual run
is added by integration. Detailed observations remain in the bounded worker packet;
independent result review is due. This accepts no population fit or physical layout.

Lead also compiled the next test-only sealed slot-store/staging contract in
[MARKET-CONTEXT-SLOT-ADAPTER.md](../edda-ingest-api/MARKET-CONTEXT-SLOT-ADAPTER.md).
Heap value capacity and requested mapped span use distinct typed extent variants.
One fixed 256-slot MaybeUninit stage is typed-initialized before publication, with
whole append admission and no partial store mutation. Two exact adapter controls
and three prior mapping controls pass, including default ContextIndex Send+Sync.
API Clippy passes with only its two prior exceptions. The existing index still
uses Vec and no physical-profile or production authority is created. Stage/metadata
and external allocations remain outside mapping C. This compiled interface and
bounded checked-page integration assignment require review before a dependent
worker; raw/authority/agreement/work kernels remain unchanged.

R45 scoped PASS at eff667894b6e7221e1d3a2fe3eafa06b4dd8d448 accepts the retained
S11b observations and releases the bounded P11 test-only slot adapter. Five API
controls ran independently; three Galaxy controls did not run because the copied
executable had mode 0644. Lead subsequently verified ownership/hash/single-link
identity, changed only that owned copy's mode, and ran those three exact pure
controls successfully. This is lead execution, not reviewer execution.

P11 identified that the sealed heap contract was nested in a Unix-only module.
The focused portable-boundary correction moves it to an index sibling and keeps
mapped implementations Unix-gated. Six exact component tests, a host import-only
harness and focused Clippy pass; no PostgreSQL or report read was performed for
this correction. See [correction provenance](evidence/galaxy-tiered-v1/portable-slot-boundary/provenance.json).
P11 preliminary owned SQL proofs passed, but final source-bound reruns and
independent integrated review remain pending. Full profile/reservation support,
production adoption, capacity and lifecycle gates remain open.

The backup component/order seed is now compiled behind cfg(test) in runtime.
It fixes galaxyformat2 versus runtimeformat6 SQL partitions, common snapshot
arguments, empty-rebuild scratch data exclusions, separately attributable market
archives and one six-section restore order. Galaxy SQL producers enforce no-owner
and no-ACL on restore as well as dump; dump no-owner alone is ignored for custom
archives. The order guard withholds COMMIT on producer/sink/order/constraint failure
or abort, but its completion assertions are not verified executor capabilities.
Three exact pure controls and strict runtime lib/tests Clippy pass. Existing
production backup reconstructs exactly after removing the test-module declaration.
See [compiled component boundary](../edda-runtime/TIERED-BACKUP-COMPONENTS.md)
and [seed provenance](evidence/galaxy-tiered-v1/backup-component-seed/provenance.json).
No bundle, tool subprocess, PG fixture or private/source/report read was performed.
The manifest, role inventory, fresh reservation, exclusions, TOC/SQL acknowledgement
and quarantine/publication contracts remain pending; no backup worker or operation
is released by this seed. Independent seed review remains pending.

P11 worker82b179e070f3046144b0d4314e2edf9e5bc671d7 is preserved as lead2f43b16.
The exact retained child wiring is now applied. The index has a heap-default generic
sealed store and whole-page typed staging before one append/cursor publication;
mapped mode remains Unix-only and owner-thread-bound. Both component files
reconstruct correction837d3f9 after removing only allowed visibility changes.
All source/retained/raw/migration hashes and every worker raw-log hash verified.
Lead reran nine exact pure controls and focused API Clippy with only the two prior
exceptions; all passed. Lead did not rerun PostgreSQL. The worker's two final
corrected-source selections passed in1.04s/1.17s with sampled allocated peaks
41,107,456/41,119,744 bytes and cleanup confirmed. These are sampled observations,
not quotas or absolute peaks. See [integrated provenance](evidence/galaxy-tiered-v1/p11-integrated/provenance.json).
Independent integrated review is pending. No R39/R40 mapped consumer, operational
reservation, whole-profile support, normalization or capacity acceptance follows.

R46 independently reviewed exact3d49073e023b54e944132d3c14c71b40d8e17095:
A scoped PASS for the integrated P11 test-only adapter/portable common boundary;
B scoped PASS for the test-only backup component/order seed. No P1/P2 found.
It independently ran all twelve permitted exact prebuilt pure tests (nine API,
three runtime); all passed, with binary hashes checked before/after each run.
It verified ancestry, protected20/12/8/6 groups, worker/source/log/wiring hashes,
complete component reconstruction and unchanged production backup. It ran no build,
Clippy, formatting, PostgreSQL, services, reports or protected payload reads.
Executable identity is not independent compiler-to-frozen-SHA attestation.
P11 evidence57,459/65,536B, worker30,393/40,960B, gate21,643/24,576B;
backup seed9,824B and unchanged S11 measurement65,500/65,536B all verify.
The Galaxy mode-fix controls remain lead execution, not R45 execution. Neither
PASS establishes non-Unix compilation, physical/profile/reservation support,
a backup executor/snapshot/SQL acknowledgement protocol, adoption or full V1.
The next backup manifest/inventory contract remains lead-owned and unimplemented.

A strict, test-only SQL-component manifest section now complements the R46 order
seed. It admits <=64KiB before JSON parsing and fixes two ordered components,
profile/path/scope/category, declared archive SHA/length, original snapshot argument,
source description, tool major and empty-rebuild scratch behavior. Duplicate/
unknown/missing fields, partial/extra components, substitutions, overflow and
logical transfer-limit excess refuse. Six exact pure controls (three new, three
unchanged order/profile controls) and strict runtime Clippy/fmt/diff pass.
The parent plan reconstructs exactly after removing only serde derives/imports
and the new test child; production backup is unchanged. Combined backup seed+
section evidence16,604B remains below32KiB. See [component-section provenance](evidence/galaxy-tiered-v1/backup-component-manifest/provenance.json).
This descriptive section creates no verified endpoint/file/snapshot, allocation
reservation or complete backup manifest. Migration/state/role/private inventories,
freshness/exclusions, TOC/SQL acknowledgements and quarantine/publication remain
mandatory future contracts. Independent component-section review is pending;
no backup worker or operational format2/6 path is released.

R47 scoped PASS at64e13281673de92f325ac92bd84998ec78ff374c closes review of the
strict test-only SQL-component manifest section only; no P1/P2 found. Reviewer
independently ran all six authorized exact prebuilt tests, one per invocation,
with binary hashes checked before/after: six PASS. It verified parent/R46/anchors,
strict parsing and matching rules, full parent-plan reconstruction, unchanged
production backup/tools/files/roles, protected20/12/8/6+8 and P11 identities, and
all20 raw-log hashes within16,604B evidence. Clippy/fmt/build are inspected evidence;
compiler-to-frozen-SHA correspondence remains unattested. Clean before/after,
no edits/builds/PG/services/protected reads. Full manifest/state/role/private
inventories, snapshot/file authentication, reservation/physical envelope,
executor/quarantine/restore/capacity/full V1 remain OPEN. No operational release.

S12 read-only intake at47f8671 identified26durabletables,2UNLOGGEDscratch definitions
and source_descriptor_id_seq. The lead's closed schema41 registry now records all
171storedcolumns/kinds/nullability/PKs across28tables; a source-only Python check
agrees with named0036/0039–41DDL. This is not live catalog or full schema acceptance.
The compiled whole-row framing kernel checks all cells/row bytes before hashing,
preserves finite IEEE bits/UTF-8/bytea/JSONB text/NULL/timestamp micros/logical cube
bounds, and domain-binds registry/table/footer counts. Six Python reference vectors
match, including zero rows and signed zero. Five exact pure controls plus strict
runtime Clippy/fmt/diff pass after retained fixture-lifetime/byte-spelling diagnostics.
No PostgreSQL, tools, report/source/private payload or operational capture ran.
See [state framing gate](../edda-runtime/TIERED-BACKUP-STATE-INVENTORY.md)
and [bounded provenance](evidence/galaxy-tiered-v1/state-registry-gate/provenance.json).
Independent review must pass before releasing one existing S worker for ONLY the
bounded pure ordered-row owner and descriptive state-section implementation.
No SQL capture/audit bridge or full manifest/backup operation is released. Exported
snapshots do not freeze sequence state; allocation quiescence and fresh-target
sequence/restore rollback/quarantine proofs remain explicit future requirements.
All migration/source/retained/raw/runtime authorities are unchanged. Physical
reservation/freshness/exclusions, real typed catalog/extraction/server-work bounds,
roles/private inventories, full executor/restore/capacity/activation remain OPEN.

R48 scoped Gate PASS atb0866e833478df838ea850a60caa282ce3b8ca91 releases ONE existing
S worker under the frozen PURE state framing assignment only. No P1/P2 found.
Reviewer independently ran all five permitted exact prebuilt tests, each passing
with binary hashes checked before/after, and reconstructed the registry hash/six
vectors plus28table/171column source-DDL agreement in memory. It verified the
sequence association, protected20/12/8/6+8 and P11 identities, full parent-plan
reconstruction, unchanged production backup, and16,849B evidence/failed/accepted
logs. Clean before/after; no edits/artifacts/builds/Cargo/Clippy/fmt/SQL/PG/services/
payload reads. Clippy/fmt remain inspected evidence; compiler-to-SHA correspondence
unattested. The existing S worker may implement only the pure ordered-row owner
and descriptive state section with frozen shared bodies, exact tests and bounded
evidence. SQL capture/audit bridge, physical reservation, full inventories,
sequence quiescence, executor/quarantine/restore, capacity/cutover/full V1 stay OPEN.

S12 worker82d318e661f3fdf1518d76ef0f23e09f544b2a99 is preserved as leadfc18db9;
its exact retained two-child wiring is applied. Ordered framing now canonicalizes
only exact durable registry descriptors, reserves two bounded key buffers, checks
strict bytewise/composite/native signed PK order, stages whole-row hash/counters/
key publication and poisons finish on refusal. The strict descriptive state section
binds26ordered durable reports, explicit sequence state and aggregate checksum.
Empty/partial/extra/unknown/duplicate/overflow/limit substitutions are tested;
reports remain caller assertions without SQL origin/EOF/completeness authority.
Lead reran all14exact pure controls plus strict runtime Clippy/fmt/diff: PASS.
Worker/source/log/reference hashes and all protected inputs verify; worker baseline
and approved dispatch have identical trees and only five NEW files were committed.
Shared kernel reconstructs exactly after removing the retained child append.
See [integrated state provenance](evidence/galaxy-tiered-v1/state-inventory-integrated/provenance.json).
Independent integrated review is pending. No SQL capture, audit bridge, PG, backup
tool, server or protected payload access occurred. Same-snapshot catalog/extraction,
sequence quiescence, remaining inventories, physical reservation/freshness/exclusions,
executor/quarantine/coherent restore/capacity/cutover/full V1 remain OPEN.

R49 scoped PASS at8ef53055c11725e4d5a6a5b78bafd492ae1d6d2b closes independent
review of the pure ordered framing/descriptive state integration. No P1/P2 found.
Reviewer independently ran14exact prebuilt tests with hash checks before/after:
14PASS. It verified all anchors/dispatch/R48 ancestry, exact kernel reconstruction,
unchanged old1082tracked identities, source/wiring/evidence/reference hashes and
43,236B packet; no writes/builds/Cargo/Clippy/fmt/PG/operational actions. Retained
Clippy/fmt are inspected evidence; compiler-to-frozen-source attestation remains
unestablished. This grants no capture/backup worker release. Same-snapshot audit,
real typed extraction/catalog/server work, sequence quiescence, remaining role/
private inventories, reservations/exclusions/freshness, executor/quarantine/coherent
restore/capacity/cutover/full V1 remain OPEN. The next lead-owned boundary is a
SELECT-only typed transaction audit; the existing idle audit cannot join a keeper.

The additive audit_tiered_snapshot_tx library port now reuses structural checks in
the caller's RR/serializable READ ONLY transaction, without beginning/committing,
changing settings, explicit locks, migration or repair. It requires an exact safe
path/effective schemas (no implicit pg_temp), origin, row_security off and finite
query timeouts; settings must still match before success. A generic active-backend
probe checks two own PID/VXID samples, refusing stale typed handles after literal
COMMIT. Factoring the old sample preserves its exact SQL/body; complete old pg-session,
tiered migration and export sources reconstruct after reversing declared additions.
The unchanged idle audit retains historical40/pending acceptance; strict bridge
requires registered41/no pending legacy intent. No runtime capture consumes it.
Four exact pure controls and strict pg-session/Galaxy all-target Clippy/fmt/diff pass.
The final exact owned metadata-only SQL proof passed0.93s; sampled allocated peak
41,689,088B, WAL8,388,608B, cleanup confirmed. It proves caller/nested/imported snapshot
behavior, unchanged context/unassigned XID/history/control/sequence, drift and unsafe
input refusal, stale handles, temp shadow refusal and owned task-abort cleanup.
This is not a capture, sequence-quiescence or executor-token/rollback proof. Initial
Clippy and pre-postcondition SQL results are retained truthfully. See [bridge contract](../edda-galaxy/TIERED-SNAPSHOT-AUDIT.md)
and [audit provenance](evidence/galaxy-tiered-v1/snapshot-audit/provenance.json).
Independent bridge review is pending. Full endpoint/snapshot/data/role authentication,
metadata/server-work allocation envelope, typed capture/live catalog, sequence
quiescence/reservation/freshness/exclusions, full manifest/executor/quarantine/restore,
capacity/cutover/full V1 remain OPEN. No live service or real payload was accessed.

R50 exact scoped PASS ate8f9e8c19c014d816ddd5bd7948dd92b387d589d closes review of
the unused typed structural audit port. No P1/P2 found. Reviewer independently ran
four permitted exact prebuilt pure tests with hashes before/after: allPASS. It
verified full reconstruction of all three parent sources, unchanged sample SQL,
no runtime consumer, source/provenance/70protected hashes and25raw-log hashes within
11,512B evidence. Final0.93s owned PG proof/resources/cleanup were inspected, not
rerun; compiler-to-frozen-source correspondence remains unattested. Clean before/
after with no writes/artifacts/builds/Cargo/Clippy/fmt/SQL/PG/services/payload reads.
Success remains unit Result, not snapshot/capture/operational authority. No capture
or backup worker release follows. Closed live-catalog agreement, precision-safe
typed extraction, server-work/metadata allocation, sequence quiescence, remaining
inventories, reservation/freshness/exclusions, executor/quarantine/coherent restore,
capacity/cutover/full V1 remain OPEN. The next boundary is a bounded test-only
catalog/typed-extraction contract, not an operational capture command.

The next private cfg(test) preflight now checks the live closed28-table/171-column
catalog and effective read capabilities, after the reviewed typed snapshot audit.
It adds no application-row or sequence-value read. Qualified type/domain/base,
visible order/nullability/PK/persistence/collation/identity, RLS/inheritance and
the exact internal descriptor-sequence link must agree. Schema usage, every
stored-column SELECT, sequence SELECT and four projection-function capabilities
are required; no grants are made outside the owned fixture. This does not prove
operator/private authority, locale implementation or a complete object inventory.
The reused structural auditor still owns checks/shapes/history/routines/indexes.

Four exact pure controls and strict runtime lib/tests Clippy/fmt/diff pass.
The final owned metadata-only proof passed1.11s, sampled allocated41,795,584B,
logical41,725,612B,25cooperative20ms samples, cleanup confirmed. Earlier catalog
smallint decoding and blocked fixture-DDL diagnostics are retained, without a
behavior-red claim. Startup/synchronous scan pauses are unsampled; these are not
quota, RSS, absolute-peak, capture or reservation results. All20/12/8/6 protected
inputs, R50 audit sources and existing state/production backup bodies are preserved;
the old state kernel reconstructs exactly after removing one child append. The
only dependency change is an existing Galaxy dev edge for the owned runtime test.
See [catalog contract](../edda-runtime/TIERED-BACKUP-CATALOG.md) and
[catalog provenance](evidence/galaxy-tiered-v1/state-catalog/provenance.json).
Independent exact-SHA review is pending; no extraction or backup worker is released.
Precision-safe projections/NULL metadata, guarded row/key transfer and server work,
sequence quiescence, remaining role/private inventories/full manifest, physical
owner/reservation/freshness/exclusions, executor/ack/quarantine/coherent restore,
capacity/cutover/full V1 remain OPEN. No real payload or service was accessed.

R51 scoped PASS atc3e3015b478ca4734cde6eeb80fe43fee7237853 closes the catalog/
effective-read preflight gate. Reviewer independently ran the four authorized
exact prebuilt controls, one each, with regular0700 executable identity and SHA
checks before/after every run:4PASS. It verified the9,998B packet, bounded20,972B
decode/all25members, source/before-after maps, complete parent-kernel reconstruction,
all protected inventories/anchors and dev-only dependency edge. No P1/P2 found.
PG/Clippy/fmt are inspected evidence; compiler-to-frozen-source correspondence is
unattested. First two diagnostic panic runs still lack explicit resource/cleanup
reports. Clean before/after, no edits/builds/SQL/services/payload access. This does
not release extraction or backup. Typed/NULL projections, guarded transfer/server
work, sequence quiescence, operator/role/private authority, remaining inventories/
manifest, physical owner/reservation/publication, executor/ack/quarantine/coherent
restore/capacity/cutover/full V1 remain OPEN.

An unused private cfg(test) single-row projection component now builds explicit
prepared binary keyset SQL from registered durable layouts. Text/domain keys use
C ordering; native signed/bool/bytea keys preserve their order and zero escapes.
SQL computes actual projected field lengths, framed-row/key sizes and proposed
DataRow bytes before returning values; admission failure nulls every application
projection and remains refusal. Decoder checks all result names/exact builtin
types including NULLs and binary format, recomputes actual DataRow/frame lengths,
then returns fixed-array borrowed/scalar cells. Existing Framer remains mandatory
for real key/order/count/total publication. No table orchestration or capture is
released, and external server/catalog/DDL trust remains a caller precondition.

The exact final SQL-TYPE-ONLY proof passed0.83s with46generated rows across26
durable layouts/163columns, sampled allocated41,377,792B/logical41,307,820B,
8cooperative20ms samples and cleanup confirmed. Mirrors deliberately omit business
checks/FKs/identity/migrations and are not canonical databases. Complete expected
framing, JSONB precision/NULL distinctions, timestamps, float bits, world/u64 and
multiple key ordering, guard refusals and NULL-type mismatch are covered. Four
exact pure controls plus strict runtime Clippy/fmt/diff pass. Preliminary pointer-
identity and extension-namespace fixture diagnostics remain distinct. All protected
20/12/8/6 and accepted catalog/audit/state/production backup inputs are unchanged;
the parent kernel reconstructs after one appended child. Evidence is10,762B at
[projection provenance](evidence/galaxy-tiered-v1/state-projection/provenance.json);
see the [projection contract](../edda-runtime/TIERED-BACKUP-PROJECTION.md).
Independent review is pending. DataRow logical caps grant no server-work, complete
protocol/client allocation, RSS/quota/reservation allowance. Whole-table cumulative
limits/deadline/EOF, actual-writer snapshot proofs, sequence quiescence, remaining
role/private/manifest, physical owner/fresh audit/reservation/exclusions, executor/
ack/quarantine/coherent restore/capacity/cutover/full V1 remain OPEN.

R52 found a concrete P2 at0b3992ba65ff42362e58871b98c6b48fe1d9365e: the new
projection SQL and decoder counted a NULL frame as1byte, while the unchanged frozen
Framer always writes tag+u64 length=9bytes. The mandatory Framer prevented oversized
publication, but SQL exact-frame metadata/admission was wrong. The reviewed sample
could be admitted as47bytes under48 while its real frame is71; DataRow84does not
mask it. R52 independently ran4authorized pure controls and verified source/evidence/
protection hashes; SQL/Clippy were inspected only. The projection gate is BLOCKED
pending correction review; no extraction/backup worker was released.

The narrow correction now uses9+payload in both SQL and checked decoder arithmetic;
the original frame/kernel/authority/registry sources stay unchanged. The identical
new regression failed against parent runtime in0.64s with the exact admission
disagreement, then passed corrected source in0.85s. Both owned clusters explicitly
confirmed cleanup. Red/green source/test/binary identities and lossless logs are
retained; no independent compiler-to-source attestation is claimed. Limits48/70
refuse with all raw projections NULL,71/72 admit exact71byte frames, and all26
durable layouts now directly compare SQL metadata to frozen Framer byte counts.
Four exact pure controls and strict runtime Clippy/fmt/diff pass. Correction packet
11,365B plus original10,762B totals22,127B. See [R52 correction provenance](evidence/galaxy-tiered-v1/state-projection-r52/provenance.json).
Independent re-review remains pending. Whole-table cumulative/work/EOF/deadline,
actual-writer snapshot proofs, sequence quiescence, server/client physical envelope,
remaining inventories/manifest, physical owner/reservation/fresh audit/exclusions,
executor/ack/quarantine/coherent restore/capacity/cutover/full V1 remain OPEN.

R53 scoped PASS at1072b8a3cdc1311d48f5778837b6c2a013bcf6b6 closes the R52 NULL-
frame P2. Reviewer verified unchanged nine-byte frozen envelopes, identical red/
green test identity/parent-runtime/delta hashes, all20correction log members and
22,127B combined evidence, protected inventories/anchors and unchanged kernel.
Four authorized exact prebuilt pure controls passed with executable checks before/
after each run. SQL red/green, Clippy/fmt and resource/cleanup records were inspected,
not independently rerun; compiler-to-frozen-source attestation remains unestablished.
Clean before/after, no writes/builds/SQL/services. No extraction/backup worker or
operational adoption is released. The next gate must freeze complete descriptive
traversal with cumulative row/frame/DataRow/query/deadline limits and explicit
refusal/EOF behavior, while keeping sequence observations non-snapshot authority.
All existing physical, authority, restore, capacity and full-V1 gates stay OPEN.

The next conditional S13 gate adds a pure, nonallocating logical ReadLimits/Budget
for26ordered durable tables: coupled Framer/projection bounds,64framed rows,
2MiBframes,4MiBapplication DataRows,26..128precharged projection attempts and a
single1..30000ms deadline. One in-flight read receives at most remaining DataRow
allowance; actual validated bytes remain charged, EOF costs an attempt, and every
table needs actual EOF/report agreement. Errors poison completion; no partial
report success or physical reservation is inferred. Projection's existing exact
metadata/binary size-check body is factored unchanged for the later consumer;
the complete parent reconstructs, with only valid-method visibility additionally
shared. One existing contract dev edge is added for future typed fixture writers.

Six new exact pure controls plus three compatibility selections pass; strict
runtime lib/tests Clippy/fmt/diff pass without suppressions. Initial test tuple
signature lint is retained and fixed by a type alias. The existing R53 SQL proof
passes0.76s after helper factoring, sampled allocated41,377,792B, cleanup confirmed.
A separate owned metadata/settings gate passes0.78s, allocated41,672,704B, cleanup
confirmed. Its fresh PG18 schema41 has5metadata rows, largest saved-shape text
65,509B and total198,222B: narrowly within the unchanged65,536B field cap, with no
claim for other installed representations. Final pure-helper/test-style changes
do not alter either SQL fixture body; source binding limitations are explicit.

See [descriptive traversal contract and conditional worker assignment](../edda-runtime/TIERED-BACKUP-READ.md)
and [gate provenance](evidence/galaxy-tiered-v1/state-read-gate/provenance.json),
17,282B. This implements NO full consumer. Independent gate review must pass before
ONE existing S worker is released for only two new private files and two exact
owned synthetic proofs, fixed limits and <=32KiB evidence. It must prove complete
descriptive traversal/context/EOF/cumulative refusals, real typed-writer imported-
snapshot consistency, restricted access, one-shot non-MVCC sequence observation
and owned cleanup. No full manifest/backup/restore, arbitrary server/client memory
envelope, physical owner/R/reservation/fresh audit/exclusions, operator/private
authority, production lifecycle/capacity/cutover/full V1 acceptance follows.

R54 GATE PASS at30709f81b221276c0254669ac85a927c5d8bb1ad releases ONE existing
S worker solely under TIERED-BACKUP-READ.md. Reviewer found no P1/P2, independently
ran all9authorized exact pure selectors with regular0700 executable/SHA checks
before/after each, verified full Projection/kernel/Cargo reconstructions, protected
inventories, parent/anchors and all31raw evidence members. PG/build/Clippy/fmt were
inspected evidence only; compiler-to-frozen-SHA attestation remains unestablished.
Clean before/after, no writes/SQL/services/permission changes. The bounded worker
may implement only its two new private descriptive files and proofs. Lead now
grants its PG slot exclusively for the TWO named synthetic selections, sequential,
under the frozen240s/256MiB/64generated-row/2MiB limits; no other PG or operational
action is released. Lead integration and independent result review remain due.
All consumer/authority/physical-envelope/backup/restore/capacity/full-V1 objections
stay OPEN; both fixed byte ceilings remain unchanged.

S13 stopped and released its PG slot at diagnostic7013771f5ce92c9e723fffb6dc873706f39c918d.
The implementation is INCOMPLETE/UNACCEPTED and not merged: old-state read returned
SQLSTATE53400 in its new sorted settings-view query; original backend message is
absent, second proof/strict final checks were not run. Four preliminary failures
and owned cleanup remain in the immutable14,714B worker packet. No resource retry
of S13 has occurred after that stop.

Lead metadata-only reproductions at unchanged64KiB/zero-temp now return the exact
temporary-file-limit message for both the worker query and the audit's unsorted
settings subqueries. A new fixed18-value direct helper passes0.62s at those same
limits, including7native timeout-unit cases and0application rows. Only the typed
audit's two timeout expressions change to direct native ms conversion; its policy,
numeric result types, body and existing tests remain unchanged. The full auditor
still resource-refuses64KiB/zero-temp after that fix; the remaining internal failing
statement is unpinned and this diagnostic is NOT accepted traversal evidence.

The existing audit regression passes0.94s; original R54 positive1MiB/8MiB metadata
gate passes0.76s. All owned cleanup confirmed;9pure controls, strict Galaxy/Runtime
Clippy/fmt/diff pass. No source/retained/raw/migration fingerprint input or schema/
shape/grant/codec changes. [Correction evidence](evidence/galaxy-tiered-v1/direct-settings-correction/provenance.json)
is7,158B with a bounded binary-XZ packet; original gate plus correction24,440B,
with stopped worker39,154B. No independent compiler-to-frozen-source attestation.

The appended READ contract proposes an EXPLICIT positive-fixture change from
failed64KiB/zero-temp to the previously validated1MiB/8MiB profile, within the
unchanged4MiB/16MiB admission maxima. Preserve minimum-profile refusal; no fallback
or GUC writes belong to the reader. Original cluster/row/byte/deadline/architecture
ceilings stay unchanged. Independent correction review and an explicit new slot
are required before the existing S worker resumes. Integration/result review and
all physical/authority/backup/restore/capacity/full-V1 gates remain OPEN.

R55 scoped A/B PASS at441f33cd1a5d5813a3d7e906401b490e8db256fb approves the fixed
18-setting helper/two timeout substitutions and EXPLICIT positive-fixture1MiB/8MiB
configuration within unchanged4MiB/16MiB maxima. Preserve64KiB/zero-temp as refusal,
not success; reader never changes GUCs or falls back. Reviewer independently ran
all9authorized exact pure tests, checking owned0700 binaries/SHA before/after each;
verified all23packet logs, source/reconstruction/protected inputs and24,440B lead
plus39,154B stopped-worker totals. PG/Clippy/fmt remain inspected evidence; no
independent compiler-to-source attestation. Original historical message stays
unknown and remaining low-profile audit statement unpinned. Clean before/after.

Lead now explicitly regrants the SAME existing S worker its TWO named S13 synthetic
PG proofs only, sequential/exclusive, under the corrected READ contract and all
unchanged global/file/resource/deadline/evidence caps. Its diagnostic7013771 and
14,714B packet remain immutable; continuation must fit total32,768B worker evidence.
No other PG/operational action is released. S13 remains incomplete/unaccepted until
delivery, lead integration and independent final-result review; every authority,
physical-envelope, backup/restore/capacity/full-V1 gate and both ceilings stay OPEN.


S13 continuation delivered7adce91c986c0161fd5c744c4619061e97897f38 and was integrated
by fast-forward, preserving diagnostic7013771 and all prior lead/worker history.
Every1,115old lead tracked blob identity survives unchanged; only two new owned
Rust files and worker evidence arrive. The exact approved kernel child is applied;
removing it reconstructs the complete8e03764 parent kernel byte-for-byte. All code
remains private cfg(test), with no production or operational consumer.

The complete descriptive reader charges every one-row projection attempt before
SQL, including actual EOF; borrowed binary values feed the unchanged ordered
Framer, and cumulative row/frame/DataRow/query/deadline limits refuse the whole
operation. Final catalog/context/PID/VXID/snapshot/settings checks precede returned
reports. Sequence observation is a separate single SELECT, explicitly non-MVCC;
the proof observes different sequence state inside one snapshot, not quiescence.
No reader GUC/transaction/sequence writes or fallback are introduced.

Lead integrated exact snapshot proof passes1.46s and limits/refusals2.85s. The
imported snapshot remains old across typed state publication; a fresh read differs.
Restricted complete-reader, all26durable reports, scratch exclusion, cumulative
caps/EOF, capability/context/representation refusals, deadline/task cancellation
and owned cleanup are exercised. This is an atomic state fixture, NOT the source
engine or a coherent backup proof. Both owned clusters report cleanup; the PG slot
is FREE. Maximum allocated sample42,139,648B is a cooperative observation, not an
absolute peak/RSS/quota. Nine exact pure controls and strict Runtime lib/tests
Clippy/offline/fmt/diff pass. No broad suite, real source/report/private payload,
live service, operational capture, load, activation or retirement occurred.

[Integrated provenance](evidence/galaxy-tiered-v1/state-sql-rows-integrated/provenance.json)
retains commands, complete logs, source maps and copied0700 executable identity.
Worker31,652B + gate/correction24,440B + integration7,732B =63,824B <=65,536B.
The original minimum-profile failure and historical message uncertainty remain
intact. The worker's inner preliminary archive digest reconstructs a former wrapper
without its provenance member; the root continuation digest binds the retained
full wrapper. Integration records this distinction explicitly. Initial uncommitted
packaging exceeded the remaining allowance and was repackaged losslessly as XZ;
no accepted log was shortened. Executable identity/source maps do not establish
independent compiler-to-frozen-source attestation.

Independent integrated result review remains due. S13 is not accepted beyond its
bounded descriptive scope. Full manifest/operator/role/private authority, sequence
quiescence, arbitrary server/client physical envelopes, owner/R/reservations/fresh
audit/exclusions/publication, production fairness/durable attempts/legacy context
and commerce, receipts/files/transport/TOC/SQL acknowledgement/executor/quarantine/
coherent restore, capacity/cutover/full V1 remain OPEN. The dump-wide architecture
and fixed1GiB market/236,990,713,146B overall ceilings are unchanged.


R56 scoped PASS at5a533ac2ecb1789434f9ccfb4eacf15b6908ab72 closes the integrated
S13 descriptive-port result review. No concrete correctness/privacy blocker was
found in complete26-table traversal, actual EOF, cumulative accounting, borrowed
framing, whole-operation refusal, context/audit checks, one-shot sequence reporting
or caller-owned timeout/abort cleanup. This accepts only the private cfg(test)
bounded descriptive composition under the reviewed contract.

Reviewer independently ran exactly9authorized pure tests once each, verifying
regular owned nlink1 mode0700 executable/SHA before and after every invocation.
Required ancestry/protected inputs, exact kernel append/reconstruction, unchanged
original701 evidence, bounded packets/hashes/maps/exits, continuation-digest meaning
and63,824B total evidence were verified. PG/Cargo/Clippy/fmt remain inspected lead
and worker evidence, not independent reruns. Executable identity/source maps do
not attest independent compiler-to-frozen-source correspondence. Frozen HEAD and
clean inventory matched before/after; reviewer made no writes or artifacts.

S13's bounded descriptive result gate is now closed. No capture/backup/executor
worker or operational release follows. Authority/operator/role/private inventories,
sequence quiescence, arbitrary server/client physical envelopes, owner/R/reservation/
fresh audit/exclusions/publication, production fairness/durable attempts/legacy
context/commerce, receipt/file/transport/TOC/SQL acknowledgement/executor/quarantine/
coherent restore, capacity/cutover/full V1 remain OPEN. Both fixed ceilings and the
dump-wide architecture are unchanged. PG slot remains FREE; no new PG, live load,
normalization, adoption, activation, server management or retirement is authorized.
