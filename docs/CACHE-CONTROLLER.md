# Bounded cache controller and demand admission

`edda-cache` owns private policy, coarse interest, pins, demand/rate records and
the controller. Migration 0009 belongs to ingestion and adds expiring job
interests; 0010 belongs to cache. Neither schema is readable by public catalog
readers. Public identities and coordinates stay catalog-owned. Cache never
parses journals/provider payloads or promotes private coordinates into public
observations.

This implementation is tested with disposable PostgreSQL and synthetic private
data. The development database has the schemas but no configured cache policy,
controller, live interest credential or automatic eviction. The executable
verifies a restricted service login before binding; operator credentials fail
closed unless the explicit isolated-development bypass is selected. Closed SQL
ports and real-login/process proofs are described in [SERVICE-ROLES.md](SERVICE-ROLES.md).
Role installation and service activation are explicit operator operations.

## Operator commands

All new maintenance is Rust, under the existing catalog CLI:

```sh
cargo run --quiet -p edda-catalog-cli -- cache migrate
cargo run --quiet -p edda-catalog-cli -- cache status
cargo run --quiet -p edda-catalog-cli -- cache configure --policy-file policy.json
cargo run --quiet -p edda-catalog-cli -- cache interest --projection-file interest.json
cargo run --quiet -p edda-catalog-cli -- cache pin --system-id 123
cargo run --quiet -p edda-catalog-cli -- cache tick
cargo run --quiet -p edda-catalog-cli -- cache prune-demands
```

`configure` requires the expected current revision when replacing existing
configuration. It expires old intent, withdraws its pending priority and
invalidates guards atomically. The configured commander cannot change in place.
`interest` accepts only the minimum interest schema, never full commander
context. Source generation changes after a confirmed location require explicit
operator reconciliation through the audited
[generation-adoption workflow](INTEREST-RECONCILIATION.md). Older revisions do
not overwrite current position or freshness.

An example small-sample policy is:

```json
{
  "version": "bounded-cache-v1",
  "commander_id": "local",
  "max_radius_ly": 150,
  "protected_radius_ly": 150,
  "stale_after_seconds": 3600,
  "requests_per_minute": 12,
  "max_active_per_principal": 4,
  "max_active_global": 16,
  "max_scope_systems": 16,
  "max_job_bytes": 16777216,
  "max_job_bodies": 50000,
  "max_reserved_bytes": 536870912,
  "background_job_slots": 4,
  "demand_ttl_seconds": 600,
  "cooldown_seconds": 60,
  "minimum_normalizer_revision": 2,
  "protection_ttl_seconds": 60,
  "max_pins": 256,
  "allow_eviction": false
}
```

These are explicit finite sample budgets, not measured production tuning.
Pending byte reservations are conservative work limits, not allocated RAM or
claimed total database/WAL/disk use. Each admitted system reserves the configured
per-job cap. An unknown public scope reserves the maximum system count; unknown
cost is never free. Background slots reserve their own part of the global
budget. The importer separately caps active leases at two. Catalog/source size,
peak aggregate memory, WAL/headroom and watermark acceptance remain required.

Resource migrations 0020/0021 additionally require configured finite physical
budgets and a fresh attested local-volume observation. The SQL gate includes
frozen active intent/background commitments and pending work; it repeats checks
even for callers bypassing the Rust preflight. Missing/stale samples or pressure
deny new admission and make HTTP readiness return 503; expiration, withdrawal
and retained reads continue. See [RESOURCE-ADMISSION.md](RESOURCE-ADMISSION.md).

## Minimum private interest

The ingestion API adds an optional `--interest-token-file` and configured
`--commander-id`. Its new `GET /internal/v1/commander-interest` uses that
independent bearer. The main bearer cannot use it, and the interest bearer
cannot ingest or read context, inventory or events. The payload includes only
commander ID, source generation/revision, confirmed position, source observation
time, receipt time and transport gap. It excludes names, public system address,
materials, targets and raw payloads. An uncertain store refuses reads.

Location and this view derive under one store lock from the same contiguous,
durable raw prefix; restart rebuilds both. No controller/network call enters
journal acceptance. The controller persists only this minimum projection.
Confirmed movement can change the center. Source age, future/unknown time and
gaps determine stale priority; polling/receipt never refresh an old observation.
Stale interest remains protected with reduced priority. An unlocated/missing
interest projection cannot certify complete eviction protection.

The controller polls this scoped endpoint when configured, retaining prior
interest on outages. Persistent state plus polling supplies correctness; no
in-memory notification is required. No live ingestion restart or new credential
was performed for this increment.

## Authenticated demand endpoint

`POST /internal/v1/hydration-demands` accepts center, radius, detail tier, a
64-character query fingerprint and bounded idempotency key. It rejects unknown
fields, including a caller-supplied commander ID. Authentication binds the
principal and configured commander on the server. The demand bearer is
independent of the interest bearer. Initial controller hosting is loopback;
remote protected transport remains unfinished. The cache SQL role profile is
implemented; no live service credential was enrolled.

Receipts are `accepted`, `coalesced`, `rate_limited`, `rejected_budget` or
`unavailable`, with bounded reason, demand ID/expiry and processing phase where
applicable. Acceptance records intent; it does not promise available bytes,
complete geographic knowledge or successful hydration. `processed` means the
source work completed, while catalog coverage/freshness remains separate.

Rate limits survive process restarts and count idempotent retries. Exact
idempotency conflicts are rejected. Same-principal requests contained inside
an existing same-tier sphere coalesce conservatively without extending expiry.
Active scopes, systems, radius, global reserved work bytes, expiry, cooldown,
history and principal count are bounded. Policy/intent creation and ingestion
job-interest updates share a transaction. Store errors produce an unavailable
receipt. Configured MCP search submits a post-query suggestion through the
SQL-free `edda-cache-client`; it retains the successful result independently of
admission. The MCP integration uses a one-second sub-budget and separate bearer,
with normalized query fingerprints and minute-bounded retry keys. See
[MCP-BRIDGE.md](MCP-BRIDGE.md). No live MCP demand endpoint was configured.

The client has a two-second deadline, bounded response body and receipt schema,
and refuses redirects, credential-bearing URLs and insecure remote HTTP.
Loopback HTTP requires explicit local-testing opt-in. HTTP request bodies are
capped at 16 KiB, request concurrency at two and the controller pool at two
connections. Failed/degraded demand admission must not discard usable query
results.

## Work and priority

Each known public system receives independent work, so prepared sources for
part of a region can make progress while others wait. Empty public scopes wait
for operator-prepared/publicly cataloged identities; private interest does not
create catalog rows. Dense or over-budget demands are rejected visibly.
Queries never schedule downloads, upstream gzip scans or provider calls.

Pins rank at 100, explicit demand at 90, confirmed active interest up to 75,
and stale interest up to 35, with bounded distance falloff inside protection.
Background admission selects a configured number of gaps. A retained nearest
system does not hide farther missing detail. Priority admission can be partial;
guard certification cannot silently truncate the protected sphere.

Ingestion stores expiring interests separately from permanent operator priority.
Expiration/withdrawal removes pending influence and cancels orphaned pending
interest-managed work. Already leased bounded work may finish and remains
protected. A newly verified immutable source can reopen completed work for
still-active intent; unchanged source registration is inert. All catalog
reconciliation still uses source evidence and active normalizer revisions,
not acquisition time as observation freshness.

## Retention and maintenance

Interest, pin and lease changes invalidate catalog protection in the same
transaction. Protection rebuild reads the latest frozen cache state and active
lease IDs under the catalog writer lock. It uses indexed bounding-cube pruning
and the exact Euclidean radius, includes pins/leases and refuses missing or
truncated protection. Snapshot validity and catalog generation remain fenced.

The operator `plan` command creates a bounded dry run through catalog ports.
`execute` additionally requires configured eviction permission and an unchanged
saved plan. Newly pinned/moved/leased data invalidates old plans. Catalog detail
deletion, coverage downgrade and generations commit together; permanent public
coordinates, identities and source history survive. No automatic watermark
executor or live eviction is activated.

`watermark-plan` adds an explicit bounded candidate dry run and advisory target
to the configured low database watermark. High/low pressure hysteresis persists
only through fresh observations. Execution still uses the same guarded saved
plan and explicit eviction permission; row removal is not a claim of recovered
filesystem space.

`prune-demands` is a dry run unless `--execute` is supplied. It removes at most
256 expired demand/key/link records older than a configured 1-hour to 30-day
window. Active intent, job/attempt history and catalog facts survive. Idempotency
keys can be reused only after that old receipt history is explicitly pruned.
Global hard bounds are 8,192 demand rows, 32,768 idempotency aliases, 128 aliases
per demand and 1,024 principal rate records. Exhaustion stops admission visibly.

## Evidence and remaining work

```sh
cargo test -p edda-cache --tests -- --include-ignored
cargo test -p edda-ingestion --tests -- --include-ignored
cargo test -p edda-ingest-api
```

The cache tests cover rate/idempotency/containment and byte/scope limits, expiry,
cooldown, rollback, cleanup, independent partial-source progress, refreshed
sources, stale-versus-receipt priority, pins/movement, farther gaps, exact sphere
boundaries, lease protection, stale plans, policy-disabled deletion, retained
identity/coordinates and eviction followed by demand-driven rehydration.
HTTP tests cover authentication, scope injection, degraded store receipts and
client transport policy. Server tests verify independent credentials, excluded
private fields, targets preserving the confirmed center, persistence uncertainty
and raw replay rebuilding the same minimum projection.

Real restricted-role and controller process-kill/restart proofs now pass;
MCP protocol tests cover coalescing, rate/budget limits, opt-out, independent
authentication, controller outage, timeout and cancellation while retaining
query results. Permanent catalog facts and generation remain unchanged.

The same demand bearer now supports a [read-only receipt status](HYDRATION-STATUS.md)
endpoint. It returns only its server-bound principal's bounded phase/job counts,
never requests, centers or source paths. Reads remain available when resource
admission is degraded and do not change rate/intent/protection state. MCP can
request it explicitly with `get_cache_coverage`'s optional `demand_id`.

The importer closed public-merge capability and isolated database restart/crash
proofs now pass separately. Still required: complete backup/restore acceptance;
aggregate resource metrics and cost-based tuning; full streaming/admission/staging and
measured source preparation. Automatic speech remains outside this core loop.

## Operational selection metadata stays private

An extract's full manifest can include a selection center derived from private
commander context, along with input hashes, labels and preparation metadata.
Treat those archives as private operational files. New Unix publication
packages use owner-only directories; existing archives are not automatically
repermissioned. The catalog stores a whitelisted public projection enforced by
migration 0011, and source search output excludes selection geometry/labels.
Complete original manifests stay in ingestion's private source registry and
operator archives; public source hashes and observation identities are retained.
