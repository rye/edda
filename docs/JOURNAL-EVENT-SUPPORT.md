# Journal event coverage

Parser **3** expands the filesystem journal replay's handling of engineering
materials. Parsers 1 and 2 retain their prior semantics, including conservative
invalidation on events that those versions do not recognize.

## Added interpretation

- `EngineerCraft.Ingredients` and `Synthesis.Materials` subtract the journal's
  exact material counts. Their array format is documented in Frontier's
  [Player Journal manual](https://hosting.zaonce.net/community/journal/v10/Journal_Manual_v10.pdf).
- `MissionCompleted.MaterialsReward` adds recorded rewards. An absent reward list
  means no material reward; a present malformed list invalidates completeness.
- 131 additional exact event kinds are recognized as neutral to the ship's
  Raw, Manufactured and Encoded inventory. These include signal observations,
  music, targeting, communications, cargo/market transactions, ship/module state,
  fuel, docking, ranks, and Odyssey locker/backpack snapshots. Recognition does
  not imply separate models for those event families or tracking their contents.
  The reviewed list is in
  [`expanded_events.rs`](../edda-commander-state/src/expanded_events.rs).

Costs generally omit material categories. The reducer resolves a name only when
it belongs to exactly one category already observed in inventory. Explicit
categories must be valid. Names are case insensitive; localized names are never
used to infer identity. Unresolved or ambiguous identities, duplicate entries,
and malformed quantities invalidate completeness without partially applying the
malformed transaction. Underflow/overflow leaves the affected count unchanged
and marks its category incomplete. Deltas never establish completeness without
a snapshot. Category evidence records the transaction kind, sequence and clocks;
neutral events do not refresh inventory evidence.

Unknown event kinds still increment `unknown_events` and invalidate all three
material categories. This list is deliberately exact; future kinds are not
silently treated as harmless.

Parser 4 also recognizes 24 routine kinds as material-neutral, including
`SellExplorationData`, `SellOrganicData`, `Screenshot`, `RefuelPartial`,
`ClearImpound`, docking timeouts and cancellations, interdictions, ship and
remote-module purchases and sales, crew hiring, wing changes, carrier jump
requests and journal continuation. Their documented fields in the
[EDCD journal documentation](https://elite-journal.readthedocs.io/en/latest/)
name no engineering material. Parser 3 keeps treating them as unsupported, so
existing generations replay unchanged.

Microresource trades keep conservative handling. The
[Odyssey journal](https://elite-journal.readthedocs.io/en/latest/New%20in%20Odyssey.html#buymicroresources)
lists Encoded, Raw and Manufactured among the categories `BuyMicroResources` can
carry. `TechnologyBroker`, `EngineerContribution` and `ScientificResearch`
consume materials and also stay unsupported.

## Run it

The replay harness selects parser 4 by default. Use a new output directory:

```sh
cargo build --offline -p edda-ingest-api -p edda-collector --bins
python3 scripts/replay-journals.py \
  --journal-dir .edda/journals --bin-dir /absolute/cargo/target/debug \
  --run-dir .edda/results/new-expanded-history-run
```

Pass `--parser-version 1`, `2`, or `3` to compare historical behavior. The harness
reports the selected version, unsupported count, warnings, per-disposition counts
and category completeness, alongside transport/restart acceptance.

For a filesystem API, explicitly pass `--journal-parser-version 4`. Omitting the
flag retains parser 1. Each open rebuilds derived state from immutable raw history;
keep the flag in the launch configuration to select the same interpretation after
restart. Processing diagnostics record the actual selected version.

SQL authorities continue using their declared parser. To select parser 3, use
the explicit [SQL parser upgrade workflow](COMMANDER-PARSER-UPGRADE.md), which
installs migration35 and rebuilds an inactive generation before activation. The
filesystem flag conflicts with `--commander-sql-config`. Neither installing a new
binary nor running an isolated replay upgrades an existing authority.

## Verification

Synthetic regression tests cover costs, rewards, category evidence, neutral
classification, unknown events, malformed/unresolved/ambiguous transactions,
range failures, checkpoint round-trips, parser 1/2 compatibility, and exact replay
after restart/duplicate delivery. No private journal payloads are committed.

### Local-history acceptance — 2026-10-31

The same 36 copied journals / 33,369 complete records that previously produced
28,647 unsupported records under parser 1 passed under parser 3:

| Result | Parser 1 baseline | Parser 3 |
| --- | ---: | ---: |
| Unsupported records | 28,647 | 0 |
| Final complete categories | 0 of 3 | 3 of 3 |
| Warnings | `UNSUPPORTED_JOURNAL_EVENTS` | None |

Parser 3 applied 215 consumption events (209 engineering and six synthesis).
All ten completed missions in this history had no material reward list; reward
handling is verified with synthetic fixtures. Inventory-neutral recognition is
not a claim of full semantic models for all 154 observed event kinds.

The actual collector/API replay passed exact archived bytes/order/offsets,
contiguous receipt/processing watermarks, final location, unchanged sources,
restart context/inventory equivalence and collector restart without reupload.
Elapsed time was 213.558 seconds under concurrent verification; this is not a
controlled throughput benchmark. Completeness means the reducer has a snapshot
and no detected gaps in the interpreted history, not independent game-server
confirmation.

Private evidence: `.edda/results/journal-expanded-v3-2026-10-31/report.json` and
`disposition-summary.json`. The updated harness also passed a five-record
synthetic history including a future unknown event, which correctly invalidated
completeness. The fast verification lane passed architecture checks, strict
Clippy and **230 ordinary tests** (199 explicit acceptance tests remain ignored
in that lane). Log: `.edda/results/verification-expanded-v3-fast-2026-10-31.log`.

## Independent snapshot reconciliation

The [read-only inventory audit](JOURNAL-INVENTORY-AUDIT.md) now compares calculated
counts against later `Materials` snapshots. The copied history yielded 117
matching categories, nine discrepancies across five session-start snapshots, and
three initial categories without a prior basis for comparison. This is stronger
evidence than event recognition alone, and exposes remaining discrepancies without
rewriting checkpoints or changing parser3 semantics.
