# Explicit abandonment of derived builds

Optional migration31 lets an operator abort an unused `building` generation and
release its derived resident slot. Every generation UUID, parser/reducer version,
creation time, raw receipt, artifact and checkpoint proof remains. The current
authority, active state, collector stream and source generation do not change.
Default migrations, API startup and restore do not enable this workflow.

The archive must already have a prepared SQL authority and explicit
[lifecycle30 setup](COMMANDER-CHECKPOINT-LIFECYCLE.md). Stop its API writer first.
All commands require an idle writable operator connection, current and session
operator authority, the private raw-store lock, the exclusive SQL writer-session
fence, and a complete bounded raw/index/checkpoint audit. They refuse quarantine,
unfinished receipts/rebinds, corrupt input and stale physical authority.

```text
eddington catalog --database <database> runtime commander lifecycle setup-abort-builds \
  --archive-dir <private-archive> --limits-file <audit-limits.json>

eddington catalog --database <database> runtime commander lifecycle plan-abort \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --generation-id <abandoned-building-uuid> <another-building-uuid>

eddington catalog --database <database> runtime commander lifecycle abort \
  --archive-dir <private-archive> --limits-file <audit-limits.json> \
  --plan-file <reviewed-abort-plan.json>
```

The required limits document has `max_files`, `max_records`, `max_archive_bytes`
and `max_seconds`, with the finite bounds described in
[physical rebind](COMMANDER-REBIND.md). No production limits or capacity increase
are chosen automatically. Candidate IDs come from retained build reports or
operator metadata. A plan contains one to three distinct building IDs, their
versions and optional checkpoint proofs, plus the exact authority, active
checkpoint and policy-revision fence. Execution recomputes the plan under the
SQL writer transaction lock. Changed checkpoint/policy/authority, modified plans,
active or retired generations and rebind references are refused. An exact retry
against the same fence reports `coalesced`; changed fences require a new review.

An empty build becomes terminal `aborted` without inventing a checkpoint. A build
with a checkpoint becomes `aborted` atomically with its payload changing to
`payload_state='aborted'` and `state_bytes=NULL`. Its recorded byte length, prefix,
state hash, typed position and times remain unchanged. SQL guards prevent deleting
these facts, resuming the identity, rewriting its checkpoint or repopulating its
payload. Replay must use a fresh generation identity and retained raw input.
Hashes detect stale/corrupt metadata; they are not administrator signatures or
proof of arbitrary trusted reducer semantics.

Aborted identities still consume the finite metadata budget. In particular,
unconfigured lifecycle30 keeps its original four-identity/four-resident limits:
aborting builds at four identities does **not** permit another identity. A
separately reviewed policy CAS must explicitly raise the metadata limit within
its hard maximum128 before a new identity can use the released resident slot.
Resident capacity never exceeds four. This workflow does not provide unlimited
history or raw expiry/handover.

Only migration31 reports include `aborted_generations`; earlier usage JSON omits
the field unchanged. Backups of31 use commander Snapshot version3 with
`aborted_generation_count`, an explicit terminal-state audit and a separate
generation digest domain. Snapshot versions1/2 retain their existing encodings.
Real restore preserves the empty/partial terminal metadata under quarantine;
explicit physical rebind rotates the active authority/generation and leaves
aborted identities terminal. LOGIN/CONNECT, service activation and cache adoption
remain separate operator steps. Reported payload bytes are logical; immediate
physical disk shrinkage is not promised.

```text
cargo test -p edd-runtime --test commander_aborted_builds -- --ignored
cargo test -p edd-catalog-cli --test commander_enrollment -- --ignored
```

The owned PostgreSQL proofs cover empty/partial builds, stale/tampered plans and
retry, preserved raw/receipt/hash facts, finite metadata admission, terminal
read/replay/write refusal, role and raw-BEGIN boundaries, corruption/pending
receipt refusal, earlier JSON omission and actual dump/restore/rebind. They do
not establish Windows/power-loss behavior or unlimited history. The actual Rust
CLI proof drives prepared authority through setup, review, abort and retry; all
three new commands also refuse an unprivileged caller before opening nonexistent
private documents.
