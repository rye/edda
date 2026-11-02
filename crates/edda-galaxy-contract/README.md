# V1 executable contract candidate

The lead owns these Rust interfaces, SQL identities and fixtures. The contract
must pass independent review at an exact commit before dependent workers start.
The base gate passed at 7a4c3c6b96bb4e56f54f01d23e2473add5b1d9b5 and the
bounded implementation baseline passed R7 at 92a0a786. Additive migrations and
opt-in runtime consumers are implemented and tested in disposable fixtures; no
live conversion, activation or load has run. Production cutover remains separate.

[CONTRACT.md](CONTRACT.md) is normative, together with
[SOURCE-MAPPINGS.md](SOURCE-MAPPINGS.md), Rust validation/reference reducers and
`sql/{details,markets}.sql`, registered verbatim by additive migration 0039.
Existing components remain authoritative until operator cutover. The additive
[IMPORT-RECOVERY.md](IMPORT-RECOVERY.md) stage contract has its own executable
fingerprint, shared outcome fixture and migration 0040; dependent importer work
requires its separate independent review. This leaves the active preflight
selection fingerprint unchanged.

## Frozen addressing

- World plus canonical decimal u64 identity; leading zeros and overflow rejected.
- Directory contains identity, name and finite f64 XYZ in Ly, within ±10,000,000.
  Evidence, mutable metadata, membership and details are separate.
- Addressing uses floor(XYZ × 1024) ticks, including negative coordinates. Roots
  are 1024 Ly cubes at origin zero. Bounds are half-open on all three axes.
- Child bits are x=1, y=2, z=4. Maximum depth is 20 (one-tick leaves). Compact IDs
  are three big-endian i32 roots plus a sentinel-prefixed 3-bit-path u64 (20 bytes).
  Readable addresses are `v1/x/y/z/<octal children>`. Bounds remain external.
- Split above 1,024 systems or 4 MiB canonical tree payload. Whole systems stay
  together. Hard encoded system and chunk caps are 64 MiB, including the envelope.
  Unsplittable overflow defers atomically. Addresses are input-order independent;
  the subdivision tree may depend on history. V1 never merges cells.
- Actual-coordinate region selection freezes upstream f64 subtract/multiply-83/
  divide-4096/floor arithmetic, including its boundary regression. Finite Y does
  not affect region identity. The pinned MIT map is a community approximation.

## Shared proofs and remaining acceptance

`tests/fixtures/rules.json`, `semantic-roundtrip.json` and
`market-reconciliation.json` specify expected outcomes independently of adapters.
Pure tests enforce identity, cells, pinned classification, checkpoint/accounting,
provenance/conflicts/extensions, market separation and market reconciliation.
Explicitly ignored owned-PostgreSQL tests exercise SQL authority, a reader paused
between lookup/retrieval during unpack, rollback/cancellation, market current/history
separation, age rules, exact grants and adversarial spatial distributions. Each
fixture has a 256 MiB periodic storage bound and a 90–120 second runtime bound.
This is admission checking, not an absolute filesystem quota.

The small adapter → index → packed → unpacked → existing query proof comes next.
Real domain round trips, splits, concurrent writers, importer crash/replay, affected
HTTP/MCP paths, final migration/audits, backup restoration, physical churn and a
full-source preflight remain implementation acceptance work. Fixture success does
not establish regional acceptance or authorize a substantial live load.

## Physical evidence and correction

The historical prototype measured 15,024,128 bytes of market relations for 1,000
synthetic 366-commodity snapshots, including prototype provenance, indexes,
ordering/current/access state and ten staged replacements. It is not the final
schema, a regional forecast or evidence that every production peak fits. The user
subsequently approved one total 1 GiB market allocation; no source/visibility split.

The historical collinear point-GiST measurement was 18,440,192 bytes, increasing to
20,774,912 after rebuild. A later adversarial test measured line, plane, coincident,
grid and scatter distributions, comparing exact points with one-tick padded cube
keys and an exact-radius oracle. Padding reduced the line index to 98,304 bytes;
other distributions varied. The selected index keeps exact XYZ post-filtering.
These tiny distributions do not justify a dump-wide forecast. Representative
measurements and peak/WAL accounting remain load blockers.

**Evidence correction:** the old report's `cluster_allocated_bytes=101619125`
was the sum of logical file lengths, excluding directories. It was mislabeled;
retain the original transcript as historical evidence. New reports distinguish
`cluster_logical_file_bytes` from allocated blocks, with inode deduplication and
directory allocation. The latter is used for the ceiling ledger.
