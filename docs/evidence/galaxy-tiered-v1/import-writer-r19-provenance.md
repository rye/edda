# R19 privilege regression evidence

Original reviewed runtime:428eebdb541f4fc13e12005b985e31d77a24f6f0.
The unchanged new test fails before the audit correction and passes after it.
Exact command, with isolated output:

```sh
CARGO_TARGET_DIR=/private/tmp/edda-v1-integrate-build-ff2d/target \
CARGO_BUILD_BUILD_DIR=/private/tmp/edda-v1-integrate-build-ff2d/build \
cargo test --offline -p edda-galaxy --lib tiered::access::import_writer::tests::dedicated_import_writer_grants_and_denials -- --ignored --exact --nocapture
```

- Red runtime import_writer.rs SHA256:66fb65628c5bafb690a9c093aaf4ab06a26ab8838ca449ed91fae7a9ece75609.
- Green runtime SHA256:91f40c2aa1cbd0264de3fd5ca47527c799e946eabfd30e88f0db87dcdd47af59.
- Identical test SHA256:9b1fdd4fc8f05b63790008f29b25f121d778fbad66456ebcfc04f9439da2ec93.
- Red:exit101,1.06s, all22 audit/provisioning decisions incorrectly accepted.
- Green:exit0,0.94s, all22 decisions refused; allocated sample42,008,576B.
- Retained transcripts:import-writer-r19-red.txt and import-writer-r19-green.txt.

The nine protected-column cases are INSERT/UPDATE/REFERENCES on each of legacy
migration,tiered migration,conversion progress. They use named non-grant-option
ACLs, which structural shape does not reject. UPDATE is actually exercised through
the restricted connection, leaving synthetic values unchanged. Direct and PUBLIC
CREATE on the owned fixture database are both demonstrated by creating/dropping
an otherwise empty source_escape schema after capturing the audit result.
The grant helper refuses unsafe capabilities; it does not revoke them on behalf
of the operator. Tests revoke each injected permission before the next case.

One owned isolated PostgreSQL cluster per invocation,256MiB periodic bound,120s.
No real application database,server,source or private payload was touched. Cluster
cleanup uses the existing ownership controls. The green change also provisions
CONNECT explicitly; the separate source engine proof revokes PUBLIC CONNECT in
its fixture before granting and importing/resuming/terminal-repairing.
