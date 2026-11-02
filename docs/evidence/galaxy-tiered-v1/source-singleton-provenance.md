R16 singleton control, lead-owned synthetic fixture only.

Fixed test source SHA-256: `c5321d7026ff490b7ca61bdf4f1d6633930340f1451e7946160f5e186638c7c2`.
Pre-fix import_batch.rs (c59a6dc) SHA-256: `ded2867f8175e4ca7e7397805d7e63d30f1ffd02ef93bf510942db7aa85ac1d0`.
Corrected import_batch.rs SHA-256: `c9ff4d7429ff08ef8b9bc29d148b237f06a6368c8415a05b84e7b20520ded704`.
Red transcript SHA-256: `5bfca19f1bc9fdc5ec7be27b3ca40c3d8588b4afca63ef80bc95e57cdcd2ac63`.
Green transcript SHA-256: `bb7234998c5073f6c6152da153f6a583eea420aba555704f2de8b069a24ec470`.

Both controls ran exactly:

```sh
cargo test --offline -p edda-galaxy --lib tiered::storage::import_batch::tests::singleton_index_exception_preserves_original_coordinates -- --exact --ignored --nocapture
```

Red compiled and executed the fixed new test against the pre-fix source writer:
exit 101, one failed test, runtime error "encoded replacement exceeds byte cap".
Green used the identical test after routing the oversized singleton through the
existing guarded scalar writer: exit 0, one passed test. Input serialization is
9,438,529 bytes, between the 8 MiB bulk cap and 64 MiB source singleton cap. The
original underflowing decimal is retained in source-coordinate evidence; directory
XYZ is finite zero. This avoids conflating a large display name with PostgreSQL's
independent B-tree index-row constraints. First-read evidence hashes match input,
there is no invented detail representation, and no real source was read.

The explicit owned fixture has a 180-second timeout and 256 MiB periodic storage
bound, isolated DB/data directory/socket/credentials and Drop cleanup. Final green
allocation sample: 41,852,928 bytes. This is not an absolute quota or peak forecast.
No schema, migration, source retirement, live ingestion, server lifecycle or other
worktree changes occurred. The bulk API's existing 8 MiB contract is preserved.
