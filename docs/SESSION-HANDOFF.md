# Edda session handoff

## Current: 31 October parser3 and collector recovery follow-up

Parser3 recognizes all event kinds in the 36 copied journals / 33,369 complete
records. SQL parser3 upgrades and read-only inventory reconciliation are committed;
the older conservative-parser checkpoint below is historical. Current coverage
and limitations live in [event support](JOURNAL-EVENT-SUPPORT.md),
[SQL upgrades](COMMANDER-PARSER-UPGRADE.md) and
[inventory audit](JOURNAL-INVENTORY-AUDIT.md).

The implementation loop added durable count-only collector source-absence
observations, retained truncation markers across empty/partial rewrites and
restart, and regular-file-only source opening (Unix no-follow/nonblocking).
Cursors/new file identities still commit only with captured records; pending
records remain deliverable when sources disappear. The collector suite now has
28 passing tests. [Recovery](COLLECTOR-RECOVERY.md) distinguishes observed
absence/replacement from explicit loss resolution and complete continuity.

Audit report schema2 adds bounded per-category snapshot/session/file boundaries
and interpreted transaction counts. The real-history result stays 117 matches,
nine mismatches and three initial unverifiable categories. All 126 comparable
categories followed session starts, including all matches; this boundary alone
does not explain discrepancies. No parser behavior was changed to hide them.
Private report: `.edda/results/journal-inventory-intervals-2026-10-31.json`.

Parser3 SQL/HTTP acceptance additionally proves a newer snapshot remains behind
a sequence gap through an owned API SIGKILL/restart. Closing the gap applies the
older consumption before the snapshot, preserves later costs/rewards and
survives duplicate delivery and another restart. Its focused owned-cluster test
and strict Clippy pass.

Integrated architecture checks, strict workspace Clippy and 244 ordinary tests
pass (201 explicit acceptance tests remain ignored in that lane). Evidence:
`.edda/results/collector-source-health-fast-2026-10-31.log`. The focused SQL test
was extended and passed after this integrated lane; it is not counted as an
ordinary test. No live service, enrollment, trust or credential was changed.

The next SQL history slice now passes all 33,369 copied records through an
isolated SQL/HTTP authority, with exact raw identities, full checkpoint parity,
a mid-replay API crash, duplicate retries and final restart. The receipt-free replay checkpoint
is 709,368 bytes; the current durable receipt-bearing checkpoint is 709,620 bytes
under the existing 1 MiB ceiling; 131 artifacts retain the raw
history. The default synthetic proof covers 1,033 records. All eight SQL API
process tests and scoped strict Clippy pass. See
[SQL history acceptance](JOURNAL-SQL-REPLAY.md); this does not establish collector
integration, full-history backup/restore or resolve inventory discrepancies.

Per-body receipt provenance is now implemented as optional checkpoint metadata
version1, with original per-event clocks for system/reference/name/scan/signals.
Legacy absent evidence remains unknown and keeps its encoding. New body receipts
survive actual filesystem/SQL API restart and MCP filtering without changing
source ages or freshness policy. All eight SQL API process cases, a bounded
backup/restore/rebind regression, architecture checks, strict workspace Clippy
and 247 ordinary tests pass (202 explicit acceptance cases remain ignored).
The full copied-history SQL run passed again with the enriched checkpoint.
Report schema2 fixes the earlier size-field ambiguity: `checkpoint_bytes` is now
the actual durable state, and `source_replay_checkpoint_bytes` is the receipt-free
preflight state. See [private reads](PRIVATE-READ-CONTRACTS.md) and
[SQL history acceptance](JOURNAL-SQL-REPLAY.md) for current evidence.

The next read-contract slice adds an opt-in positive-u32
`--private-source-max-age-seconds` setting, without changing persisted state.
Version1 policy uses source age strictly greater than the configured maximum;
receipt age never establishes freshness. Context flags track the confirmed
location, inventory flags are per category, and body flags are per evidence
event. Unknown/invalid/future source times stay unknown. Mixed-age inventory/body
roots stay null. Removing the flag on restart restores default unknown flags
with unchanged facts/receipts. MCP reconstructs only recognized policy metadata
and removes unsupported-policy or invalid-source freshness assertions.
Architecture checks, strict workspace Clippy and 250 ordinary tests pass (202
explicit acceptance cases ignored); all eight SQL API process cases, and the
final five MCP protocol regressions/scoped Clippy, pass. See
[private freshness](PRIVATE-FRESHNESS.md) for policy semantics and evidence.

The full copied-history recovery slice now passes all 33,369 records through
real backup, closed quarantine restore and explicit physical rebind. Checkpoint
bytes (709,620), original body receipts and all 131 raw artifacts are unchanged.
All ten target roles remain NOLOGIN without CONNECT, PUBLIC is closed, no service
login is copied, and no API is activated. One generated post-restore collection
applies once across a physical SQL-session reopen/tick; source journals and raw
history stay unchanged. The default synthetic variant passes as well. See
[SQL recovery evidence](JOURNAL-SQL-REPLAY.md), including the private aggregate
report `.edda/results/journal-sql-backup-recovery-2026-10-31.json`.

HTTP bearer rotation now has an explicit optional startup overlap document.
At most one previous token per existing audience is accepted until a fixed Unix
expiry, with a startup-derived monotonic cap and maximum 24-hour grace. All
active current/previous values must be distinct. Expired entries remain retired
across restart without requiring their old files. Previous-reader SSE closes at
expiry; current-reader streams continue. A real process proof verifies scoped
access, expiry, unchanged ingestion prefix on rejection, current-key retry,
duplicate delivery and retained enrollment/counts after restart. Shared/audited
scope failures refuse startup before state creation. This does not rotate SQL
passwords, enable services, reload files live or perform collector handover.
Architecture checks, strict workspace Clippy, 255 ordinary tests (203 explicit
acceptance cases ignored) and all nine SQL API process regressions pass. See
[HTTP credential overlap](HTTP-CREDENTIAL-ROTATION.md) for procedure/evidence.

A read-only existing commander-login audit is now available through
`runtime commander audit-login` and `audit_commander_login`. It shares enrollment's
identity/effective-permission/default checks, requires the exact profile and
operator authority, and does not create roles or change grants/defaults/CONNECT.
Five enrollment/audit cases, four boundary review cases, actual CLI acceptance
and scoped strict Clippy pass. This is the prerequisite for an explicit audited
service-CONNECT backup capture path; default backup refusal is unchanged.

The [explicit source service-CONNECT capture path](BACKUP-SERVICE-CONNECT.md)
is now implemented. A bounded version1 private authorization document declares
existing login/capability identities and the exact profile. Format4 permits
only audited nondelegating source CONNECT grantees; owner/object/default-ACL
allowlists and closed restore are unchanged. No source grants or enrollment are
repaired, revoked or copied. Four new isolated proofs, legacy/broad/lifecycle/
rebind regressions, synthetic recovery, two document-boundary tests and strict
Clippy pass. The fast workspace lane passed 256 ordinary tests with 209 explicit
cases ignored, before the final private-file test was added and passed separately.
The full 33,369-record recovery passed with exact 709,620-byte checkpoint and
131 artifacts, three source CONNECT exclusions, unchanged source database ACL,
ten closed target roles and exactly one post-restore delta. Private evidence:
`.edda/results/journal-sql-service-connect-recovery-2026-10-31.json`, matching
`.log`, `service-connect-backup-regression-2026-10-31.log` and
`service-connect-fast-2026-10-31.log` in the same results directory.

The next loop implements durable local collector pause/resume from the journal
specification. Offline admin commands require existing stopped state and share
its exclusive lock. An optional snapshot boolean preserves legacy encodings;
paused startup in both modes exits before credentials, sources or HTTP, while
library capture/batch/acknowledgement/enrollment mutation also refuses. Resume
does not clear a rejection and rejection retry does not clear pause. Exact
pending bytes/cursors/enrollment survive restart and explicit resume. All 31
collector tests, architecture checks and strict all-target collector Clippy pass;
the actual process proof uses synthetic local HTTP and verifies no acknowledged
reupload. Evidence: `.edda/results/collector-pause-2026-10-31.log`. See
[collector recovery](COLLECTOR-RECOVERY.md). This does not implement live process
control, source-loss resolution, stream handover or Windows power-loss acceptance.

The collector credential path now checks bounded regular input before opening,
uses Unix no-follow/nonblocking flags, and verifies identity/size/time through
the read. The actual binary rejects synthetic symlinks, directories, FIFOs and
invalid encoding within its deadline before new state or a receiver connection.
The normal ASCII/trim/4096-byte policy is preserved; existing permissions still
require explicit deployment protection. The 32-case collector suite and final
additional byte/encoding boundary unit pass, as does strict collector Clippy.
Evidence: `.edda/results/collector-credential-file-2026-10-31.log`. OS secret stores
and native Windows input/ACL acceptance remain open.

The next integration loop now passes all 33,369 copied records through the
actual collector binary into an explicitly bound isolated SQL authority. One
new local stream is initialized before immutable profile setup; no existing
stream is edited. A 2 MiB spool and unchanged profile/wire bounds preserve
source bytes, offsets, unique stable file IDs, exact index counts and ordered
parser3 parity. After acknowledged backfill, owned API SIGKILL/restart and
collector restart preserve all 131 artifacts, exact 709,620-byte checkpoint,
collector cursors/enrollment and source hashes, with no sending attempt or
reupload. Default synthetic history passes too. All ten SQL API process cases,
all 33 collector cases, architecture checks and strict scoped Clippy pass.
Evidence: `.edda/results/journal-sql-actual-collector-2026-10-31.json` and matching
`.log`, `sql-collector-regression-2026-10-31.log` and
`collector-final-regression-2026-10-31.log`. See
[actual collector acceptance](JOURNAL-SQL-REPLAY.md). This does not independently
validate game counts, combine backup with collector capture, benchmark resource
pressure or implement handover/platform acceptance.

The combined actual-collector recovery variant now passes the complete 33,369-
record chain through audited format4 backup, closed restore, explicit physical
rebind and one generated collection applied once across SQL-session reopen.
All 131 artifacts, the 709,620-byte checkpoint, original body receipts and actual
collector transport identities survive unchanged. Source database ACL equality,
three source-only CONNECT exclusions, ten inert target roles, no copied logins
and no service activation are verified. Default synthetic recovery and all eleven
SQL API process cases pass, along with architecture and strict scoped Clippy.
The copied run elapsed 313.600 seconds under concurrent work, not a benchmark.
Evidence: `.edda/results/journal-sql-collector-full-recovery-2026-10-31.json`
and matching `.log`, plus
`sql-collector-full-recovery-regression-2026-10-31.log`. This supersedes the
standalone variant's missing combined-backup limitation above. Source loss/
handover, measured combined pressure, database/OS credentials and target-platform
acceptance remain open.

The combined pressure audit found and fixed a worker behavior gap: restricted
claim resource refusal previously escaped as a trigger error and terminated
the worker. Resource-aware claims now idle with fixed reason codes under the
normal finite budgets, preserving operator/development behavior and the final
SQL trigger. Expiry/interest maintenance still runs while new leases pause;
known final-trigger resource refusals explicitly roll back, and unrelated SQL
errors propagate. The bounded actual-process proof uses one owned 20 MiB source
allocation against a fixed existing-bytes-plus-16 MiB budget. Receipt/public reads
continue, protected source/identities and queued metadata remain, and the same
worker completes exactly one attempt after removal/fresh observation. A separate
finite lease-expiry case fences old work without acquiring new work during
pause. All six combined cases, six durable queue cases, runtime/importer/bounds/
transaction regressions and strict scoped Clippy pass. See
[combined pressure](COMBINED-WORKLOAD.md) and [admission](RESOURCE-ADMISSION.md).
Logs are `.edda/results/combined-resource-pause-2026-10-31.log` and
`resource-pause-{combined,durable,runtime}-regression-2026-10-31.log`. This is
source-budget pressure, not physical ENOSPC or representative WAL/temp/RSS/CPU
acceptance. No live policy, source, role or worker was changed.

The next storage-failure loop adds a real per-extractor `EFBIG` output fault:
only the owned child receives an 8 KiB file-size limit with SIGXFSZ ignored.
A bounded gated synthetic source keeps it live while private receipt/public
queries progress. The ordinary output-write error leaves no published/registered
source, removes owned staging and retains the same reservation. Receipt/queries
progress again; explicit release/observation/retry then publishes a full 128-body
source and one restricted import, preserving exactly 22 private facts / 20 units
and the existing public identity. All seven combined cases, four acquisition
regressions, strict scoped Clippy and freshly rebuilt siblings pass. Evidence:
`.edda/results/combined-extractor-write-failure-2026-10-31.log`,
`combined-storage-failure-regression-2026-10-31.log` and
`storage-failure-acquisition-regression-2026-10-31.log`. See
[storage isolation](COMBINED-WORKLOAD.md). This does not establish host ENOSPC,
PostgreSQL WAL/temp exhaustion, failed fsync, power loss or Windows acceptance.

The native PostgreSQL temp-budget loop now passes a real first-attempt spill
failure at the final public-import checkpoint under the owned fixture's existing
16 MiB temp-file limit. Bounded native ERROR/exception-marker evidence is required;
the entire catalog merge/receipt/attempt checkpoint rolls back, temp files are
removed and source identity remains exact. Private receipt/public reads progress
before and after failure. The same restricted worker uses normal backoff/new
fence and completes attempt two, producing one public generation and exactly
22 private facts / 20 units without rewriting deadlines or outcomes. The focused
crash/temp cases, all eight combined cases, strict scoped Clippy and architecture
checks pass. Logs: `.edda/results/combined-postgres-temp-failure-2026-10-31.log`
and `combined-native-temp-regression-2026-10-31.log`. See
[native temp failure](COMBINED-WORKLOAD.md). This is a controlled fault query,
not representative temp/WAL sizing or physical ENOSPC/power-loss acceptance.

Reassessment after concurrent companion-file/configuration commit `8aadb88`
reproduced a backup regression: even the API's empty `companion/` directory
caused `unexpected archive root entry refused`. Format5 now preserves that
separate authority, including immutable market history from `62f626b`, exact
envelope bytes/clocks and empty directory presence. Enrollment/profile binding,
existing composite limits, strict envelope/retention/hash checks and refusal of
scratch entries/links remain enforced. The Commander snapshot encoding stays
journal-only; absent companion authority retains older manifest formats.
Restore remains CONNECT-closed and quarantined pending explicit physical rebind.
See [companion recovery](BACKUP-COMPANION-RECOVERY.md).

The actual collector/HTTP recovery proof passes 1,033 generated records with two
latest files and two immutable market observations, exact payload/receipt bytes,
closed roles, unchanged source ACL/raw/checkpoint and one post-restore delta.
All eleven SQL API process cases, thirteen broad/Commander/lifecycle/rebind
backup cases and scoped strict Clippy pass. Fixtures explicitly ignore ambient
operator TOML with `--no-config`. Evidence is under
`.edda/results/companion-backup-*-2026-10-31.log`. Final closeout additionally
passes all 33,369 copied records / 36 files through format5 actual-collector
recovery, preserving all 131 raw artifacts, the 709,620-byte checkpoint and four
companion observations. Closed roles, unchanged source ACLs and exactly-once
post-restore delta checks pass; elapsed time 330.709 seconds is not a benchmark.
Evidence: `companion-backup-full-collector-recovery-2026-10-31.{json,log}` under
the same private results directory. Offline architecture boundaries pass too.

At the user's request, this implementation loop stops after the companion
recovery and full-history closeout commits. Concurrent construction-depot work owns API/MCP hooks,
`legacy.rs`, `sql_backend.rs` and Commander `online.rs`; there is no ownership
conflict with this backup change. Its proposed bounded volatile index introduces
no disk namespace/checkpoint fields. SQL catch-up must remain fenced to the
active authority/generation/profile/stream and processed prefix, rebuilding on
scope/generation change or a backward fence rather than merging stale cache.

Next substantial work remains explicit
collector handover/loss resolution, undetected middle-only source rewrites,
checkpoint lifecycle, native Windows acceptance and representative combined
resource/storage pressure. Keep the separate public catalog/ingestion remaining
contracts in [the acceptance matrix](CORE-ACCEPTANCE.md); these slices do not
complete the whole milestone. The following checkpoint and implementation notes
retain earlier evidence and are historical where superseded above.

## 31 October 2026 acceptance checkpoint

See [OPERATIONS-CHECKPOINT.md](OPERATIONS-CHECKPOINT.md) for the latest local
verification. The user authorized the proposed real-history/release preparation
work and a Git baseline. The 36 copied journals remain ignored in `.edda/journals`.
The isolated collector/API replay passed all 33,369 records, byte/offset/digest
fidelity, restart consistency and no-reupload checks. The existing conservative
reducer reports 28,647 unsupported events and all inventory categories incomplete;
no parser behavior was changed. Fast (223 passed), process (30) and PostgreSQL
(74 selected invocations) lanes pass. Public SELECT-only sample acceptance still
passes at generation9; a fresh bounded EDSM regional attempt returned503 and
published no artifact. Windows native packaging now has an explicit PowerShell
script, but the Mac still lacks the target/linker and no remote Windows endpoint
was supplied. No live migration, service restart, trust or credential change
occurred. The older implementation-loop and deployment notes below are historical
context; the next useful task is actual event interpretation or native Windows
release validation, rather than repeating the completed crate split.

## Current: autonomous core implementation loop

The user redirected work from voice experiments to the core material-query
milestone, then explicitly requested an implementation loop for the rest of the
current specs. An active goal tracks that work. Use `specs/` as authoritative;
the v0.3 document is historical. Explicitly deferred/design-only features remain
deferred. No further voice work belongs in this loop.

The full contract/evidence matrix is now
[CORE-ACCEPTANCE.md](CORE-ACCEPTANCE.md). It distinguishes tested slices from
remaining contracts; a file or migration compiling does not establish acceptance.

Latest integrated increments after the crate split:

The user flagged slow progress. Batch implementation and documentation; use
focused acceptance per change, then one integration pass after shared code settles.
The next public batch is accepted: EDSM5 source ownership, context/body read
schema2, public transaction guards and watermark selector33. Root integration
passes six runtime selector/review/sentinel cases, five API audience cases,
five SQL API process cases and five MCP protocol cases. Public SQL regression
and scoped strict Clippy also pass. See [EDSM provenance](SOURCE-EDSM-PROVENANCE.md),
[private reads](PRIVATE-READ-CONTRACTS.md) and
[watermark selection](CACHE-WATERMARK-SELECTION.md). Selector33 preserves frozen
metadata through real restore with all six roles inert and CONNECT closed;
completed receipts survive resource refresh while unfinished plans remain fenced.
Its SQL checksum is b4dc9305934842cd873f58947bc18e3f7a8a2e93a2264d46d1e034104a03f77e.

In progress: optional parser-upgrade32 with an immutable authority-transition
ledger and real crash recovery, bounded recoverable source quarantine34, and
optional direct TLS with explicit collector CA trust. No feature is activated
in live services. Root owns public grants/integration and central evidence;
private32 changes to runtime/backup must be coordinated. Do not claim these
in-progress contracts accepted before their focused and integration gates.

- Both raw provider adapters now reject repeated decoded object keys before
  `serde_json::Value` can hide invalid earlier IDs or percentages. Provider
  normalizers are revision 4; capability declaration 2 records finite key/depth limits,
  and no old prepared artifact or minimum policy is rewritten. Scoped ordinary
  tests (35) and two actual measured EDSM extraction/restricted-import proofs pass.
  See [raw source JSON](SOURCE-RAW-JSON.md). EDSM cross-wrapper timestamp
  ownership and upstream terms/completeness remain separate open issues.
- [Inventory read schema2](INVENTORY-PROVENANCE.md) adds at most three category
  evidence entries: actual source time, receipt time, sequence and understood
  event kind. It prevents a new Encoded event from making an old Raw snapshot
  appear fresh. Source/receipt ages and completeness stay separate; absent
  evidence and unconfigured stale policy stay unknown. Existing count fields
  remain, and the global timestamp is explicitly labeled as legacy scope.
  Exact legacy checkpoint bytes without the optional metadata remain unchanged;
  populated new checkpoints require current codecs and do not support old-binary
  downgrade. State, actual filesystem/SQL API restart, MCP privacy/u64 and replay
  proofs pass, with no SQL grants or live changes.
- [Combined importer recovery](COMBINED-WORKLOAD.md) now keeps actual SQL API
  journal receipt and restricted public searches live during a precommit pause,
  after an owned importer SIGKILL and through natural lease recovery. Two
  attempts publish one public generation with four systems/64 bodies, while
  22 private raw records produce exactly 20 material units. The integrated run
  passes in 15.86 seconds and verifies cleanup; it is not a performance/pressure claim.
- Optional [abandoned-build lifecycle31](COMMANDER-ABANDONED-BUILDS.md) passes
  four focused owned tests, one independent terminal-metadata/snapshot review,
  two actual Rust CLI tests and prior recovery regressions. Actual Snapshot v3
  backup/quarantine-restore/rebind retains empty and partial aborted identities.
  It releases only derived resident slots and preserves finite metadata, raw
  facts and checkpoint proofs; no policy raise or live activation occurs.

Ordinary workspace tests, strict workspace all-target Clippy, public SQL and the
affected legacy backup/rebind/online/transaction suites pass at this checkpoint.
The later independent review target also passes its test and scoped strict Clippy.

Migrations 12–21 now have integrated isolated SQL acceptance: closed cross-owner
ports, scoped NOLOGIN roles, real-login cache/importer/reader proofs, audited
generation adoption, bounded leased imports and durable pending-generation
fencing. Importer proofs cover raw-byte SHA/projection parity, scope/capacity,
deferred commit/forced-immediate attacks and real worker SIGINT/kill/retry.
Unexpected authenticated generation evidence now invalidates protection and
persists a bounded reconciliation marker without adopting new coordinates.
Only explicit audited CAS adoption clears it.

Subsequent focused increments now pass: bounded operator BroadScan 22,
explicit-only commander metadata/replay/profile 23/24, and strict equivalent
body-tier reconciliation 25. The latter reproduces and fixes hidden retained
composition without filling corrected unknowns or guessing legacy fingerprints;
both owner and restricted ports, upgrade fencing and the 50k natural GiST plan
pass. See [BODY-RECONCILIATION.md](BODY-RECONCILIATION.md).

Startup review found and fixed dormant SET ROLE access: cache/importer and
commander verify the bound capability independently of inherited login grants;
public MCP reader audits its bounded role closure. Bound elevated attributes,
private columns, delegation and managed-owner reuse cannot hide behind
NOINHERIT. Public/private role identities are distinct in either setup order.
Failed audits restore metadata transaction settings. New real-login review
proofs and existing privilege/parameter/search-path proofs pass; the reader
closure's final legacy-login/protocol compatibility and CASE-guard review pass.

Optional [authenticated MCP HTTP](MCP-HTTP.md) now has fixed static scope,
distinct inbound authentication, exact Host/Origin checks, bounded stateless
official transport and direct upstream clients immune to ambient proxy routing.
Default stdio and host configuration stay unchanged. Bounded readiness probes
recover through an owned PostgreSQL stop/restart and remain available for public
queries while private API/demand are offline. No TLS proxy/client integration,
cloud registration, external ingress or voice behavior was activated.

The [combined workload](COMBINED-WORKLOAD.md) now passes in legacy and optional
SQL authority modes. The SQL sample completes 16 public jobs, 322 private raw
records and 127 searches; 49 searches and private receipt progress overlap active
leases. It records 22.87 ms search p95, 278,609,920 bytes sampled summed RSS, CPU,
WAL and storage. Separate warm runs are not a controlled comparison; shared
pages may be counted twice and peaks missed. No quotas, galaxy fit or SLA is
established. Ordinary workspace tests and strict workspace all-target Clippy
pass after the five-crate extraction, with integrated public SQL, role/API/MCP,
backup/rebind and focused lifecycle30 suites. See
[crate boundaries and compatibility evidence](CRATE-BOUNDARIES.md).

Resource migrations 20/21 have acceptance for explicit same-host/local
volume policy, actual database/free-space observation, high/low hysteresis,
unknown/stale refusal, conservative reservations and guarded dry-run planning.
Default acquisition and registration use canonical measured roots, finite
byte/deadline commitments and pre-publication checks. Errors retain commitments
for explicit recovery. No policy is inferred. See
[RESOURCE-ADMISSION.md](RESOURCE-ADMISSION.md) and
[ACQUISITION-RESOURCES.md](ACQUISITION-RESOURCES.md).

Optional [Broad renewal 29](ACQUISITION-RENEWAL.md) is accepted with unchanged
byte/row caps, short live leases and an absolute execution budget <= 86,400 s.
Fresh measured observations, fixed host/policy, CAS fences and shared terminal
cancellation/expiry prevent resurrection after late/lost acknowledgements.
Current and session operator checks run before observation; raw `BEGIN` is refused.
Five process/API, three hash/receiver/cancellation and eight independent review
proofs pass, including actual pressure after renewal and explicit same-plan
zero-replay recovery. Other acquisition CLIs remain finite; no hours-long stress
or production cap increase is claimed. No runtime grants were added.

Collector/private-reader/interest audience separation passes API/router and three
audience process tests and real journal process acceptance. Core Python
verification/read/token scripts now have tested Rust replacements with explicit
optional live modes; see [RUST-VERIFICATION.md](RUST-VERIFICATION.md) and
[LOCAL-MAINTENANCE.md](LOCAL-MAINTENANCE.md). The Rust launcher now owns companion
configuration/process launch, with minimal shell host-path delegates; standalone
reader SQL setup is retired into its catalog-owned Rust port. Its three inert
process tests pass. The source contract records safe failures/capabilities and
provider-specific revision 4. Spansh's revision 3 unit correction remains:
unresolved arrival units stay unknown.
The [EDSM identity increment](EDSM-PAIRED-IDENTITY.md) reproduces and fixes
matching game addresses hiding malformed/conflicting provider IDs. All supplied
IDs validate, and every common ID must agree. Seventeen source tests and the
actual measured extractor/restricted-import proof pass: old revisions remain
readable but cannot satisfy an explicit revision 3 request. Existing minimum
revision policies are not raised automatically.
Dense/sparse query plans use natural GiST narrowing and candidate-only body
projection. Storage and query samples are measurements, not galaxy capacity.

Public address/name search centers now pass typed/SQL/actual MCP proofs. They
resolve once, reject mixed selectors, return bounded ambiguity/unavailability
without material queries or hydration and fence the lookup/query generation
gap. Public selectors need no private API. Collector recovery now passes thirteen
local and four process tests: bounded durable rejection report, exact offline
retry, unchanged records/sequences, safe diagnostics, jitter, cancellation,
credential bounds and private new Unix state files. See
[COLLECTOR-RECOVERY.md](COLLECTOR-RECOVERY.md).

Optional authenticated receipt status now composes into `get_cache_coverage`.
The HTTP read binds principal/configured commander, hides foreign UUID existence,
returns bounded distinct job-state counts/canonical times and mutates no intent,
rate or protection. Status outage/auth/timeout preserves fixed public coverage;
MCP SQL remains read-only. SQL/HTTP and restricted MCP proofs pass; see
[HYDRATION-STATUS.md](HYDRATION-STATUS.md). No new SQL grant/migration belongs
to this read increment.

An owned private-Unix PostgreSQL fixture now proves clean restart/crash,
canceled-import rollback, bounded-pool exhaustion/reuse, stable IDs/checkpoints,
new-fence lease recovery and cleanup with fsync enabled. Offline backup/restore
proofs now pass, including RLS, raw replay, preserved ACLs/owners, completed
job receipts/fences, natural expired-lease recovery, actual API state rebuild/
duplicate receipt and failed-restore quarantine. The extended backup slice now
supports bounded BroadScan history with migration 26 review fields. Its actual
interrupted-scan restore, wrong/stale resource/CAS, legacy empty22 compatibility,
failed-restore quarantine and exact resumed-prefix proofs pass. Restored
unfinished scans remain inactive until explicit host review. Commander schema/
authority recovery now has a separate format3/quarantined-rebind proof below. See
[BACKUP-BROAD-RECOVERY.md](BACKUP-BROAD-RECOVERY.md).
Bounded operator BroadScan (22) and the separate
commander reducer/index/checkpoint/generation foundation (23/24) have focused
acceptance. The latter
preserves filesystem raw as the sole content authority, leaves the optional SQL
raw mirror nonauthoritative and does not switch API default authority yet.
Shared `edda-files` now provides atomic no-replace publication on Darwin/Linux.
Backup, extractor/region output, collector immutable snapshots and API enrollment/
raw batches use it on Unix; derived processing metadata retains replace mode.
Existing targets/dangling symlinks survive. Windows legacy paths remain unchanged
pending native proof. Helper, collector, API29 ordinary tests (one timing ignored),
importer6+acquisition4 and backup/review proofs pass. Ordinary workspace tests,
strict whole-workspace Clippy, public SQL integration and API/MCP process suites
pass after the crate extractions. Success for a slice does not complete the whole
specification.

The last verified live edda-dev state was migration 11, catalog generation 9.
Migrations 12–31 and role/resource configuration are exercised only in disposable
databases. The four real Polonium results still pass MCP protocol verification.
No live roles, login, policy, controller, interest credential or MCP demand
connection were configured; existing collector/ingestion/speech processes were
not restarted. New API/launch defaults require a separate reader credential;
this has not been deployed into the existing shared-credential process.
Commander23/24/27/28 remain explicit-only, outside default public runtime
migration and never applied to live edda-dev. Prepared private authority is now
supported by separately verified backup format3, without automatic activation.

Next: remaining typed private/read contracts,
stream handover/rotation and remaining MCP/runtime contracts. Representative
resource pressure and target-platform acceptance remain open. The full goal stays active. Do not request new
permissions while the user is away.

Commander receipt-authority migration27 now passes integrated receipt/retry,
adversarial and actual API process acceptance. One metadata-only SQL/FS intent,
disk-backed extents, independent hash/reducer ticks and an explicit no-fallback
physical authority marker preserve filesystem raw as sole content authority.
Five receipt process-stop boundaries and four actual HTTP audience/pressure/
outage/restart scenarios pass. The marker is rechecked under store.lock so
concurrent preparation cannot allow legacy appends. Default legacy mode remains.

Backup format3 supports prepared private23/24/27 and completed28 authority;
restores retain quarantine and closed CONNECT with ten inert owner/capability
roles. Explicit physical rebind28 rotates authority and source generation,
preserves the verified checkpoint without applying inventory deltas twice, and
resumes safely after seven actual process-exit boundaries. The two-cycle
`backup_rebind` proof passes actual dump/restore/rebind/append/rebackup/rebind.
No credentials, CONNECT grants, cache adoption or service startup are automatic.

Independent transaction review reproduced implicit commits from raw caller
BEGIN in commander backup audit, runtime audit and role configuration. Guards
now distinguish an idle backend from raw/manual transactions before work;
SQLx-owned nested audits still compose. Top-level dump/restore requires an idle
connection. Writable/read-only sentinel, rollback, no-output and metadata
integrity regressions pass. Scoped SQL login enrollment is now Rust-owned and
passes three real-login/atomic-refusal/transaction tests, four independent
foreign ACL/default/session reviews, one actual CLI proof and the four actual
API process scenarios. Standalone runtime migration also refuses raw `BEGIN`;
storage reports require idle connections. Four integrated transaction regressions
pass. Optional lifecycle30 has focused operator, independent review and backup
acceptance. Its five actual dump/restore/rebind
cycles now pass with Snapshot v2: explicit policy retains up to 8 metadata
identities while no more than 4 resident payload slots are used. Pruning only
retired payloads preserves hashes, raw/index/receipt facts and generation
identities. Subsequent material deltas remain exact; target roles and CONNECT
remain closed. Policy/plan CAS, protected references, pruned-read refusal and
allocation bounds pass. Abandoned builds now have the separate optional31
workflow above; raw budget/retention policy, handover, physical space reclamation
and platform/scale acceptance remain open.
See [lifecycle30](COMMANDER-CHECKPOINT-LIFECYCLE.md) and
[five-cycle backup evidence](BACKUP-CHECKPOINT-LIFECYCLE.md).

The user subsequently prioritized finishing the crate splits. All five are now
extracted: `edda-pg-session`, `edda-prepared-source`, `edda-commander-state`,
`edda-journal-archive` and `edda-http`. SQL ownership, application authorization,
timeout policy and archive authority stay with their existing components.
Compatibility reexports, exact archive/checkpoint byte proofs and process suites
pass. Independent review restored ingestion's one-second idle-probe deadline;
an owned-cluster lock-contention regression covers both creation and renewal.
The production graph is acyclic, and the collector dependency closure remains
collector, file primitives and journal protocol only. See
[CRATE-BOUNDARIES.md](CRATE-BOUNDARIES.md).

Before that priority change, the user authorized preparing a new Windows
collector package first, then restarting services. This session has performed
neither step: the host lacks Windows Rust targets and linkers, so there is no
new executable or deployment package. No install or credential change occurred.
See [Windows build evidence](WINDOWS-COLLECTOR-BUILD.md). The last read-only API
readiness probe returned ready, while the default `.edda/reader.token` was absent;
deployment still requires the separate reader credential and client configuration.
Do not report an unbuilt release as ready or restart ahead of that preparation.

The collector now passes 13 local and six process tests, including a controlled
2 MiB full-spool outage, kill/restart, missing-source prefix delivery and restored
uncaptured-tail recovery. Exact raw/IDs/sequences remain stable; accepted data
is not uploaded again. A validated empty receipt retries with jitter only in
continuous mode. Missing checkpointed files emit a count-only warning deduped by
observed count; no source-completeness or persisted loss reconciliation is invented.

[Journal HTTP bounds](API-HTTP-BOUNDS.md) now authenticate before body decode,
limit upload work/physical connections and expire incomplete input. Actual ingress,
audience and journal/SSE restart proofs pass. Unix socket reuse preserves restart
behavior; Windows keeps its default exclusivity. Independent worker-cancellation
review and bounded legacy read offload pass, preserving timer/liveness progress
and retaining capacity after caller cancellation. API29 ordinary tests and
audience/ingress/journal-SSE process proofs pass. Live services remain untouched.

The user cannot approve permission prompts while away. Use already-approved
Cargo build/test/clippy commands, the catalog CLI and Rust regional preparer.
Do not launch commands or UI actions that require a new approval. Record an
unexpected access requirement and continue independent implementation/testing.
Do not broaden grants, disable sandboxing, or restart live services to get around
this constraint. Repository edits and isolated tests remain authorized.

The user requires maintenance workflows to end up in Rust. Regional preparation,
verification, secure token creation and private reads now have Rust commands.
Minimal shell host-path delegates remain; cloud/voice Python is excluded from
this loop. The user explicitly authorized parallel agents for independent work.

Progress/checklist:

- [x] Audited source-generation adoption: explicit operator CAS on policy,
  interest and old/new generation; private bounded before/after audit; atomic
  guard invalidation. Runtime cannot adopt or read audit. See
  [INTEREST-RECONCILIATION.md](INTEREST-RECONCILIATION.md).
- [x] Material filters and paging: inclusive composition/temperature/arrival
  bounds, true/false/any landability, deterministic cursor tied to normalized
  query/center/page size/catalog generation; malformed or stale cursors fail.
  Isolated SQL and actual MCP proofs include full unsigned address boundaries.
  See [MATERIAL-QUERY.md](MATERIAL-QUERY.md).
- [x] Importer process SIGINT and kill/restart proof with natural short lease
  expiry and newer fences, no partial public/checkpoint publication. Added a
  final wall-clock fence after checkpoint/guard writes; a delayed checkpoint
  cannot publish expired work. Restricted importer merge capability is now
  accepted with separate direct-SQL/commit proofs. Rust journal verification replaces
  `check-journal-integration.py`; Windows power-loss acceptance is still open.
- [x] Operator-only Rust storage report measures heap/TOAST/index/database
  bytes, optional deadline-bounded fixed catalog counts and aggregate declared
  source costs. Read-only real sample remains generation 9. See
  [STORAGE-MEASUREMENTS.md](STORAGE-MEASUREMENTS.md). Aggregate RAM/WAL/disk
  headroom and throughput remain partial. Explicit resource admission and guarded
  watermark dry runs now have focused acceptance.

- [x] Cache/runtime role increment: fixed-search-path SQL mutation functions,
  no arbitrary guard installation, protected permanent tables, current/session
  credential verification, minimum-interest RLS and frozen demand validation.
  Actual isolated cache/importer-stage/reader login connections verify allowed
  capabilities and denied writes/private reads/owner assumptions, including
  temporary metadata shadows. Importer public projection runs only through the
  now-tested catalog-owned leased port.
- [x] Real controller process proof: default operator startup refusal, restricted
  HTTP admission, graceful restart/idempotency and confirmed in-flight process
  kill/transaction rollback. Tests kill only their own disposable child process.
- [x] MCP post-query intent: normalized typed suggestion, independent bearer,
  configured namespace/minute retry key, opt-out and honest side-effect metadata.
  One-second admission sub-budget follows the nine-second query budget. Actual
  MCP/HTTP/restricted-SQL protocol proof covers coalescing, rate/budget rejection,
  wrong credential, outage, timeout and cancellation without losing query results.
  Workspace tests and Clippy, seven catalog SQL proofs, six ingestion tests,
  seven cache tests, runtime real-login proof, controller process proof and both
  MCP protocol proofs pass. Maintenance additions are Rust. No live role/profile
  activation occurred.

### Earlier core increments (historical checkpoints)

The following retains evidence and limits at each earlier increment. Current
status and next work are at the top of this document.

- [x] Add `search_bodies` to local MCP: material, exact radius, limit, optional
  explicit coordinates; default to last confirmed API position, retain separate
  source/receipt ages, partial coverage and provenance. No source downloads or
  synchronous hydration; nine-second query plus one-second optional intent budget.
- [x] Restricted public PostgreSQL query role `edda_material_reader`, no catalog
  writes/private grants. MCP refuses owner/admin/writable roles. Local start
  helper defaults to this role and edda-dev (environment overrides available).
- [x] Rust bounded EDSM operator preparation, shared extraction library, serial
  requests, byte/system caps, nearest-system selection and atomic publication;
  explicit regional-acquisition metadata in query coverage.
- [x] Real Rust one-system acquisition for HIP 76875, 45 reported bodies, loaded
  into edda-dev from `.edda/regions/hip76875-rust-single-system/extracts/000`.
  Four landable Polonium bodies in the source: B 4 (0.64%), AB 6 b (0.53%),
  AB 6 g (0.52%), AB 6 f (0.49%). This is one-system coverage, not a region.
- [x] Isolated MCP/API/PostgreSQL proof: discovery/search, position changes,
  explicit centers without commander location, missing-position rejection,
  partial/empty coverage, source ages, argument bounds and reader-role isolation.
  Nineteen focused Rust tests and scoped Clippy passed. CLI test-token names
  now have an atomic counter to prevent parallel collisions under coarse clocks.
- [x] Real-data MCP protocol proof in Rust: `cargo test -p edda-mcp-server
  --test catalog_protocol -- --ignored`. Independently compares all four public
  HIP 76875 Polonium results to the prepared extract, with explicit coordinates
  and no private API dependency. Result artifact:
  `.edda/results/material-mcp-hip76875.json`. Maintenance reader setup now also
  has a Rust command, `edda-catalog-cli configure-reader`.
- [x] Domain increment: string-serialized unsigned system addresses, distinct
  internal/body/opaque IDs, validated units/counts/material keys, explicit
  presence and versioned observation references. Source normalization and
  catalog ingress use typed addresses/units without changing JSON wire shapes.
  The 28 raw definitions were checked against EDCD/FDevIDs material.csv;
  unknown keys stay unresolved.
- [x] Catalog integrity increment: checksummed migration 0003, canonical raw
  definitions, unresolved material facts, observed system/body-name aliases,
  same-system parent FKs, preserved unresolved barycenters, batch cycle/duplicate
  detection and versioned whole-observation reconciliation description.
  Rust disposable-database test verifies migration retry, SQL/domain registry
  equality, unknown material retention, alias/parent relations, cross-system FK
  rejection, cycle/unit rejection and rollback. New `edda-test-support` owns
  disposable test DB lifecycle only, with cleanup even on panic. Migration 3
  was subsequently applied atomically to edda-dev; live services were untouched.
- [ ] Domain/catalog: typed IDs/units/material registry, aliases/tree validation,
  versioned reconciliation, source-relative coverage, protected detail eviction.
- [x] Coverage/retention foundation: checksummed migration 0004, a catalog
  generation, explicit per-source/system/tier field coverage with unknown-time
  counts, and unhydrated/partial/complete/evicted states. Complete point scopes
  never certify regional completeness. Coordinate source time stays distinct
  from body observation time and completion/import time.
- [x] Bounded persisted eviction plans and catalog-owned mutation ports. Private
  `edda_retention` stores only guard system IDs/reasons, revisions and plan
  metadata; ordinary catalog readers have no access. Planning and execution
  require an unexpired complete protection projection bound to the current
  catalog generation. Pins, commander-protected systems and active leases are
  excluded. Changed/expired plans and guard revisions are rejected. Row/system/
  lease/history caps are finite. Permanent identities/coordinates/name aliases
  and import history survive; deletion and coverage downgrade are atomic.
- [x] Retained artifacts can rehydrate evicted fields with stable body IDs and
  original source times. Rehydrating one source does not complete an overlapping
  source's coverage. A material-retention flag distinguishes evicted composition
  from source-reported empty material lists. Search now returns generation and
  source-tier status counts and explicitly reports empty results with evicted
  material detail.
- [x] Rust operator commands: `edda-catalog-cli coverage --system-address ...`
  and `prune-retention-plans` (dry run by default; bounded old completed/expired
  plan history only). Isolated Rust retention tests cover dry-run behavior,
  pins/regions/leases, stale/expired plans, missing/expired protection, row budgets,
  atomic source-coverage rollback, unchanged source times, overlap, stable
  identities, idempotent execution, replay and bounded history cleanup.
  Workspace tests, workspace Clippy, explicit PostgreSQL tests and the real-data
  MCP protocol proof pass.

Migration 4 and the additional public coverage SELECT grants were applied to
edda-dev through the approved Rust catalog CLI. Both existing public extracts
were re-audited (45 HIP 76875 bodies and 31 at the earlier reference), without
rehydration/deletion or a service restart. Catalog generation is now 3. HIP
76875 body details/materials remain partial; coordinates are source-point
complete with unknown coordinate observation time. The live retention guard
snapshot remains incomplete, so eviction is disabled. **Cache policy/controller
integration and restricted service-role mutation functions remain required;
these catalog ports alone do not complete the cache/runtime specs.**
- [ ] Ingestion: immutable artifact/run metadata, bounded staging, durable jobs,
  source waits, fencing leases, bounded retries and recovery.
- [x] Catalog migration 7: active normalizer revision per immutable upstream
  snapshot/system/system-or-body family, including paired coordinate input
  digests. Activation and canonical names/coordinates/tree/coverage commit
  together. Invalidated coordinates are removed with an audit; superseded
  parser evidence cannot remain forced. Historical projections stay retained.
  Coverage separates active/legacy/superseded from physical retention. A
  normalizer-only revision gets distinct immutable identity even if output is
  unchanged. Rust SQL proof covers both import orders, corrected timestamps,
  invalid coordinate/override removal, regional isolation and unchanged retries.
- [x] `edda-ingestion`, migration 8, immutable bounded prepared-source registry,
  separate access state, exact scope/tier work, coalescing, priority/reasons/
  policy/freshness/generation, source waits, atomic claims, fenced finite leases,
  bounded backoff/retries and persisted attempts/checkpoints. No journal reads,
  downloads, automatic full scans or gzip-offset claims. Catalog scoped loader
  pins the manifest hash and validates all stream bytes/counts before committing.
- [x] Catalog merge savepoint and job checkpoint share one outer transaction;
  wall-clock lease/fence checks occur after the merge. Disposable SQL tests
  delay a merge past lease expiry and inject a checkpoint failure after merge;
  neither publishes catalog rows/coverage/generation. Tests also cover concurrent
  unique claims, two-lease cap, stale retries, requirement changes, source waits,
  retirement protection, file replacement/repair, exact scope and tier upgrades.
  Lease changes invalidate retention guards transactionally. Unadmitted material
  reads are unhydrated, distinct from eviction.
- [x] Rust operator executable `edda-import-work` in the importer package; the
  same commands are available through approved `edda-catalog-cli ingest`.
  Source registration, bounded request documents, status, source retirement and
  finite job/time/idle worker loops are implemented. Ctrl-C cancels transactions;
  actual process-kill/restart acceptance remains outstanding. Legacy EDSM UTC
  date strings in real prepared data are accepted; unknown times stay unknown.
- [x] Real public proof: source
  `779313be7110bf7e21a0dcdf2c302975d4df557d1fca47001800fe2f5b1822da`,
  job `a989e26b-871f-4416-b5fe-d1f38ea159b0`, fence/attempt 1, completed with
  20,125 bytes, one system, 45 bodies, zero unresolved identities and zero
  additional merges. Existing artifact references remain stable. Evidence is
  `.edda/results/durable-ingestion-hip76875.json`; operational guide is
  [DURABLE-INGESTION.md](DURABLE-INGESTION.md). The existing four public material
  candidates still pass the restricted-reader MCP protocol proof. Workspace
  tests, all six explicit catalog SQL tests, all four ingestion tests, workspace
  Clippy and format checks pass.

The overall ingestion checkbox stays open: full operator source scans with
frozen cache admission/staging, storage/resource measurements, restricted SQL
roles and process/backup/restore checks still need implementation. Prepared
sources are capped at 64 MiB, 64 systems and 100,000 bodies; registry/history and
retry/lease limits are finite. These bounds do not demonstrate full-galaxy scale.
- [x] Catalog identity/read increment: migrations 0005/0006, exact namespaced
  provider aliases and immutable system/body identity evidence. Provider-only
  records without established game identity are retained unresolved, never
  merged by name. Explicit `reconcile-extract` can attach them once exact aliases
  are established. Body quarantine keys include system scope. Known identities
  may have unknown coordinates; no zero position is substituted.
- [x] Public coordinate/name projection uses source observation time, source
  digest and artifact tie-breaker (`source-coordinate-v1`). Coordinate changes
  retain source evidence and an actor/reason/generation audit. Operator
  `select-position` chooses an existing public observation only, with a generation
  check; `resume-position-policy` restores automatic selection. There is no free
  coordinate input to this mutation port. Legacy identity backfill is labeled
  `legacy_public_projection` until re-audited from a verified extract.
- [x] Bounded consistent read ports: exact address/name/provider resolution,
  ambiguous alternatives, public system/body attributes, composition provenance,
  conflict indicators, retained identity stubs and source coverage. Name evidence
  and coordinate evidence are distinct. Point/name/body evidence indexes are
  in place; selector modes use separate fixed queries rather than a global OR
  scan. The selected body tree is checked across source observations, with
  row/byte bounds and transactional rollback on a mixed-source cycle.
- [x] Local MCP now advertises nine read-only tools, adding `get_system`,
  `get_body` and `get_cache_coverage` to the prior six. The Rust real-data MCP
  proof verifies actual provider-key, address, system/body, composition and
  coverage calls. Python regression inventory was updated and passes; remaining
  Python verification migration is still outstanding. This already-running host
  conversation may retain its older tool inventory; fresh subprocess discovery
  is independently verified.
- [x] Normalized public extraction format 2 preserves optional provider IDs and
  unknown game identities; version 1 remains readable. Windows journal transport
  is unchanged. Source unit tests cover provider-only API pairs and reject
  conflicting IDs even when display names match. Disposable SQL tests cover
  ambiguity, quarantined recovery, cross-system isolation, reverse import order,
  coordinate overrides/stale mutations and mixed-source tree cycles.

Migrations 5 and 6 and public lookup SELECT grants are applied to edda-dev.
Both earlier extracts were re-audited. A fresh bounded v2 HIP 76875 source
acquisition at `.edda/regions/hip76875-identity-single-v2` prepared/loaded 45
bodies with zero unresolved identities. EDSM system provider ID `214325` is now
registered against game address `1419260217731`. Canonical identities remain
stable, and the same four Polonium candidates pass the real MCP proof. Current
catalog generation is 6. The regional radius-30/max-24 preparation was retried
but again received HTTP 503 at sphere-systems; no regional bundle was published.
No live eviction or private-service restart occurred.

The earlier active-normalizer selection issue is resolved by migration 7 above.
Whole-observation-v2 remains a versioned whole-record policy, not a completed
per-field merge policy. Keep the full domain/catalog checkbox unchecked until
field-policy and service-role enforcement requirements are verified. Runtime
cancellation and broader transport remain outstanding.
- [ ] Cache: finite configured admission budgets, persistent confirmed-position
  interest, authenticated internal demand API, priority and safe dry-run/execute
  retention plans; queries must never start full scans.
- [x] `edda-cache`, `edda-cache-controller` and private schema 0010: finite
  versioned policy; server-bound authenticated scope; durable rate, radius,
  system, scope, pending-byte and history caps; containment coalescing,
  idempotency conflicts, expiry and cooldown. HTTP has two slots, a two-connection
  pool, 16 KiB payloads and two-second admission/client deadlines. Store failure
  yields unavailable receipts. No query-triggered source acquisition or scans.
- [x] Minimum `CoarseInterest` and independently authenticated private endpoint.
  The main and interest bearers cannot use each other's capabilities. Only ID,
  source generation/revision, confirmed coordinates, source/receipt times and
  gaps pass. Names, targets, inventory and raw payloads are excluded. The same
  lock/durable applied raw prefix backs location and interest; replay rebuilds
  both and persistence uncertainty refuses reads. No live API restart occurred.
- [x] Ingestion-owned migration 0009 and transient priority ports: pins 100,
  explicit demand 90, active confirmed interest up to 75 and stale up to 35.
  Expiry removes pending influence and preserves permanent operator priority.
  Orphaned transient work is canceled. Per-system jobs allow partial prepared
  sources to progress; registration resets the wake-up delay and new immutable
  sources can reopen completed active intent. Background reservation is finite;
  retained nearest neighbors cannot hide farther gaps.
- [x] Complete guard composition from persisted confirmed interest, pins and
  active leases under the writer lock. Indexed cube plus exact sphere test;
  missing/truncated protection refuses certification. Changed interest/pins/
  leases invalidate guards transactionally. Tests reject stale plans, preserve
  exact-boundary/pin/lease protection and permanent identities/coordinates, and
  rehydrate authorized detail after eviction. No live guard was certified.
- [x] Rust cache configure/status/interest/pin/tick/plan/execute commands and
  bounded dry-run-default demand-history pruning. Controller polling/shutdown
  composition compiles; production startup fails until restricted SQL mutation
  functions are complete. Actual process-kill/restart proofs remain outstanding.
- [x] Public metadata privacy fix 0011: catalog manifests use a whitelist and
  SQL CHECK to exclude selection centers/radii/input hashes, arbitrary labels,
  local paths and free-form reasons. Legacy rows are redacted and generation
  advances while observation keys stay stable. Full manifests stay in private
  ingestion references/operator archives; search no longer emits private
  selection geometry. New Unix extract directories are owner-only. The legacy
  Python private-projection fixture now checks source digest rather than label;
  that Python harness was not rerun here.
- [x] Evidence: seven cache tests (five explicit PostgreSQL), five ingestion
  tests, seven catalog PostgreSQL tests, 22 ingestion API tests, importer tests,
  workspace tests/Clippy/format and the four-result real MCP proof pass. Guide:
  [CACHE-CONTROLLER.md](CACHE-CONTROLLER.md). Checkpoint:
  `.edda/results/cache-policy-checkpoint.json`.

The overall cache checkbox remains open for SQL roles, MCP composition,
generation adoption/audit, cost/watermark metrics and process/restore acceptance.
No live eviction may be enabled before those boundaries are complete. The
indexed-gzip/geographic-store proposal remains unselected.
- [ ] Search/MCP: remaining lookup/coverage ports, additional filters, stable
  pagination, bounded demand receipts and remote transport/auth implementation.
- [ ] Commander/runtime: remaining durability/generation/interest/credential
  boundaries, resource metrics, backup/restore and process recovery checks.
- [ ] Move remaining operational scripts to Rust and reconcile specs/docs with
  evidence; retain a checklist of external validation that cannot run unattended.

External limits at this checkpoint: the existing commander API on port 8733 is
unreachable even outside the sandbox; it was not restarted. Current position is
not verified. EDSM sphere/cube regional lookups returned HTTP 503, while individual
system/body APIs worked. A broader regional extract was not published. No full
dump was downloaded. Host MCP discovery in this already-running conversation
may need a future reconnect; subprocess discovery is independently tested.

Next: restricted cross-owner SQL mutations/credentials, then connect the demand
client to MCP search and verify degraded receipts preserve usable results. Add
process recovery, generation adoption and backup/restore proofs, then complete
broader streaming/staging and measured capacity/watermark behavior. Keep the
active goal running; isolated component checks do not close the full audit.

## Historical voice/prototype checkpoints

These records describe the earlier voice experiment. They do not replace the
current core implementation objective or authorize new voice work.

### Ongoing companion with persisted context

The user authorized ongoing reactions instead of a one-event test and clarified
that prompts/intent should remain in context. They then set the objective:
return to `Polygondwana Land` (exact recent Docked journal name) in HIP 76875.
No separate goal-manager tool was created; this is product companion context.

Bridge v0.2.0 is implemented and activated. `max_events: null` means ongoing
delivery while the subscription is valid/refreshed; types supports 1–64 names.
Persistent context contains the user objective, up to 16 requested relevant notes
and observed location. Each event carries a snapshot. New tools are
`get_companion_context`, `set_companion_objective` and `remember_companion_note`,
alongside `get_event_bridge_status`. Objective changes/notes are only for user
requests, not arbitrary journal content. Correct matching Docked evidence marks
the objective completed; no jump/selection inference is used.

The current return objective is ALREADY COMPLETED: Docked sequence 33280 at
2026-10-25T07:08:01Z, Polygondwana Land / HIP 76875. The automatic context reducer
persisted this from a real live journal event even before the cloud monitor was
updated. Do not tell the user they still need to return.

The private plugin was refreshed through its settings UI. Same-child tunnel
health confirms all four tools were discovered. The Work agent updated the
existing automation into `Edda ongoing companion` in the SAME chat at
https://chatgpt.com/c/6adda157-1b94-83e9-8d82-281970b171fb. Exactly one subscription
is independently verified in SQLite with max_events null, 23 travel/docking/
vehicle/damage types, and lease expiry 2026-10-25T08:09:19.922077Z. At activation
captured/delivered/failed/backlog_dropped were 0. The exhausted old one-event
subscription is gone. Task instructions retain user conversation context, read
persisted companion context, publish useful objective-related updates, allow
future user objectives/remembered notes, and make no automatic speech claim.

Twenty isolated tests pass: continuous delivery beyond the old limit, refresh,
bounded backlog/drop counts, nonblocking ingestion during slow callbacks,
objective/notes persistence and correct station/system completion, plus existing
security/delivery tests. Backlog is capped at 64 per subscription. A separate
delivery lock serializes unsubscribe/refresh against in-flight delivery without
blocking the journal reader during network I/O.

Current prototype tunnel exec session is 72883. Health URL is in
`.edda/cloud-tunnel/health.url`; readiness returned ready. Old session 3977 is
stopped. Collector/ingestion/local speech client remain untouched. The prior
silent voice trials still apply: ongoing tasks do not establish proactive voice.
No new key is needed. Use direct UI field assignment; never browser clipboard
paste after the recorded credential exposure incident.

## Final checkpoint after voice retry

The user confirmed the retry stayed silent. Touchdown 33209 at 06:52:07Z was
captured and delivered with HTTP 200/first attempt, but did not cause unprompted
speech. The one-event slot is used; no further re-arm was requested or performed.
Delivery evidence/status logging and bounded retention (including cancellation
without subsequent deliveries) are activated. All 16 isolated tests pass.
Current prototype tunnel exec session: 3977. Health URL: http://127.0.0.1:55531.
Readiness returned `ready`; the existing collector/ingestion/speech processes
were untouched. Sessions 25085 and 83997 are stopped. The realtime conversation
has ended; future input is typed unless a new realtime session is established.

## Latest voice retry: still silent; persistent delivery logging activated

The user explicitly requested another voice trial. The Work voice agent actually
re-armed the existing task, with a new subscription cutoff 33208 and expiry
2026-10-25T07:52:03.019075Z. It captured Touchdown 33209, observed
2026-10-25T06:52:07Z, and the real webhook returned HTTP 200 on its first attempt.
The user answered the explicit observation question: `No—it stayed silent`.
This retry did not produce spontaneous spoken output. Do not reset again without
a new request; current subscription has captured 1, delivered 1, failed 0.

The prototype now persists bounded delivery evidence across unsubscribe/re-arm:
exact compact event, capture/attempt times, state, HTTP status and attempts in
`delivery_evidence`. Status tools and `--status` expose recent_deliveries. Logs
include kind/sequence/observed_at, never arbitrary journal payloads or callback
credentials. This history starts with activation and does not backfill old trial
results. All 15 isolated tests pass, including evidence persistence across re-arm
and restart and credential/raw-payload exclusion.

After the trial was already delivered, only the prototype tunnel/child was
restarted to activate logging. Current tunnel exec session is 83997; health base
URL is http://127.0.0.1:55493 (`.edda/cloud-tunnel/health.url`). Subscription state
survived restart; recent_deliveries is initially empty because the previous
deliveries predate this feature. Collector, ingestion server and existing local
speech client were untouched. Prior session 25085 is stopped.

## Current prototype outcome

Two real journal events have now been delivered through signed MCP webhooks:
Touchdown 33182 at 06:38:36Z (the first task run is independently recorded as
completed) and, after a verified re-arm, Disembark 33186 at 06:44:48Z. Both
deliveries returned HTTP 200 on the first attempt. The current subscription,
created after sequence 33184, has captured 1, delivered 1, failed 0, pending 0;
its one-event budget is exhausted. Its expiry remains 07:43:09.337359Z.

The user explicitly reported that the voice-active trial did not speak on its
own. The Work voice session later answered manual questions, but those answers
do not prove spontaneous speech. The second automation run's execution/publish
details have not been independently inspected. The Work voice frontend claimed
another reset without a matching new subscription in local storage; do not
repeat that claim or re-arm blindly. The local all-event observer saw later
Embark 33203 and ShipLocker 33207, but these were not forwarded after the budget
was consumed.

Prototype conclusion: private tunnel, event discovery, callback verification,
signed live delivery and at least one automatic task execution are verified.
Spontaneous spoken reactions were not observed in this trial. This is not proof
that every ChatGPT surface can never support them. No standalone voice server
has been built. Keep the existing collector/ingestion/speech client untouched.
Tunnel exec session 25085 remains connected; no additional monitor reset has
been authorized after the silent trial. Old key is revoked; replacement remains
in private local storage. All browser clipboard paste remains prohibited for
this work after the recorded incident; use direct field assignment and verify.

## Latest verified result: automatic task execution succeeded

The Work agent inspected actual automation run details: `Touchdown` 33182,
observed 2026-10-25T06:38:36Z, triggered an automated run starting
06:38:42.947Z and completing 06:38:54.147Z, producing the event report with no
recorded failure. Delivery status within the task record is unknown; there is
no batching/voice-context telemetry. This plus the bridge's HTTP 200 proves a
real webhook and automatic task execution. It does NOT prove unprompted speech.

The Work agent then disabled and re-enabled the existing `Edda one-event test`.
The bridge independently confirms exactly one fresh subscription, the same five
types, max_events 1, captured/delivered/failed all 0, expiry
2026-10-25T07:43:09.337359Z. No duplicate monitor or polling was created.
The user was asked to generate one new matching event with Work voice active,
then wait about 20 seconds without prompting, and report whether it spoke on its
own or stayed silent. That observation is pending. Bounded local delivery watcher
exec session 98886 is watching for up to 60 seconds; poll/close it as needed.
Tunnel session 25085 remains running with the replacement key.

## Latest: real webhook delivered, voice/task-run investigation in progress

The user saved a replacement credential. Rotation guard cleared; tunnel doctor
passes. Foreground tunnel exec session 25085 is running, local health base URL
http://127.0.0.1:55187 (`.edda/cloud-tunnel/health.url`). `/readyz` returned ready.
Tunnel logs now go to ignored `.edda/cloud-tunnel/tunnel.log`. No browser clipboard
paste is used; direct `setValue`, observe, then submit works.

The Work agent created `Edda one-event test` via the discovered automation event
interface in https://chatgpt.com/c/6adda157-1b94-83e9-8d82-281970b171fb. Callback
challenge verification succeeded; the real subscription was stored with the five
types and max_events 1. It captured and delivered `Touchdown` sequence 33182,
observed 2026-10-25T06:38:36Z (01:38:36 Central). Bridge counts: captured 1,
delivered 1, failed 0, pending 0; actual webhook returned HTTP 200 on attempt 1.

Do not conflate this with automatic speech or a completed task run. The Work
voice conversation subsequently described the event after the user asked
`Do you know what's going on right now`; no unprompted spoken reaction has been
verified. The task editor says event-triggered, same chat for every run, and has
the correct payload-based reporting prompt. The browser's Scheduled sidebar
buttons did not open task history; the task badge inside the chat opens its edit
dialog. Avoid repeated ineffective sidebar clicks.

A second `Touchdown` sequence 33184 at 06:41:24Z was observed by the all-event
listener but correctly not forwarded: max_events 1 was exhausted. The Work agent
is now executing an explicit follow-up to inspect actual automation task/run,
receipt/batching/error evidence and re-arm one fresh event by disabling/re-enabling
or replacing the existing task, without duplicate monitors or polling. It has
spoken `Checking the task run details now` and `Still checking the run record and
preparing the re-arm`; await its actual tool results and verify the local
subscription resets to captured/delivered 0 before asking for a new game action.
Voice is currently active in the Work browser tab. No re-arm success claimed yet.

`python3 scripts/edda-cloud-events.py --status` now labels its output persisted
state only; it does not query running-process stream state. Actual status tools
now also expose `last_event_observed_at`. All 14 bridge tests still pass.

## Critical current state: tunnel stopped and credential revoked

The private plugin was installed successfully. Its app-details UI lists both
`get_event_bridge_status` and `edda.journal_event`. The Work Cloud test chat at
https://chatgpt.com/c/6adda157-1b94-83e9-8d82-281970b171fb successfully called the
status tool and confirmed a connected stream. It repeatedly reported that its
runtime exposes no event subscription capability. The bridge database contains
no subscriptions. Event receipt and automatic voice remain unproven; do not
claim monitoring is active.

Follow-up capability inspection corrected that conclusion: the Work agent
actually called `automations.list_event_sources` (UI: Listing Connected
Automation Event Sources) and `automations.discover_webhook_schema` (UI:
Discovering Webhook Schema Details). It reports the Edda custom event is
available to `automations.create` with connector ID
`asdk_app_6adda0ee9af88191b39d63dac61cd24d`, event `edda.journal_event` and params
`{"types":["Touchdown","Disembark","Embark","LaunchSRV","DockSRV"],"max_events":1}`.
No task was created in that capability-only check. Use the event-triggered task
interface, not an ordinary function tool named subscribe. A new async request
asks the user to create a same-scope, one-day replacement key and save it via
the local hidden prompt. After `replacement saved`, re-run doctor/start tunnel
and ask the Work agent to create the one-event task via that discovered path.

During subsequent browser navigation, `eddaSafari.paste` unexpectedly inserted
the user's clipboard API key instead of the supplied URL and submitted it as a
Google search. The assistant immediately disclosed this, stopped tunnel exec
session 44619 (exit 0), and asked the user to revoke the credential. The user
confirmed `Revoked`; the Platform API-keys UI independently shows it revoked.
The search tab was closed. Never repeat the key or include it in documentation.
Avoid native clipboard paste for further browser actions. Prefer direct field
`setValue` or `typeText`, inspecting navigation before submitting. When reading
Safari state, use `getAXState({emit:false})` and redact credential-like strings
before emitting text; do not capture screenshots of secret displays.

The revoked key remains in ignored local storage but cannot be used by the
start helper: `.edda/cloud-tunnel/rotate-required.sha256` blocks startup, and
`configure-cloud-tunnel.py` rejects reentry of the same key and clears the guard
only after saving a different key. The guard has been checked. Do not bypass it
or restart with the old credential. The actual helper was tested with synthetic
inputs: private saving, rejected reuse, accepted replacement and guard clearing
all pass. Navigation now uses field `setValue`, observes the resulting value,
then submits; this was verified without clipboard paste. The first prompt asked
for a subscription but no periodic schedule; explicit event-triggered-task
wording subsequently found the automation interface, as recorded above.

Plugin Management connector could not resolve the browser-created private plugin
(reported not installed); the browser UI and successful cloud tool calls are
the actual connection evidence. Do not change global permissions to troubleshoot.

## Current session update: Work Cloud event prototype

All five Edda MCP tools are now present in the actual tool inventory. Direct
`get_commander_context` succeeded with no transport gap. An explicit 20-second
MCP wait received `SupercruiseEntry` at sequence 33120, observed
2026-10-25T05:55:19Z. This proves live tool receipt, not autonomous push.
`get_body_context` still returns HTTP 404 from the running server; do not restart
that server silently to activate its newer endpoint.

The user authorized a Work Cloud one-event prototype and selected Secure MCP
Tunnel. A separate Python stdio bridge, test suite and setup helpers are built;
see [CLOUD-EVENTS-PROTOTYPE.md](CLOUD-EVENTS-PROTOTYPE.md). Its 14 isolated tests
pass; a live subprocess discovery/status/feed-connection check passed at
sequence 33166. No cloud subscription or webhook has yet been tested.

With explicit user confirmation, a private tunnel named `Edda game event
prototype` was created through Platform and associated with the Personal
Organization and available ChatGPT workspace. The actual tunnel ID is in the
ignored `.edda/cloud-tunnel/profiles/edda-events.yaml`. OpenAI's official
`tunnel-client` v0.0.18 macOS arm64 binary is installed in `.edda/bin/` and its
published SHA-256 was checked. `help quickstart` and CLI options were inspected.

The user created the runtime key (Tunnels Read + Use only, one-day expiry) and
saved it through the hidden local helper. The helper's `Path.open(opener=...)`
bug was fixed to use builtin `open`; synthetic saving/0600 permissions passed.
Never print/read the key into chat. Tunnel doctor passes outside the sandbox;
foreground tunnel exec session 44619 is running. Health base URL is in
`.edda/cloud-tunnel/health.url` (last observed http://127.0.0.1:54916). `/readyz`
returned `ready`; `/health/mcp` reports `discovered` on the same running child,
with successful modern discovery and `get_event_bridge_status` in tools/list.

With per-action user approval, the private ChatGPT plugin `Edda game events`
was created using the tunnel ID and No authentication (the private tunnel's
workspace authorization supplies the boundary). The expected Connect dialog
was accepted; the connection is finishing. Next inspect the plugin details,
verify that `edda.journal_event` appears as an event, make a real status tool call,
then test one matching event in Work Cloud and separately observe whether active
voice speaks about it. Do not call the prototype end-to-end complete before
those checks. No API credits have been purchased or model API calls enabled.

The user signed into OpenAI Platform in Safari. Native computer-use binding
`eddaSafari` was used; no browser-extension/IAB surface was available. Account
and access changes through the UI require the computer-use tool's per-action
confirmation. The tunnel creation was specifically approved and completed.

A separate all-kind metadata observer is also running in exec session 46076
using `/private/tmp/edda-live-observer.py`, writing compact metadata to
`/private/tmp/edda-live-observer.jsonl`. It is not cloud delivery or voice push.
The user subsequently chose on-demand chat checks instead of periodic polling.
The ingestion stream accepts unknown valid event kinds; MCP waits and the
existing speech client each have their own explicit event-type filters.

## Immediate user goal

Prove that a fresh ChatGPT/Codex voice session can access Edda's registered MCP
tools, then test whether it can receive relevant game events without another user
prompt. The user wants one conversational voice companion with proactive game
context. Extra fixed spoken confirmations are not a substitute. Takeoff was a
test of agent visibility, not a request for a takeoff announcement.

## Running development setup

Windows collector sends raw journals to the Mac ingestion server at port 8733.
The Mac server uses `.edda/server` and `.edda/collector.token`. A separate Mac
events client speaks confirmations. Keep those processes running unless a
specific new server feature requires a coordinated restart. Never print tokens.
The user confirmed live landing, docking and connection announcements audibly.

## MCP registration and evidence

Local host registration `edda` exists, enabled, stdio command `/bin/sh` with
argument `/Users/kristofer/Development/github.com/rye/edda/scripts/start-mcp-bridge.sh`.
`codex mcp get edda` verifies it. The helper uses the authenticated loopback API.
The previous conversation's tool inventory never acquired Edda tools after
registration; do not claim it called them directly through the host.

The real MCP subprocess has passed initialization, discovery, authenticated live
context read and a five-second event wait. The last tested live read was HIP
76875 at processed sequence 32810 with no transport gap; no matching event arrived
during that wait. Subsequent direct archive inspection confirmed Liftoff sequence
33089 from HIP 76875 AB 1 a at 05:43:43 UTC, received two seconds later. These were
explicit reads, not proof of autonomous notifications.

First inspect the new session's actual available MCP tools. If Edda is absent,
check MCP server settings/connection status rather than repeatedly promising
automatic discovery. See [bridge guide](MCP-BRIDGE.md).

Tools: get_commander_context, get_material_inventory,
get_exploration_opportunities, wait_for_events; newly built get_body_context
requires the corresponding newly built ingestion server endpoint. Do not restart
the live server silently. `wait_for_events` is a bounded caller-initiated live
wait, NOT idle-agent push. For a hands-free test, explicitly open a wait while
the user generates a known event, then report only the actual returned evidence.

Official ChatGPT MCP Events docs currently describe webhook delivery to Work
Cloud chats and dots. They do not establish delivery into this local voice
session. A fresh session may fix tool discovery; it does not by itself prove
proactive push or speech. Sources:
https://developers.openai.com/plugins/build/mcp-events and
https://learn.chatgpt.com/docs/extend/mcp .

## Current coding increments

PostgreSQL private raw-fact mirror and API-centered catalog search are implemented.
Root's disposable-database integration passed gap/restart/idempotency/raw fidelity,
SQL rollback and current-position partial-coverage queries. This does not mean
the live raw archive has been mirrored into edda-dev or that SQL replaces the
commander reducer. See PRIVATE-JOURNAL-PROJECTION.md and CURRENT-POSITION-QUERY.md.

New bounded body-context reducer/API and MCP fifth tool are implemented by agents;
obtain final agent test results and run required checks before deploying. These
have not been activated in the user's running ingestion server. Body context
separates current approach/arrival/landing evidence from historical scans, reports
private signal counts/provenance, and explicitly marks selection unsupported and
public enrichment unavailable. Catalog coverage remains a tiny frozen sample.

Vehicle transition confirmations LaunchSRV/DockSRV/Disembark/Embark were built and
tested; user restarted their events client. A later Liftoff speech addition was
reverted at the user's direction. Human signal counts have a distinct formatter
label; do not require another client restart just to tune chatter.

## User activity and evidence limits

Current stated intent: salvage at an impact site, broader interest in smuggling.
HIP 76875 AB 1 c's body report contained 12 planetary-mining signals and one Human
signal. These are aggregate counts, not individual impact-site names, contents,
coordinates, ownership or legal status. The journal feed does not establish
arbitrary body selection. Status.json Destination may help later but the thin
collector does not transmit companion snapshots yet. See ACTIVITY-AWARE-POIS.md.

## Collaboration and communication

User explicitly requested parallel agents with root coordinating so they can
converse while coding proceeds. Existing agents: catalog_review (body reducer/API),
collector (MCP bridge), server (formatter/client). Inspect their status before
duplicating work. Announce actions needing attention; the user is playing and
misses silent approval prompts. Commands should be visible and short helpers
when possible. Use apply_patch for file edits, not Python replacement scripts.
