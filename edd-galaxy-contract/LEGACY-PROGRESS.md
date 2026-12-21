# Retained conversion progress v1

Lead-owned compiled contract; no operational runner or live conversion is enabled.
The current policy is `non-commerce-whole-record-v1` in the old store's explicit
Live world. Commercial records still defer entirely under LEGACY-MAPPINGS.md;
this policy cannot establish final commercial conversion or cutover completion.

`legacy_conversion::AcceptedBinding::current()` constructs the only accepted
binding. Its immutable serializable descriptor contains version, policy, world,
canonical-contract fingerprint, and named pinned revision identifiers for the
binding, policy, mapping/read contracts, mapper, read/field bridge, legacy chunk
codec, legacy merge, reconciliation, retained admission, physical codec and
progress SQL. Update the applicable identifiers deliberately when semantics change.
Canonical JSON SHA-256 of the descriptor gives the stored 32-byte digest.
Save the descriptor and exact implementation
commit in operational reports. A stored digest is evidence of past processing;
decoding one does not make it accepted. Changes conservatively require revalidation.
This descriptor is separate from dump source-run bindings; their existing inputs
and historical migrations0036–0040 remain unchanged.

Additive0041 introduces nullable `conversion_binding bytea` with a validated
32-byte check. Existing progress remains NULL. Nothing rewrites historical ledger
checksums/shapes, removes old references, or creates global generations. There is
no FK to legacy chunks because compaction can legitimately retire those references.
Sequential registration audits the installed predecessor and the exact41 column/
check delta against saved40 shape, then records41 in the same DDL transaction.
Migration try-exclusions refuse active imports or retained-baseline work rather
than waiting indefinitely or controlling another process. A failed/cancelled
migration rolls back its owned transaction. Database-level operator quiescence
and fresh allocation admission remain separate deployment obligations.

The compiled pure decision is Skip only for a current accepted digest, matching
world/address and current verified chunk/ordinal, and existing target membership.
NULL or another valid digest forces Revalidate, even if the old token is no longer
understood. A malformed row claiming the current digest is refused. Missing source
or target never permits deleting canonical facts, progress or history. Unbound
historical rows can still contribute the existing legacy-presence coverage flag;
that is different from current-policy skip eligibility. Coverage accepts the
explicitly supported40/41 registrations with40 present, never an arbitrary future
version. Normal schema audits remain mandatory at connection admission.

Caller requirements before using that decision or publishing bound progress:

1. Own a dedicated idle connection. Obtain exactly one old SESSION exclusion
   3671360037 acquisition before BEGIN; then start a fresh repeatable snapshot.
   A lock SELECT inside an already-open RR transaction can retain a stale snapshot.
2. Read current old reference, progress and retained target membership in that
   snapshot. If revalidating, verify/decode source and use the immutable Ready packet.
   NULL/old bindings cannot skip source validation or be relabelled on failure.
3. Prepare MARKET admission, then directory and sorted roots/chunks. Preserve
   source field times, newer canonical winners and the existing EDDN overlay.
   Recheck the current reference; canonical details and the bound progress upsert
   must commit atomically. Deferred/failed records publish neither a new binding
   nor partial canonical state. Keep previous progress intact on failure.
4. Release only this invocation's lock acquisition. Roll back on cancellation;
   discard its dedicated socket if cleanup cannot be established. Never return a
   locked connection to a pool. Do not terminate other backends or manage services.

The pure helper does not establish the connection/snapshot lifecycle. A later
bounded operational wrapper must demonstrate snapshot-before-wait negative control,
reference changes and compaction-stable provenance, skip/revalidation, newer facts,
detail/progress commit/rollback/cancellation, admission and deferred commerce before
its implementation gate passes. Those tests are not claimed by a pure decision.
Source-import grants remain denied baseline payload access and all conversion
progress mutation, including the new column. No role grants are added here.

Future coherent backups must preserve nullable bindings, their interpretation and
41 ledger history together with authority. This does not upgrade existing backup
formats or authorize source retirement. Restore must re-audit supported schema,
source references and fresh capacity before conversion can resume.

## Requirement-to-test gate

| ID | Required result | Evidence/state |
| --- | --- | --- |
| LP-BIND | Current descriptor/reference/membership required; NULL/old binding revalidates; malformed current evidence refuses | Compiled pure decision fixture |
| LP-DDL | Sequential39→40→41, unchanged history, validated nullable32 bytes, exact predecessor delta, fault/cancellation rollback | Owned migration and historical-registration fixtures |
| LP-SNAPSHOT | RR begun before waiting can be stale; idle old exclusion before BEGIN sees the writer's new reference | Owned real-wait negative/positive fixture |
| LP-SOURCE |40/41 coverage and NULL-presence unchanged; new-column mutation denied; source recovery compatible | Existing coverage, restricted-role and source-resume fixtures |
| LP-ATOMIC | Ready/details and bound progress commit/rollback/cancel together; stale binding/reference/missing membership revalidates; compaction preserves field witnesses | Pending bounded lifecycle consumer; no operational converter released |
| LP-COMMERCE | Mixed-clock commercial composites retained truthfully without payload leakage or false progress | Deferred whole-record policy; final acceptance blocked |
| LP-OPS | Dedicated socket/lock cleanup, fresh ledger admission, coherent backup/restore, quiescent catch-up, cutover/rollback | Pending implementation/acceptance; no live conversion approval |
