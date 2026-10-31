# Commander backup audit review

`crates/edda-runtime/tests/commander_backup_review.rs` independently checks the
commander-owned read-only backup audit. All inputs are synthetic, in an owned
PostgreSQL cluster and private temporary raw archive. These Unix-only tests are
ignored during ordinary test runs:

```sh
cargo test -p edda-runtime --test commander_backup_review -- --ignored
```

The supported source scope is an explicitly prepared migration-27 authority
with contiguous, hashed and fully reduced raw history. The caller already holds
the archive lock and controls the outer consistent SQL snapshot. The audit
neither advances receipts nor repairs corruption. Quarantined physical-copy
verification is consistency checking only; it does not activate the copied
archive or rebind its original physical authority.

| Regression | Contract |
| --- | --- |
| `duplicate_records_need_one_exact_canonical_locator_without_mutating_sql` | Identical duplicate records in different artifact slots remain valid. Moving a canonical locator to the other exact copy changes the metadata fingerprint but preserves its raw prefix. An incorrect slot fails; successful and failed audits preserve all commander table contents, including under an outer read-only snapshot. |
| `corrupted_checkpoint_and_capacity_refusals_preserve_exact_input` | A typed interest position that differs from decoded state fails. A correct checksum over invalid normalized JSON also fails. File, unique-record, physical record-visit and archive-byte limits refuse conservatively without changing SQL. |
| `backup_snapshot_validation_rejects_unbounded_or_unsupported_migration_inventory` | Missing, repeated or unsupported migration proofs fail before restore-side SQL. Noncanonical counters, cross-device or absent-inode authority metadata, and indexed history with no raw bytes also fail. |
| `backup_refuses_uncaught_receipt_without_reducing_or_mutating_it` | New durable input ahead of hash/reducer progress cannot be backed up under this scope. The audit leaves it unchanged; explicit bounded catchup permits a later audit. |
| `one_second_backup_budget_does_not_wait_two_seconds_for_writer_fence` | The configured audit budget also limits initial SQL writer-fence contention. |
| `backup_fingerprints_are_independent_of_caller_bytea_output` | Identical bytea facts and checkpoints produce the same fingerprint with caller `hex` or `escape` formatting; the caller setting survives. |
| `backup_fingerprints_are_independent_of_caller_float_formatting` | Identical nontrivial SQL coordinates produce the same fingerprint with different caller float formatting; the caller setting survives. |
| `checkpoint_decode_failure_does_not_expose_private_values_in_operator_error` | A corrupt private normalized value must not appear in the returned operator error or its cause chain. |

The migration-inventory, fence-budget, bytea/float-formatting and error-redaction
cases each recorded a failing pre-fix proof. Their implementation fixes belong
to the commander backup module owner. The positive, marked-copy and raw/prefix
corruption tests in `commander_backup_audit.rs`, and runtime bundle/role/restore
tests, provide separate composition evidence.

These are bounded corruption and consistency checks. They do not authenticate
arbitrary normalized semantics supplied by a trusted private writer, replay
every checkpoint during backup, establish a filesystem quota or hard real-time
deadline, or prove power-loss/Windows/cross-host activation behavior.
