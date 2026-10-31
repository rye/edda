# Explicit parser generation upgrade

Optional migration32 supplies a reviewed authority transition from a prepared
SQL API generation into a separately rebuilt parser2/reducer1 generation.
Optional migration35 extends the same workflow to parser3/reducer1. Running
`parser setup` installs/checks both migrations in order; migration32 is unchanged. Raw
files remain the sole content authority. The operation does not resend collector
history or apply replayed deltas to the live checkpoint.

Default and legacy authorities still declare parser1/reducer1. They are **not**
silently corrected by installing a new binary or either migration. The binary
supports parsers1/2/3 with reducer1, dispatching reduction by the checkpoint's parser version so a legacy
generation remains reproducible. Unknown pairs are refused by normal runtime
reads/replay. The default `new-generation` command still chooses1;2 or3 requires the
explicit option below.

Parser3 inherits the corrections below and adds [material consumption/rewards
and inventory-neutral event classification](JOURNAL-EVENT-SUPPORT.md).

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
edda-catalog-cli --database <database> runtime commander parser setup \
  --archive-dir <private-archive> --limits-file <audit-limits.json>

edda-catalog-cli --database <database> runtime commander new-generation \
  --parser-version 3

edda-catalog-cli --database <database> runtime commander rebuild \
  --archive-dir <private-archive> --generation-id <returned-building-uuid>

edda-catalog-cli --database <database> runtime commander parser plan \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --generation-id <rebuilt-parser3-uuid>

edda-catalog-cli --database <database> runtime commander parser upgrade \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --plan-file <reviewed-parser-plan.json>
```

The required limits document contains `max_files`, `max_records`,
`max_archive_bytes` and `max_seconds`, with the finite bounds in
[physical rebind](COMMANDER-REBIND.md). No production limit or policy increase is
chosen automatically. Rebuild reserves an ordinary finite building identity;
resident capacity stays at most four, metadata at most128. Existing installations
keep their configured/default budgets until a separate policy CAS.

The target must be a resident, inactive parser2 or3/reducer1 checkpoint at the same
complete ordered raw prefix as the old active generation. The bounded plan
freezes both checkpoint hashes, exact old/new authority, physical root/lock
identity, raw counters/prefix, profile/role hashes, generation count and policy
revision. A changed receipt, target, policy, archive, parser pair or plan is
refused. Parser downgrades (including3→2) are refused; repeated2→2 or3→3
rebuilds remain supported. An old active projection that cannot cover the complete raw prefix is
refused by this workflow; it is not silently skipped or relabeled.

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

Backups with32 (with or without35) use commander Snapshot version4 and explicit authority-transition
count/digest. The migration inventory includes35 when installed, so older binaries
refuse an unsupported backup rather than misinterpreting it. Snapshot versions1/2/3 omit these fields unchanged. Restore retains
the complete ledger under quarantine; explicit physical rebind appends its own
exact edge and preserves the supported parser pair. Hashes detect corruption and
stale metadata, not arbitrary reducer semantics supplied by a trusted private
writer or administrator.

```text
cargo test -p edda-commander-state --test parser_versions
cargo test -p edda-runtime --test commander_parser_upgrade -- --ignored
cargo test -p edda-catalog-cli --test commander_enrollment -- --ignored
cargo test -p edda-ingest-api --test sql_process corrected_parser_rebuild_is_visible -- --ignored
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

Acceptance logs: `.edda/results/parser3-sql-upgrade-tests.log` (8 tests),
`.edda/results/parser3-sql-http-tests.log` (2 tests). Bootstrap, repository and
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
cargo test --offline -p edda-ingest-api --test sql_process \
  parser_upgrade::expanded_parser_material_counts_survive_http_upgrade_and_restart \
  -- --ignored --exact
```

This is a bounded ordering/crash proof, not full copied-history SQL replay,
Windows durability or deployment acceptance.
