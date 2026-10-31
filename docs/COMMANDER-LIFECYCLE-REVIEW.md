# Independent checkpoint lifecycle review

`crates/edda-runtime/tests/commander_lifecycle_review.rs` uses owned PostgreSQL
and synthetic private raw archives. It performs no live migration, service
restart or credential action. All seven Unix-only cases are opt-in:

```sh
cargo test -p edda-runtime --test commander_lifecycle_review -- --ignored
```

| Case | Evidence |
| --- | --- |
| Legacy orphan-building capacity | An active generation plus three abandoned builds reaches the existing four-slot limit. Refusal preserves every generation identity, receipt and raw byte and the source generation. No abort-building or implicit deletion workflow is invented. |
| Snapshot version compatibility | A real pre-30 v1 snapshot omits all new optional fields and round-trips. Decoder-only v2 fixtures require exact migration inventory, valid policy, nonzero resident count and resident/pruned totals within policy; invalid, missing and overflowing combinations fail. The 128-row maximum here is a DTO boundary, not a 128-generation SQL workload claim. |
| Allocation ordering | An over-profile but below-global-limit checkpoint is rejected by the actual SQL inventory query before checkpoint serialization or payload SELECT. A bounded owned PostgreSQL statement trace verifies ordering. Raw bytes and corrupt SQL are left untouched. |
| Payload-only reclamation | Actual setup/configure/plan/execute calls reclaim one eligible retired payload. All retained checkpoint metadata, declared length, generation identity, raw receipt history, authority marker and source generation survive. A repeated execution coalesces; pruned read/replay refuses. Cache refresh remains idempotent and the public catalog generation stays unchanged. |
| Candidate/CAS and transaction refusal | Active, building, missing, duplicate and overlong candidate sets fail. Incorrect authority, checkpoint and policy fences, and limits below retained usage, fail without mutation. Literal BEGIN preserves the caller's pending rows; read-only status helpers compose inside an owned SQLx transaction. |
| Actual role/session separation | Real writer, reader and interest logins lack lifecycle capabilities. An operator session downscoped to the isolated owner cannot configure policy. A controlled test definer with trusted current identity still cannot bypass an untrusted session. |
| Rebind phase and references | A real prepared-stage rebind freezes its policy. Configure/reclaim refuse while unfinished. Deliberate operator policy drift prevents application and preserves SQL/raw/quarantine/intent; restoring the exact policy permits retry. Last previous/next checkpoint references remain protected, while an older unreferenced payload is reclaimable. |

The final envelope test recorded a pre-fix validator mismatch: SQL accepted a
legacy intent with no policy fence and four prior identities, while Rust limited
that legacy shape to three. The approved one-line migration-30 fix aligns SQL
with Rust. New rebind preparation already required a policy fence, so no
authority-mutation bypass was observed. No live checksum was changed.

The owning lifecycle and five-cycle backup/restore tests provide separate
composition evidence beyond four total identities. This review does not add
raw retention/deletion, generation identity deletion, recovery of abandoned
building slots, larger resident limits, a physical reclamation estimate, or an
automatic live authority transition.
