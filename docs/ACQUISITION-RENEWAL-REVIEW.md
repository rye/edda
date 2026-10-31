# Bounded acquisition renewal review

Migration29 adds an explicit operator-only renewable commitment. The existing
byte, source/staging, reservation-count and resource-policy limits remain in
force. Each execution freezes its policy revision, host/path attestation,
1–300 second TTL and absolute overall budget of at most86,400 seconds. Renewal
extends the same token with a monotonic fence; it does not create a replacement
token, restart an expired execution or change frozen scan selection.

The two new SQL ports use SECURITY INVOKER and check both current and
authenticated session operator identities. The caller still needs the actual
underlying privileges. Neither ordinary runtime logins nor a trusted session
downscoped to the isolated ingestion owner gains renewal authority. An operator
definer wrapper does not authorize an untrusted session. The Rust renewable
entry points perform the same identity check before independently committed
observation invalidation/measurement. Applying the old session-only convention
inside SECURITY DEFINER was rejected during review; existing older operator
conventions were not broadened by this increment.

Fresh same-host measurement commits independently before renewal. The frozen
policy, host/volume and targets must still agree. Actual target bytes must fit
their original commitment, admission must remain allowed, and the observation
must be newer than the one used by the prior lease. SQL compares the token,
policy and old fence and rechecks the old expiry after admission. Missing,
stale, expired or drifted state is a refusal, with the original commitment kept
for explicit recovery. Raw SQL BEGIN and SQLx outer transactions are refused
before observation so renewal cannot commit caller work or hide invalidation
inside a caller rollback.

Local progress uses monotonic deadlines. A successful SQL extension with a late
acknowledgement cannot revive expired/cancelled local work. Cancellation is
sticky across every Arc producer/consumer guard. An abandoned renewal future
also terminalizes the guard; dropping all guards does not release the SQL token.
Explicit release does not delete partial source/staging bytes and requires a
fresh observation before capacity becomes available again.

The independent `acquisition_renewal_review.rs` acceptance covers:

- Both SQL identity directions, a normal operator positive control, closed
  invoker ownership, and Rust rejection before any observation changes.
- Abandoning a renewal blocked on the actual writer fence; every cloned guard
  immediately stops while observation and the SQL commitment stay unchanged.
- A deferred COMMIT barrier held until a producer observes its old deadline.
  The server then commits a still-live extension, while the late acknowledgement
  leaves every local clone terminal. A stale SQL fence cannot change that row.
- Real files exceeding a target commitment, frozen policy revision changes and
  host-identity drift, with failed measurement remaining invalid.
- A caller sentinel row inside raw BEGIN, unchanged observation/token state and
  retained rollback ownership after refusal.
- An expired renewed token preventing format3 backup; explicit release plus
  fresh measurement enables a positive backup. Backup never silently frees the
  outstanding commitment.

The pre29 configured-profile proof in `service_upgrade_review.rs` removes only
29's additive objects from a real current fixture. Standalone migration restores
the two new ports under the isolated bound owner, while preserving exact old
function OIDs, owners and ACLs. It is explicitly a controlled downgrade fixture,
not a reconstruction of an unavailable historical setup binary.

The Broad report path rechecks liveness after potentially blocking directory
sync and immediately before publication. A filesystem call already in progress
cannot be interrupted by these cooperative checks. The independent tests do
not simulate a stalled physical fsync or establish a hard real-time I/O bound.
The importer owner's process tests separately exercise actual short-TTL renewal,
absolute deadline cutoff and partial progress; no clock is mocked.

All proofs use isolated generated databases, private owned temporary files and
owned child processes. No live acquisition, policy, credential or service is
changed. Measurements are advisory admission evidence rather than disk quotas.

```text
cargo test -p edda-runtime --test acquisition_renewal_review --test service_upgrade_review -- --include-ignored
cargo test -p edda-importer --test acquisition_renewal -- --include-ignored
```
