# R20 database delegation regression

Reviewed red runtime61bb5587e78e2824131346da6c2fd68be718fd32.
Exact command uses the isolated lead output and the named owned fixture:

```sh
CARGO_TARGET_DIR=/private/tmp/edda-v1-integrate-build-ff2d/target \
CARGO_BUILD_BUILD_DIR=/private/tmp/edda-v1-integrate-build-ff2d/build \
cargo test --offline -p edda-galaxy --lib tiered::access::import_writer::tests::dedicated_import_writer_grants_and_denials -- --ignored --exact --nocapture
```

Red import_writer.rs SHA25691f40c2aa1cbd0264de3fd5ca47527c799e946eabfd30e88f0db87dcdd47af59;
green6e6aaee13a4f60b69a03c53a749fc622f1750e3a938a9601d1dc759163f9fc28.
The identical test SHA256 is768baa15ac982266ead76d2f807e494d5afe84db42fd76fcc7c2d7d7d4a60785.

Red exited101 in0.96s: both audit/provisioning accepted database CONNECT grant
option. Green exited0 in0.98s: both refuse; final allocated sample42,008,576B.
The owned fixture revokes PUBLIC CONNECT, confirms the grantee lacks CONNECT,
then uses the restricted source connection to actually grant CONNECT to that
other role. After checking refusal results it revokes the test delegation and
grant option. No database/application outside the unique owned fixture is touched.
The correction adds pg_database.datacl to the existing no-grant-option ACL audit;
it grants no new capability and does not silently revoke the operator's ACLs.

Original R19's22 column/database-CREATE cases stay green in the same fixture.
Logs:import-writer-r20-red.txt and import-writer-r20-green.txt. Only trailing empty
lines are trimmed from these sanitized transcripts. One owned cluster,256MiB
periodic bound,120s timeout; this is not a storage capacity proof.
