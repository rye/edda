# Bounded HTTP credential overlap

The ingestion API supports an explicit startup overlap for rotating its collector,
private-reader and minimum-interest HTTP bearers. Current credentials still come
from `--token-file`, `--reader-token-file` and optional `--interest-token-file`.
`--credential-overlap-file /private/overlap.json` adds at most one previous token
for each already enabled audience. Omit the flag to retain current-only behavior.
No journal enrollment, stream, sequence, SQL role or authority changes.

The version1 document contains optional audience entries; omit any audience that
is not rotating. This template uses placeholders for integer Unix-second expiry
values, which must be replaced before use:

```text
{
  "version": 1,
  "collector": {
    "token_file": "/private/credentials/previous-collector",
    "valid_until_unix": <future Unix seconds>
  },
  "reader": {
    "token_file": "/private/credentials/previous-reader",
    "valid_until_unix": <future Unix seconds>
  },
  "interest": {
    "token_file": "/private/credentials/previous-interest",
    "valid_until_unix": <future Unix seconds>
  }
}
```

Previous paths must be absolute. The document is capped at 16 KiB and each token
file at 4 KiB. Active tokens must contain 24–4096 visible ASCII bytes after
trimming. Unknown fields/versions, empty documents, malformed inputs, active
overlaps longer than 24 hours and shared collector/reader credentials are
refused before state creation. Every active previous token must differ from
all current and previous tokens, including its own current token. A previous
interest token cannot enable a disabled current interest audience. Validation
prepares all entries before installing any of them.

The document and active previous files must be regular private inputs. Unix
checks refuse group/other permissions, symlinks and hard links; no-follow and
nonblocking opens plus identity/size/time checks detect replacement or mutation
during a bounded read. New overlap handling does not change the compatibility
rules of existing current-token files. Store all credential files privately;
OS credential-store and native Windows ACL/race acceptance remain separate.
Raw secret values, hashes and document contents are never emitted in diagnostics.

## Expiry and request lifetime

Previous authorization ends when the server's Unix clock reaches the configured
second, or the startup-derived monotonic deadline is reached, whichever occurs
first. Full subsecond precision is retained when deriving that deadline. App or
credential clones do not restart grace. Absolute expiry is evaluated again
against the server clock on restart; already expired entries are ignored without
opening their token files. They cannot be revived by leaving the same document
in the launch configuration. Within one process, monotonic time prevents a
backwards wall-clock change from extending the originally admitted grace.

Existing audience boundaries remain unchanged: a previous collector token cannot
read private state, a previous reader cannot ingest or read minimum interest,
and a previous interest token cannot do either of those things. Authentication
still rejects duplicate Authorization headers and is checked before upload-body
buffering and again in the ingestion handler.

Reader SSE subscriptions keep their authorization's original deadline. A previous
reader's idle subscription closes at its monotonic expiry, and validity is checked
before and after each event wait. Current-token subscriptions continue. The
cutoff controls new frame admission; previously buffered network bytes cannot
be withdrawn. Already admitted finite HTTP work may finish after credential
expiry, including a durable receipt; it is not canceled or rolled back to hide
accepted raw records.

## Deliberate operator workflow

1. Prepare new, independent token files, for example with
   `eddington admin create-token /private/new-reader-token`. This creates a new private
   OS-random token file without printing its contents or replacing an old file.
2. Prepare a private overlap document naming the previous files and explicit
   expiries no more than 24 hours away. Current arguments point to the new files.
3. Deliberately restart the API with the same authority/data directory and the
   overlap flag. No command in this feature stops or restarts a live service.
4. Update/restart collector and reader clients to use the new credentials during
   grace. Retain the collector's existing state directory; do not reset its
   enrollment, cursors or spool. An expired collector credential fails with its
   durable pending data retained, ready for an explicit retry using the new key.
5. Retire the previous files/document separately when desired. Expired entries
   may remain in the document after their files are removed; a subsequent API
   restart still accepts only current credentials for those entries.

This is startup-configured HTTP bearer overlap, not hot file reload, PostgreSQL
password rotation, OS credential-store integration, MCP inbound bearer rotation
or collector stream handover. No live credential was generated or rotated by
the implementation tests.

## Evidence

Deterministic clock tests cover Unix and monotonic boundaries, subsecond precision,
backwards-clock protection, cloning, duplicate headers, current-token continuity,
expired entries after restart, atomic alias refusal and disabled scope. File
checks cover public permissions, links, oversized inputs and redacted parse errors.

The real API process proof authenticates old/current tokens within their own
scopes, rejects cross-audience use, observes idle old-reader SSE closure and
continued current-reader delivery, rejects an expired collector without advancing
the durable prefix, then accepts its unchanged next record with the current token.
Duplicate retry and restart retain sequence/counts. Removing expired token files
while retaining the document does not prevent current-token startup or revive
old credentials. Configuration failures occur before state creation, including
current/previous aliases, repeated previous tokens, disabled interest, excessive
grace, unsupported versions, empty documents and shared development credentials.

Integrated verification passes architecture checks, strict workspace Clippy and
255 ordinary tests (203 explicit acceptance cases remain ignored). All nine
owned SQL API process regressions pass. Private evidence:
`.eddington/results/credential-overlap-fast-2026-10-31.log`,
`credential-overlap-process-2026-10-31.log` and
`credential-overlap-sql-process-2026-10-31.log` in the same directory.
