# Reconcile a replacement commander projection generation

Migration 0016 adds explicit operator adoption of a reviewed replacement source
generation. Migration 0019 also persists a protection fence when authenticated
polling receives a valid minimum DTO from a different generation. The successful
ingress receipt says `status: reconciliation_required`; it does not adopt that
generation. Returning a receipt commits the fence and guard invalidation rather
than rolling those effects back with an exception. No live migration or automatic
adoption is part of this implementation.

The configured private interest row holds exactly one pending generation, its
highest observed source revision, a hash of the normalized minimum DTO, and its
first detection time. There is no pending coordinate copy, raw payload or growing
history. All four fields are present together, with fixed generation/hash and
unsigned revision bounds. A different pending generation replaces this bounded
slot; generations have no inferred ordering. A higher revision or conflicting
equal-revision DTO updates the fingerprint and cache interest revision. A lower
revision or identical retry cannot overwrite that evidence.

While pending, the adopted projection and its original source/receipt timestamps
stay intact. Polling its old generation cannot clear the fence or advance that
projection. SQL guard refresh reports `complete: false` with reason
`interest_generation_reconciliation_required`; saved-plan execution explicitly
refuses, and fresh eviction planning fails. Controller ticks withdraw prior
background interests and schedule no background jobs while pending. Independent
explicit bounded public demands can still progress. Invalid DTOs fail validation
before any pending-state write or guard invalidation.

Use this workflow after verifying that the minimum projection from the scoped
ingestion API belongs to the intended authoritative replay/store. The projection
contains commander ID, generation/revision, confirmed coordinates, source and
receipt times, and transport gap only. Do not supply a context/inventory response,
raw event or planned target. Keep the request file private operational data.

```sh
cargo run --quiet -p edda-catalog-cli -- cache status
cargo run --quiet -p edda-catalog-cli -- cache reconcile-interest --request-file reconciliation.json
cargo run --quiet -p edda-catalog-cli -- cache interest-reconciliations --limit 20
```

The request is a strict JSON object with these fields:

| Field | Reviewed value |
|---|---|
| `projection` | Exact minimum `CoarseInterest` from the replacement authoritative generation |
| `expected_policy_revision` | Current positive `policy_revision` from cache status |
| `expected_interest_revision` | Current positive `interest_revision` from cache status |
| `previous_generation` | Current `interest_source_generation` from cache status |
| `adopted_generation` | Replacement projection's exact `source_generation`, different from the old generation |
| `actor` | Operator code, 1–128 ASCII letters, digits, `_`, `-` or `.` |
| `reason` | Reason code, 1–64 characters using the same alphabet |

Policy revision, interest revision and old/new generations are checked under the
writer lock. A stale request fails and must be reviewed again. The adopted source
revision can start lower in a new generation, but the cache's own interest
revision always increases. Adoption cannot erase an established confirmed
location; an unlocated replacement must first recover its authoritative last
confirmed position. Original source and receipt times remain distinct and are
not replaced with adoption time. Invalid bounded observation times remain
unknown, using the same minimum-DTO validator as ordinary polling.

If a pending fence exists, adoption must match its generation and use at least
its highest source revision. At an equal revision the normalized DTO hash must
match exactly. A later reviewed snapshot from that same generation is allowed.
Another generation, lower revision, stale cache revision or equal-revision
conflicting snapshot cannot clear the fence. Explicit operator adoption without
a pending fence remains supported. Only successful audited adoption clears the
four pending fields; an ordinary poll never clears them.

The operation retains the old and adopted minimum projections, policy/interest
revisions, actor/reason, authenticated PostgreSQL session identity and adoption
time in a private audit. Updating the projection, clearing the pending fence and
invalidating eviction protection commit with that audit. Any failure rolls
everything back, including the fence clearance. Previously
saved eviction plans fail after adoption; the next guard refresh uses the newly
confirmed center. Public identities, positions and catalog generation do not
change.

Cache runtime, importer and public reader roles have no reconciliation execution
or audit access. After adoption, the runtime can apply newer revisions within
the adopted generation. Seeing the former generation again creates a fresh
pending fence rather than silently switching back. This is an operator
capability, separate from the controller's minimum-interest polling credential.
Role setup and migration order are documented in [SERVICE-ROLES.md](SERVICE-ROLES.md).

Audit capacity is 4,096 records globally. Exhaustion refuses further adoption
without dropping existing evidence. There is no automatic audit expiry/pruning.
Operator history returns at most 100 metadata records and a truncation flag;
stored coordinate projections and source/receipt times are omitted from that
output. Cache status exposes the revision/generation needed for compare-and-swap
without printing the private center. Pending status includes only its generation,
decimal-string source revision and detection time; it excludes the fingerprint,
coordinates, raw records and source/receipt timestamps.

The isolated real-login proof is:

```sh
cargo test -p edda-runtime --test interest_reconciliation -- --ignored
cargo test -p edda-runtime --test pending_generation -- --ignored
```

It verifies ordinary-polling and runtime denials, stale policy/interest/generation
rejection, minimum-DTO scope validation, source-age preservation, private audit,
stale-plan rejection, new-region protection, continued same-generation updates,
rollback after audit insertion and fail-closed audit exhaustion. Tests use only a
disposable database and unique test roles.

The pending-generation proof additionally checks reconnect persistence, repeated
guard refresh refusal, old-generation polling, lower-revision retries, conflicting
equal revisions, full unsigned revisions, replacement pending generations,
private status output, SQL/runtime clearance denial, fixed-column bounds,
background pause, stale and mismatched adoption, and atomic recovery after an
injected post-audit failure. It verifies public catalog generation stays unchanged.
