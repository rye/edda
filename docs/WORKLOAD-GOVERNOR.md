# Workload governor: observation-only systems pilot

An authenticated spatial systems search is still one future. The existing walk
reads bounded shells and preserves its deadlines, ranking, coverage and
checkpoint rules. This pilot observes each shell that the current implementation
would execute. Explicit coordinates, explicit checked radius, and no name-prefix
or survey filters select the HTTP pilot. Only the account supplied by the verified
dashboard session can enter its account budget. The owner/reader bearer, guest and
background work do not participate. Guest budgets remain unchanged.

The search library has an explicit execution-scoped observer; a configured
`Shadow` supplies account/global rolling cost balances and overlapping-operation
counts. Estimation is configured millisecond-cost-per-cell, not a CPU measurement.
Each completed shell produces a receipt: process-local invocation and operation
numbers, cell count, decision, one attempted SQL read, SQL-facing wall elapsed
(includes network, transaction setup/teardown and row decoding), outcome, and the
request's pool-wait observation if a meter collected it. A dropped future reports
the observed time. Its SQL may go on until the statement timeout, which is the
time that was left when the shell started. The charge is that time, or the
observed time if it is longer. This is not proof the database stopped or a
measurement of any subsequent server work.

A search waits for its connection once. The pool wait is not charged, but every
shell of the search repeats it and is judged by it. So one slow connection marks
each later shell as `Pressure`, even if the pool has long recovered, unless
`Deadline` or `TrackingFull` applies first. `refused_by_shadow` counts all of
these shells. It counts shells, not searches or slow connections, and must not be
read as how often the pool was under pressure.

A failed/timeout attempt also settles. One RAII receipt settles each started
shell; an invocation dropped before the first shell has no charge.
Account keys are private in memory, redacted from debugging, and never included
in the report. Account state and recent receipts are bounded; accounts with
replenished balances and no in-flight operation can be forgotten. New identities
that do not fit use one shared overflow budget. When a slot later frees, the
next operation from an overflow account may receive a fresh individual balance;
its prior cost remains in the global budget. This is an observation limitation,
not an acceptable enforcement policy. Monotonic totals remain when old receipts
leave the ring.

The policy decides eligibility before recording the observed attempt. A
would-wait/refuse decision does not delay or reject anything, and the real shell
is charged even when a shadow decision was ineligible. Accounts cannot borrow
one another's budget; the global budget/concurrency and pressure observation can
limit hypothetical eligibility.

Nothing outside tests can turn the measurement on. Only a test build has the
function that gives the HTTP server a `Shadow`, so a deployed server observes no
shells and writes no receipts, and nothing there reads a report. No server
configuration or production limit is added. There is no new endpoint,
request/response property, persistence or exported account label. Synthetic
fixture values are not recommendations.

## Resource boundary and remaining work

Do not turn these observations into waits. `Start` holds an owned pool
connection for the whole operation, or a lent session in the background
snapshot path. The latter must keep its snapshot. A shell starts a nested
transaction; timing a dropped future does not establish that SQL finished.
The observer never awaits a permit, does not spawn work, and reserves only
hypothetical accounting capacity. Therefore this pilot cannot prove safe
enforced admission, a real bounded fair waiter queue, exact database CPU, or
resource release after an abandoned query. It records why a request would
wait/refuse rather than creating a real queue. Before enabling enforcement,
design admission **before** taking the pool connection, or stop at an authorized
checkpoint, release the connection and re-enter without violating data-version
or retained-snapshot guarantees. A bounded queue of eligible operations must
respect per-account ordering, pressure, deadlines and cancellation, and hold
actual permits until the statement finished or cancellation is safely confirmed.
Do not apply independent guest quotas.

The fixture demonstrates policy arithmetic and bounded telemetry independent of
a database. Two ignored tests need a disposable PostgreSQL server: one compares
fresh and resumed walks with and without an observer, also when they run out of
time, fail or are refused, and one sends searches of real sessions through the
dashboard route. Other search types, name resolution, survey plans,
non-shell statements, search setup/continuation metadata queries, background
parts and ingestion are not instrumented by this pilot. No rollout, production
thresholds or query pacing is authorized here.
