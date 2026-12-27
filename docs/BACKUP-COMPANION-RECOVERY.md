# Companion authority recovery

Offline runtime backup now accepts the API's `companion/` directory. Previously
even its empty presence caused `unexpected archive root entry refused`, breaking
the SQL history recovery path after companion capture was introduced.

Capture requires the existing quiesced, private local archive boundary. Manifest
format5 records a separate version1 companion summary bound to the enrollment's
collector and, when present, the Commander profile. It preserves exact stored
envelope bytes: game contents, capture clocks, original receipt clocks and
retention labels. Latest snapshots and immutable `market-history/` observations
have separate digests. If present, the bounded `.route-history` companion file
is included in the summary digest and contributes to its byte count. So is
`.route-baselines`, with
[what the catalog had about each route](COMPANION-FILES.md#what-the-catalog-lacked-before-a-plot).
`.expeditions` is included in the same way, with the plans of
[expeditions](EXPEDITION-PROGRESS.md#where-it-is-kept) and what the catalog had when they started.
The catalog changes, so neither can be reconstructed. Keep a pre-upgrade
backup for rollback. Older versions refuse to back up or restore a companion
directory containing a file that they do not know: `.route-baselines` or `.expeditions`. They also refuse an
expeditions file that has [aims and added stops](EXPEDITION-PROGRESS.md#older-versions) if they lack them. Empty directory presence is preserved and bound
by the manifest's structural/hash checks; hashes do not establish authenticity.

Limits remain 64 latest filenames and 4,096 market observations / 256 MiB history,
within the existing composite archive file/byte limits. Each envelope is bounded
by the smaller of the configured file limit and 4 MiB. The route history file
is additionally limited to 128 envelopes and 8 MiB total, and the baseline file
to 128 routes and 8 MiB. The expeditions file is limited to 32 trips and 8 MiB. Capture and restore reject
invalid JSON/envelopes, collector/name/hash mismatches, invalid market identity,
wrong retention labels, scratch/unknown entries, nested directories, symlinks and
hardlinks. Regular-file opening uses Unix no-follow/nonblocking checks. The
source is verified again after copying/dumping; the copied authority is verified
before publication and after restore.

Companion contents remain separate from canonical journal replay and checkpoint
encoding. `raw_files` counts journal artifacts; `archive_files` counts all copied
files. Reports additionally expose `companion_directory_included`,
`companion_files` (latest count), `companion_bytes` (combined bytes), and
`market_history_files`. Restore reports receipt preservation. No SQL migration,
grant, service activation, credential copy or source ACL change is introduced.
Commander restores remain quarantined pending explicit physical rebind.

Without a companion directory, existing manifest formats remain unchanged.
Formats1–4 refuse companion entries/metadata; older binaries refuse format5.
Format5 can retain the optional [source CONNECT audit](BACKUP-SERVICE-CONNECT.md)
without granting those source services access at the target.

## Verification and limits

The owned PostgreSQL backup fixtures verify exact-byte roundtrip of latest
Status/Market and two historical market observations, empty/absent directories,
u64 values, Unicode/CRLF, original clocks, bounded capacity, malformed input,
links and manifest downgrade/tamper refusal. A fake material event inside Status
does not change the canonical projection. Existing broad/lifecycle/rebind and
format4 Commander regressions pass.

The actual HTTP/collector recovery proof passes 1,033 generated journal records,
two latest files and two immutable market observations through backup, closed
restore, explicit rebind and one journal delta applied once. Exact companion
payload/receipt bytes survive. Fixtures use `--no-config` to exclude ambient
operator TOML. All eleven SQL process cases and scoped strict Clippy pass.
Private logs are under `.eddington/results/companion-backup-` with suffixes
`actual-http-recovery-2026-10-31.log`, `legacy-regression-2026-10-31.log` and
`sql-process-regression-2026-10-31.log`.

The format5 copied-history follow-up also passes all 36 files / 33,369 records /
20,103,953 source bytes through the actual collector and SQL API crash/restart.
All 131 raw artifacts, the 709,620-byte checkpoint, two latest files and two
immutable market observations survive exact-byte restore/rebind. Ten target
roles stay closed, three source-only CONNECT exclusions leave source ACLs
unchanged, no service activates, and one generated delta applies exactly once.
Elapsed time was 330.709 seconds under concurrent work, not a benchmark.
Private evidence: `.eddington/results/companion-backup-full-collector-recovery-2026-10-31.json`
and matching `.log`. Offline architecture boundary checks pass in
`companion-backup-closeout-boundaries-2026-10-31.log`.

Million-record, Windows, power-loss and physical disk-exhaustion acceptance
remain open. This retains observed market history; it cannot recover game
updates missed before capture or overwritten previously.

## Remaining acceptance handoff

- Collector loss/handover needs an explicit operator contract for missing bytes,
  retained spool/checkpoints and old/new stream ownership. Preserve exact retry
  identities, audience separation and durable evidence of unresolved loss;
  prove restart, stale-writer refusal and no duplicate application before use.
  Current source-absence diagnostics do not resolve loss. See
  [collector recovery](COLLECTOR-RECOVERY.md).
- Native Windows acceptance requires a Windows x64 host and the build tools in
  [release preparation](WINDOWS-COLLECTOR-BUILD.md), then native ACL/reparse-point,
  crash/outage/power-loss and gameplay-resource checks. macOS tests do not meet
  that requirement.
- Representative resource acceptance needs declared workloads/budgets and
  measured RSS/CPU, WAL/temp and backup headroom, including failure/recovery.
  Existing [combined workload](COMBINED-WORKLOAD.md) proofs establish bounded
  controlled faults, not production throughput or storage sizing.
