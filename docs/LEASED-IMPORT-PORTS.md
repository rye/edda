# Restricted leased public imports

Migrations 0017 (catalog) and 0018 (ingestion) add the public-merge capability for
the restricted importer. The worker no longer needs public table DML or owner
membership. Its production startup verifies the actual current/session login
and exact capabilities; an operator connection requires the explicit development
bypass. No live role, migration or service was changed for this increment.

## Closed mutation boundary

Only these public catalog functions are granted to the importer capability:

| Function | Capability |
|---|---|
| `begin_leased_import(job, fence, worker, source, manifest_text)` | Bind one verified registered source and finite leased work scope to this transaction/session |
| `apply_leased_record(token, raw_line, normalized_system)` | Validate and apply one bounded normalized public system from the pinned stream |
| `finish_leased_import(token, output_sha256)` | Verify the complete byte stream, counts and selected scope, then freeze the resulting receipt |

Catalog SQL calls ingestion-owned claim/final-check functions through narrowly
granted capabilities. It does not read source paths or raw journals. The
ingestion-owned completion trigger can ask whether the current catalog session
has the exact finished receipt; it receives no private session/table grants.
All functions use fixed `pg_catalog, pg_temp` search paths, qualified cross-owner
relations and no caller-supplied SQL. Runtime grant installation/audits are
described in [SERVICE-ROLES.md](SERVICE-ROLES.md).

`load_leased_extract` requires ingestion's outer transaction and uses a nested
savepoint. Rust reads and verifies the pinned manifest, streams the source with
finite counters, validates domain values and computes its checksum. SQL
independently binds source/provider/normalizer metadata, job/fence/worker,
accessible source capabilities, required observation times and resource budgets.
The supplied normalized public shape must match the prepared raw record after
known-field selection and the frozen detail-tier projection. Unknown prepared
fields never enter public observations. Even unresolved body evidence passes
typed unit, time, identity, parent and composition validation before quarantine.

The importer cannot install a guard list, delete permanent identities or edit
public coordinates directly. Coordinate changes come from retained public
observations and the existing versioned source selection policy, with audits.
Whole-observation activation, exact provider aliases, unresolved materials/body
identities, same-system parents and selected-tree cycle checks remain enforced.
Body identity stubs survive detail eviction and restricted rehydration.

## Independent checksum and bounded staging

Prepared source caps remain 64 MiB, 64 systems and 100,000 bodies, with 32 MiB
per raw/normalized record. Raw UTF-8 bytes are staged in private one-MiB bytea
chunks, ordered by source record/chunk ordinal. Their total cannot exceed the
registered/frozen source byte budget. Finalization computes PostgreSQL SHA-256
over those actual ordered bytes and compares the result to the immutable source
digest. A caller cannot replace a record with equal-length facts and merely
repeat the expected hash.

This final checksum uses an explicitly bounded byte buffer of at most 64 MiB;
it does not aggregate an unbounded JSON source. The source is otherwise consumed
one record at a time. Private tree validation uses bounded node/edge tables and
iterative topological removal; parent evidence is capped at 64 MiB and 100,000
selected body nodes. Parent kind text is bounded to 256 bytes. These are bounded
prototype limits, not a demonstrated full-galaxy throughput/storage budget.

Session, raw chunk and tree rows live in `edda_retention`, never the public read
surface. Runtime callers cannot read, delete, reopen or modify them. They vanish
after a validated commit or transaction rollback, including process death; no
committed transient session history is retained. Reusable PostgreSQL pages may
remain allocated. Private input manifests/paths stay in ingestion/archives; the
catalog persists only its existing whitelisted public manifest projection.

## Final publication and supported transaction shape

Finalization alone cannot publish. A deferred constraint requires the completed
job and attempt to hold the same source, fence, frozen requirements and computed
receipt, with the original lease/retry deadlines still valid. It runs after
checkpoint writes when the outer transaction commits. Missing finalization,
missing/mismatched checkpoint, changed requirements, lost source or expired
lease rolls back public rows, coverage, catalog generation and checkpoint.

PostgreSQL permits a caller to force deferred constraints early. This port
explicitly refuses that route using an anchored `pg_catalog.current_query()`
check: final validation supports a standalone plain `COMMIT`, optionally
`COMMIT WORK`/`COMMIT TRANSACTION`, as emitted by the SQLx owner. It rejects
`SET CONSTRAINTS ... IMMEDIATE`, immediate mode before import, two-phase prepare,
`END`, `COMMIT AND CHAIN`, comments/multiple commands in the commit message and
other transaction shapes. This prevents validating/deleting the session early
and then changing work or waiting past its lease before actual commit. It is a
deliberately narrow service port, not a general SQL import API. The fence checks
publication eligibility inside the transaction; it does not promise that WAL
flush or a later client acknowledgment finishes before that wall-clock instant.

## Staging and job enforcement

Runtime SQL triggers independently enforce immutable source references/scopes,
typed metadata, source-access identity and protection while leased, the 4,096-row/
4-GiB registered source caps, 8,192 work rows and 128 attempts per job. Work scope
and identity are immutable; requirements cannot be relaxed. New leases require
accessible scoped source capabilities, increasing fences/attempts, at most two
active leases and a maximum 300-second lease. Retry deadlines are bounded by one
day. Reopens/revivals follow explicit requirement/source/interest transitions.
Completed receipts/checkpoints are bounded to 16 KiB and backed by the finished
catalog session; pending work cannot retain arbitrary receipt JSON. Explicit
migration/operator sessions remain trusted administrators, separate from the
restricted service credential.

Source-scope timestamps are admission indexes. SQL rechecks actual coordinate or
body observation timestamps from the pinned stream for every selected system
when freshness is required, including already-retained/no-op imports. Forged
source-scope freshness cannot make old/unknown observations satisfy a new clock.

## Evidence and remaining work

```sh
cargo test -p edda-runtime --test importer -- --ignored
cargo test -p edda-runtime --test importer_bounds -- --ignored
cargo test -p edda-importer --test recovery -- --ignored
cargo test -p edda-ingestion --tests -- --include-ignored
```

Actual restricted-login proofs cover publication/checkpoint atomicity, same-size
checksum forgery, unauthorized scope/fence/session writes, early constraint
evaluation, typed quarantine, false freshness metadata, private manifest and
multi-chunk Unicode data, stable rehydration, parser correction in both orders,
forced-coordinate invalidation, cross-system exact alias recovery and mixed
selected-tree rollback. Independent direct-SQL capacity tests have positive
controls below each cap. The worker process test rejects operator startup and
recovers after both graceful cancellation and kill through natural lease expiry
and newer fences without partial publication.

This completes the restricted prepared-source worker slice, not the full public
ingestion/runtime spec. Full operator scans with frozen cache admission/spill,
resource watermarks, measured aggregate memory/WAL/storage, database restart and
backup/restore acceptance remain separate work. Existing operator extraction and
reconciliation commands retain their explicit administrative boundary.
