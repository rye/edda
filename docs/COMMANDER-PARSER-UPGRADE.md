# Explicit parser generation upgrade

Optional migration32 supplies a reviewed authority transition from a prepared
SQL API generation into a separately rebuilt parser2/reducer1 generation.
Optional migrations 35, 55 and 86 extend the same workflow to parsers 3, 4
and 5 with reducer 1. Running `parser setup` installs and checks these migrations
in order. Raw files remain the source of journal content. The operation
replays those files into the new generation.

Default authorities use parser 1 with reducer 1. The binary supports parsers 1
through 5 with reducer 1 and uses the parser version declared by each generation
for reproducible reads and replay. The `new-generation` command defaults to
parser 1. Select parsers 2 through 5 explicitly. A fresh SQL commander binds its
first API authority at parser 1, because `parser setup` needs that authority;
upgrade it with the steps below. Filesystem stores keep no parser version, so
`--journal-parser-version` also defaults to 1 to leave existing deployments
unchanged.

Parser3 inherits the corrections below and adds [material consumption/rewards
and inventory-neutral event classification](JOURNAL-EVENT-SUPPORT.md).

Parser 4 adds the inventory-neutral events listed in the journal event coverage
document. Existing SQL authorities need the setup, generation creation, rebuild,
plan and upgrade steps below to benefit from the change.

Parser 5 applies the material amounts of `EngineerContribution`,
`ScientificResearch` and `TechnologyBroker`, and recognizes `BuyMicroResources`
and `CrimeBountyPayoff` ([details](JOURNAL-EVENT-SUPPORT.md#parser-versions)).
It needs migration 86 and the same steps. Parser 1 stays the default for new
generations and filesystem stores.

With [several commanders](COMMANDER-DATABASE.md) in the database, `parser setup` is done
once and every other step for each commander. They may use different parsers.

### What a change of parser rebuilds

A generation records one parser version, and its checkpoint holds the state
that parser derived from the raw archive. Changing the parser never edits a
checkpoint or a raw file. `rebuild` replays the whole raw archive from the first
record into the new generation's checkpoint. Between parsers 4 and 5 only the
material inventory differs: counts, category completeness, category evidence,
`unknown_events` and the warning codes. Location, exploration, body context and
the archive-built indexes read every parser version the same way. A filesystem
API rebuilds its derived state from raw history at each open, with the parser
named by `--journal-parser-version`, so changing the flag and restarting is the
whole change there.

Parser2 corrects two demonstrated interpretation faults. A present non-array
`Materials` category such as `Raw:false` retains prior counts but invalidates
that category's completeness; absent categories remain unchanged. Before
location/inventory/body/exploration reduction, parser2 also validates the original
source timestamp as RFC3339 within the existing64-byte normalized-location bound.
Invalid, control-tainted or oversized clocks become unknown in the temporary
parsed frame. Raw bytes and receipt times remain unchanged. This prevents text
sanitization from turning a date followed by NUL into a false source-time claim.
It does not substitute receipt time, change body counts/identities or invent a
staleness policy.

The fresh-profile path is explicit: configure/bootstrap the legacy archive,
create/rebuild/activate its compatible1 generation, then prepare its SQL API
authority using the existing operator workflow. Stop its API writer, install
[lifecycle30](COMMANDER-CHECKPOINT-LIFECYCLE.md) and
[abandoned-build31](COMMANDER-ABANDONED-BUILDS.md), then run:

```text
eddington catalog --database <database> runtime commander parser setup \
  --archive-dir <private-archive> --limits-file <audit-limits.json>

eddington catalog --database <database> runtime commander new-generation \
  --parser-version 5

eddington catalog --database <database> runtime commander rebuild \
  --archive-dir <private-archive> --generation-id <returned-building-uuid>

eddington catalog --database <database> runtime commander parser plan \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --generation-id <rebuilt-parser5-uuid>

eddington catalog --database <database> runtime commander parser upgrade \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --plan-file <reviewed-parser-plan.json>
```

`rebuild` stops at its `--max-seconds` deadline and resumes from its last
committed checkpoint. Repeat it until its `processed_through` equals the active
generation's; `parser plan` refuses an incomplete target.

### Rollback

Before `parser upgrade`, nothing active has changed. Discard the rebuilt
generation with the [abandoned-build abort](COMMANDER-ABANDONED-BUILDS.md) and
restart the API on its existing authority.

After `parser upgrade`, the workflow refuses a lower target parser, so there is
no in-place downgrade. The retired checkpoint of the earlier parser stays
immutable until lifecycle pruning removes its payload. To return to that parser,
restore a commander backup taken before the upgrade, using the [commander recovery](BACKUP-COMMANDER-RECOVERY.md)
and [physical rebind](COMMANDER-REBIND.md) procedures. Take that backup with the
API writer stopped before running `parser setup`.

Migrations 55 and 86 only widen parser guards and cannot be uninstalled. Once
`parser setup` installs migration 86, binaries without parser 5 refuse that
database's backups, so keep a parser 5 binary for any later restore. The same
holds for migration 55 and parser 4.

The required limits document contains `max_files`, `max_records`,
`max_archive_bytes` and `max_seconds`, with the finite bounds in
[physical rebind](COMMANDER-REBIND.md). No production limit or policy increase is
chosen automatically. Rebuild reserves an ordinary finite building identity;
resident capacity stays at most four, metadata at most128. Existing installations
keep their configured/default budgets until a separate policy CAS.

The target must be a resident, inactive checkpoint with parser 2, 3, 4 or 5 and
reducer 1 at the same complete ordered raw prefix as the old active generation. The bounded plan
freezes both checkpoint hashes, exact old/new authority, physical root/lock
identity, raw counters/prefix, profile/role hashes, generation count and policy
revision. A changed receipt, target, policy, archive, parser pair or plan is
refused. The target parser version must be at least the active parser version.
The active projection must cover the complete raw prefix.

Every operator entry requires an idle connection and current **and** session
operator authority before filesystem work, then holds the raw-store lock and
exclusive SQL writer-session fence for the whole attempt. Transaction943 fences
the SQL phases and full bounded archive audits. Pending receipts/physical rebinds,
restore quarantine, unsafe roles and wrong physical copies are refused.

Commit writes a private metadata-only `.commander-upgrade-intent`, prepares SQL,
atomically retires the old generation/activates the target and rotates authority
UUID, publishes the matching authority marker, verifies the full archive/history,
then durably clears the intent. Normal opens and backups refuse unfinished work.
Recovery accepts the same reviewed tokens and exact owning intent; malformed or
wrong-size metadata stays quarantined. Known interrupted authority-marker scratch
can be repaired only from its frozen byte prefix after physical identity checks.
The six durable process-stop boundaries are exercised by an owned subprocess
proof. This is not arbitrary power-loss or corrupted-storage recovery.

After success, update the private SQL API configuration with the **returned
authority** and explicitly restart the selected API deployment. The command does
not edit deployment configuration, start services, create logins, change CONNECT,
rotate credentials or enable a default SQL backend. Old-authority startup fails.
An exact completed retry coalesces while that authority remains current; a
superseded authority requires a new reviewed operation.

The private source generation rotates with activation, so cache interests enter
the existing pending-generation reconciliation flow rather than rewinding a
revision. Adoption remains separate. A repeated2→2 rebuild can explicitly verify
the same supported semantics in a new identity without reapplying a delta.

Migration32 retains a bounded, append-only authority ledger anchored to the
existing authority (including its retained verified28 receipt when present).
Each edge binds exact previous/next authority, parser pairs, raw prefix and frozen
checkpoint proofs to the verified receipt digest. Capture validates the complete
chain and current tip. A target checkpoint may later advance; historical source
metadata/hash/length stays immutable. Historical edges do not permanently pin
every payload: only pending/current operational transition references are pinned,
and lifecycle30 can prune superseded retired payloads while all ledger proofs and
identities remain. Nothing expires raw receipts, identities or transition facts.

Backups with migration 32 use commander Snapshot version 4 and record the
authority-transition count and digest. Binaries need to recognize each installed
migration, including 35, 55 and 86, to restore the backup. Snapshot versions1/2/3 omit these fields unchanged. Restore retains
the complete ledger under quarantine; explicit physical rebind appends its own
exact edge and preserves the supported parser pair. Hashes detect corruption and
stale metadata, not arbitrary reducer semantics supplied by a trusted private
writer or administrator.

```text
cargo test -p edd-commander-state --test parser_versions
cargo test -p edd-commander-state --test parser_replay_golden
cargo test -p edd-runtime --test commander_parser_upgrade -- --ignored
cargo test -p edd-catalog-cli --test commander_enrollment -- --ignored
cargo test -p edd-ingest-api --test sql_process corrected_parser_rebuild_is_visible -- --ignored
```

These proofs cover the failing-before Materials fixture, source-time correction,
inactive rebuild, real subprocess exits, physical-copy/lock refusal, stale and
malformed plans, role/raw-BEGIN boundaries, actual CLI and HTTP restart/read
evidence, and repeated upgrade/append/prune/backup/restore beyond four identities.
Aggregate RSS/CPU, unrestricted history, credential/stream handover and target
Windows/power-loss acceptance remain separate work.

## Parser3 acceptance — 2026-10-31

The owned PostgreSQL suite verifies installing35 over an existing32 authority,
setup idempotency without activation, exact material costs/rewards, downgrade
refusal, online writer restart, and unchanged raw hashes. Parser3 exercises all
six real subprocess crash boundaries. A mixed1→2→3→3→3 history passes checkpoint
pruning, real backup/restore, physical rebind and a subsequent3→3 upgrade.
Actual HTTP tests cover both parser2 corrections and parser3 inventory reads,
restart and duplicate delivery. Existing role/current-session/raw-BEGIN and
physical-copy refusal tests remain in the same suite.

Acceptance logs: `.eddington/results/parser3-sql-upgrade-tests.log` (8 tests),
`.eddington/results/parser3-sql-http-tests.log` (2 tests). Bootstrap, repository and
service-profile version-fencing tests also pass against owned clusters.

### Snapshot order through a post-upgrade crash

The parser3 actual-HTTP test now durably receives a newer Raw snapshot plus
engineering/reward deltas while an older synthesis sequence is missing. Reads
retain the old count and report the gap before and after an API SIGKILL/restart.
Delivering the missing synthesis applies the contiguous sequence in transport
order: the newer snapshot replaces the old count, and only its later deltas
survive. Deliberately reversed source timestamps cannot reorder these facts.
Repeated delivery of both the missing record and newer batch, then another
restart, leaves the expected count (38), completeness and category evidence at
sequence 10 unchanged. The omitted Encoded category keeps its prior count.

Focused owned PostgreSQL/API acceptance and strict test-target Clippy passed:

```sh
cargo test --offline -p edd-ingest-api --test sql_process \
  parser_upgrade::expanded_parser_material_counts_survive_http_upgrade_and_restart \
  -- --ignored --exact
```

This is a bounded ordering/crash proof, not full copied-history SQL replay,
Windows durability or deployment acceptance.
