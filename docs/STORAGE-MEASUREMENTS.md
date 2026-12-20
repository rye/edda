# Operator storage measurements

Run a read-only Rust report against an already migrated dedicated database:

```sh
cargo run --quiet -p edd-catalog-cli -- runtime storage
cargo run --quiet -p edd-catalog-cli -- runtime storage --exact-catalog-counts
```

The report inventories at most 512 managed tables/materialized views. It reports
main heap, table/TOAST/fork, index and total allocated bytes separately, plus
whole-database bytes and the difference not attributed to managed relations.
Planner row estimates may be stale or unknown. Optional exact counts cover five
fixed public catalog tables and use a five-second statement deadline; they are
operator work, never part of a query or request handler.

Ingestion supplies only aggregate registered-source counts and declared stream
bytes. Manifest content, individual source scope, paths, private coordinates and
raw payloads are excluded. Registry counts may repeat identities across source
snapshots and do not measure physical archive duplicates or unregistered files.
Read-only repeatable-read protects logical counts, but physical size functions
describe live allocation and are not an MVCC storage snapshot.

The 25 October 2026 development sample measured 11,400,895 database bytes and
2,342,912 managed-relation bytes at catalog generation 9. It held two system
identities/positions, 76 body identities, 121 body observations and 871 material
observations. The private source registry held one declared 20,125-byte stream,
one source-system entry and 45 source-body entries. Evidence:
[storage-sample.json](../.eddington/results/storage-sample.json).

Per-row figures include allocated-page/index overhead and multiple retained
source observations. Tiny sample ratios are not estimates of galaxy-wide
requirements. This command does not measure filesystem free space, raw archive
copies, WAL/temp/backup headroom, peak aggregate RAM, CPU or throughput. It does
not implement high/low watermarks, admission pauses or automatic cleanup. Those
remain explicit resource acceptance work before broader source acquisition.

The isolated consistency/privacy proof is:

```sh
cargo test -p edd-runtime --test storage -- --ignored
```
