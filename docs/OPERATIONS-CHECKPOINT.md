# Local acceptance and release preparation

31 October 2026. This checkpoint distinguishes local verification from live
deployment. Private evidence remains under ignored `.eddington/results/`.

## Verified results

- Fast lane: dependency boundaries, strict workspace/all-target Clippy and
  ordinary workspace tests passed (223 passed, 199 ignored).
- Process lane: all 30 selected tests passed.
- PostgreSQL lane: all 74 selected test invocations passed using disposable
  clusters. These lane counts overlap some ordinary tests.
- Real history: 36 files, 20,103,953 bytes, 33,369 complete records, zero malformed
  records and no partial tail. All replay checks below passed in 218.741 seconds
  while other acceptance work ran; this is not a controlled throughput benchmark.
- The replay command also passed the synthetic six-record fixture and an
  additional CRLF/malformed-record/incomplete-tail scenario.

The reducer reported **28,647 unsupported events** across this history and
`UNSUPPORTED_JOURNAL_EVENTS`. Raw, Manufactured and Encoded inventory completeness
all ended false. This is the existing conservative contract: unsupported events
can affect inventory, so stored counts must not be advertised as complete or
authoritative. Lossless transport acceptance does not establish full event
interpretation. Classifying harmless event kinds and supporting additional
inventory-affecting events is a concrete next implementation task, with real
history now available to characterize it. No parser policy changed in this work.

Follow-up: [parser 3 event coverage](JOURNAL-EVENT-SUPPORT.md) adds explicit
material consumption/rewards and recognizes additional inventory-neutral events.
The historical result above describes parser 1; use the follow-up for current
opt-in replay behavior. The same 33,369 records now replay under parser 3 with
zero unsupported records, no warnings and all three material categories complete.

Private replay evidence: `.eddington/results/journal-history-2026-10-31-run3/report.json`.
Verification logs: `.eddington/results/verification-{fast,process,postgres}-2026-10-31.log`.

## Repeatable real-history replay

`scripts/replay-journals.py` runs the actual collector and ingestion API against
an explicitly selected local journal directory. It creates independent temporary
credentials, collector state and a filesystem archive in a **new** private run
directory. The API binds an ephemeral loopback port; existing services, archives,
SQL databases, speech clients and credentials are not used.

```sh
cargo build --offline -p edd-ingest-api -p edd-collector --bins
# Supply the debug directory reported by cargo metadata's target_directory.
python3 scripts/replay-journals.py \
  --journal-dir .eddington/journals --bin-dir /absolute/cargo/target/debug \
  --run-dir .eddington/results/new-history-run
```

The command checks every complete source line's exact archived bytes, source
offset, order and event digest; contiguous receipt/processing watermarks; final
confirmed location; context/inventory recovery after API restart; no acknowledged
history reupload after collector restart; and unchanged source files. Partial
final lines remain uncaptured and are reported. Context/inventory comparisons
exclude presentation ages that change with the clock. A two-MiB spool exercises
bounded capture/delivery over a larger history. Processes have finite deadlines
and are stopped when the command exits. Failed runs retain private diagnostics;
existing run directories are refused. This is macOS legacy-authority acceptance,
not Windows durability or full SQL-mode history acceptance.

## Release and deployment prerequisites

The native Windows packaging entry point is
[`package-windows-collector.ps1`](../scripts/package-windows-collector.ps1).
See [the Windows build guide](WINDOWS-COLLECTOR-BUILD.md). The Mac has no Windows
Rust target/linker, and no Windows remote execution endpoint has been supplied.
The source bundle is preparation, not an executable release. The packaging
script still requires execution and validation on Windows.

Deployment remains pending a built Windows package, a certificate/hostname
trusted by the collector, and independent reader credentials/client configuration.
Do not replace an active collector's state directory or treat the copied journal
history as enrollment in the live collector stream. No migration, live restart,
credential rotation, trust installation or automatic cache/eviction activation
was performed for this checkpoint.

## Public coverage

The SELECT-only `check_sample` example passed against the existing `edda-dev`
catalog generation 9, returning two Polonium candidates for the saved center.
This remains partial public coverage. A new bounded development acquisition
requested at most eight systems within 20 ly of HIP 76875. EDSM's
`/api-v1/sphere-systems` returned HTTP 503; no regional artifact was published
or loaded. The attempt explicitly used development resource mode and makes no
measured-resource admission claim. Do not infer regional completeness from the
retained two-system catalog or private journal locations.
