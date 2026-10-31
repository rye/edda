# Explicit source service CONNECT capture

The default offline backup still refuses unrelated LOGIN database ACLs.
An operator can explicitly authorize source-only CONNECT exclusions for an
already enrolled Commander profile. Capture audits each existing login using
the identity, effective capability and persisted-default checks from
[`audit-login`](COMMANDER-ENROLLMENT.md). It changes no source roles, memberships,
defaults or grants. All prepared-authority, quiescence, snapshot, raw archive
and resource limits still apply.

Create a private regular JSON file (Unix mode 0600, no links, at most 16 KiB):

```json
{
  "version": 1,
  "profile_id": "REPLACE_WITH_EXISTING_PROFILE_UUID",
  "logins": [
    { "login": "edda_writer_service", "capability": "ingest" },
    { "login": "edda_reader_service", "capability": "reader" },
    { "login": "edda_interest_service", "capability": "interest" }
  ]
}
```

The list must contain 1–16 distinct valid login names. Each must already have
the declared capability for that exact profile and an explicit nondelegating
CONNECT grant on the source database. The operator and all ten bound public/
private role identities are excluded from this list. Missing logins, incorrect
scopes, stale profiles, unlisted external ACLs and elevated identities fail.
The exception admits only CONNECT as a grantee. CREATE, TEMPORARY, grant options,
service grantors, object ownership, object ACLs and default ACLs are not admitted.

Add this flag to the existing quiesced `runtime backup` invocation:

```text
--commander-service-connect-file /private/operator/service-connect.json
```

The CLI verifies operator authority before opening the selected document.
Library callers can use `backup_with_commander_service_connect_file`, or provide
a typed `CommanderServiceConnect` to `backup_with_commander_service_connect`.
The original `backup` API retains its strict behavior.

Opted-in bundles without companion files use manifest format 4 and record `source_service_connect` with
the exact profile/list. Missing metadata, a mismatched profile, bound-role aliases
or a downgrade retaining this field fail before restore publication. Formats
1–3 retain their encodings and do not carry this field. Older binaries refuse
format 4. The normal [trusted local bundle](BACKUP-RESTORE.md) boundary applies;
this metadata is not a signature or an authenticity guarantee. Bundles containing
the companion directory use [format5](BACKUP-COMPANION-RECOVERY.md), retaining
the same optional source-only CONNECT audit and closed restore behavior.

Restore never uses the list to authorize a role or grant. It creates only the
fixed inert bound identities, excludes database access/property dump entries,
closes PUBLIC and bound-role CONNECT, and retains Commander quarantine pending
explicit physical rebind. Source service logins, memberships, credentials and
CONNECT grants are not restored. Target enrollment and CONNECT remain separate
operator actions.

Reports include `source_service_connect_excluded` and
`source_service_connect_restored=false`. Format 4 reports
`ownership_and_acl_preserved=false` because source database grants are deliberately
excluded, while `managed_object_ownership_and_acl_preserved=true` describes the
preserved managed objects. Default captures retain the former true value.

Four isolated proofs cover source immutability, exact checkpoint/raw restoration,
closed target access, refused scope/ACL widening, invalid manifest metadata and
the actual CLI authorization order. The copied-history recovery harness also
uses this path with three explicit source grants and checks source ACL equality.
No live services or credentials are changed by these tests.
