# Unsold exploration and exobiology data

`GET /v1/commander/unsold-data` and the MCP tool `get_unsold_data` answer three
questions from the commander's own journal: what is held and not sold, what is
it worth, and what did each sale or death do to it. The private reader
credential authorizes both, as for other commander reads.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## What counts as held

| Event | Effect |
| --- | --- |
| `Scan` | Holds the body. A rescan updates it and never counts twice. |
| `SAAScanComplete` | Marks the body as mapped, with the efficiency bonus when the probes met the target. Ring maps are ignored, because they have no cartographic value. |
| `ScanOrganic` | Holds the species on that body once `ScanType` is `Analyse`. `Log` and `Sample` are unfinished and can't be sold. |
| `SellExplorationData`, `MultiSellExplorationData` | Clears the systems that the sale lists, and nothing else. |
| `SellOrganicData` | Clears one held sample for each species listed. |
| `FSSDiscoveryScan` | Adds credit for the other bodies in a system that has a held body. Repeating it changes nothing. |
| `Died` | Depends on where the commander died; see [deaths](#deaths). |
| `ClearSavedGame`, `NewCommander` | Clears the index. This counts as neither a sale nor a loss. |

- `Scan` events from a navigation beacon (`NavBeaconDetail`) are left out. That
  data can't be sold.
- A body scanned again after its system was sold or lost is held as new data.
- A system with a discovery scan and no held body is not listed and adds no
  value, because sales list systems by their scanned bodies and the game also
  writes the event in systems that were sold before.
  `discovery_scan_only_systems` counts these systems.
- Data sold or collected while no journal was captured is unknown.

### Names that fit several systems

An exploration sale names systems without their addresses. Eddington matches a name
with the addresses seen in `Location`, `FSDJump`, `CarrierJump` and `Scan`. When
a name belongs to more than one address, the sale clears none of them. The sale
row reports `ambiguous`, and each candidate that is still held is marked
`possibly_sold`.

A biological sale doesn't name the body. Eddington clears the oldest match and marks
the same species on other bodies `body_ambiguous`.

### Deaths

The journal doesn't say what a death cost. Eddington follows player reports, which
are not an official rule:

| Where | Exobiology | Exploration |
| --- | --- | --- |
| In the ship | Lost | Lost |
| On foot, in an SRV, or unclear | Lost | Still held, and each system is marked `possibly_lost` with the death's record |

The place comes from `Location`, `FSDJump`, `CarrierJump`, `Embark`,
`Disembark`, `LaunchSRV`, `DockSRV`, `SRVDestroyed`, `Liftoff` and `JoinACrew`.
Aboard a taxi or another commander's ship, or after the SRV was destroyed, it is
unclear. `Resurrect` then corrects it: `rebuy` and `free` mean that
the ship was lost when the place was unclear, and any other option means that
it was not lost. A death on foot or in an SRV keeps its rule either way.

`unsold.last_death` gives the latest death, the place and the rule applied.
A `possibly_lost` mark covers the whole system, also bodies scanned after the
death. It stays until the system is sold or the ship is lost; selling another
marked system doesn't remove it. `uncertain_credits` is the part of the estimate
in systems marked `possibly_lost` or `possibly_sold`.

## Estimates

Bodies use the formula in
[`body_value.rs`](../edd-exploration-scoring/src/body_value.rs) with the
commander's own `WasDiscovered` and `WasMapped` flags. A species uses the base
value from the commander's latest earlier sale of it.

- An item that can't be valued is counted under its reason in
  `unvalued_bodies` or `unvalued_organisms`. An estimate is `null` when nothing
  could be valued. It is never zero for that reason.
- Belts and rings have no formula. A species that the commander has never sold
  has no value.
- `possible_first_logged_bonus` is separate from the estimate. It is four times
  the base value of each sample with `WasLogged: false`. The game decides it at
  the sale.
- `discovery_scan_credits` is the part of the estimate that a discovery scan
  adds: a third of the scan value, without first bonuses, of every body except
  the arrival star. A planet adds at least 500. This is
  [community research](https://forums.frontier.co.uk/threads/exploration-value-formulae.232000/),
  not an official rule. Belts and rings don't count.
- `minimum_credit_bodies` counts the bodies without a usable scan. Each adds
  only 500, although it can pay far more.
- A new discovery scan in a system that was sold before adds the credit again
  once a body is held. Whether the game also pays it again is not known.

**The total is usually lower than the real payout**, mostly because unscanned
bodies are credited only the minimum. It also leaves out bonuses that the first
discoverer gets for scanning or mapping a whole system.

Each sale compares its estimate, made before the sale, with the reported
`BaseValue + Bonus` in `reported_minus_estimated`. `total_earnings` is reported
on its own because it can be smaller than that sum.

## Realized credits per hour

A request with both `earnings_from` and `earnings_to` adds `realized_earnings`
to the response. Without them the response is unchanged. Each bound is an RFC
3339 game time, such as `2026-12-01T10:00:00Z`. The window includes its start
and excludes its end, and it must be at least one second long. A single bound,
another time format or a shorter window returns HTTP 400. Encode a positive
zone offset as `%2B01:00` in a URL. A commander reset clears all earlier sales.

```text
GET /v1/commander/unsold-data?earnings_from=2026-12-01T10:00:00Z&earnings_to=2026-12-01T12:00:00Z
```

Every retained sale whose game time is in the window counts, whatever `view`,
`offset` and `limit` say. Only what the game reported paying counts:

| Sale | Credits |
| --- | --- |
| `SellExplorationData`, `MultiSellExplorationData` | `TotalEarnings` |
| `SellOrganicData` | `Value + Bonus` of every species listed |

No estimate or reference price is used. A sale without that amount is counted
in `unknown_amount_sales`, as is a single organic sale whose species amounts
overflow when added. If every amount in a group is unknown, its credits are
null. A window containing no sales has zero recorded credits.

`credits_per_hour` divides `credits` by the full window length in hours and
rounds down. Only the displayed `window.elapsed_milliseconds` truncates to whole
milliseconds. The window includes idle time as well as time before the first
sale and after the last. `first_sale_at` and
`last_sale_at` show where the sales fall. `window.ends_after_read_time` is true
when the window reaches past the time of the read. Times in the response are
UTC.

An overflowing sum is null and sets `credits_overflowed`. A rate that exceeds
64 bits is null and sets `rate_overflowed` without losing the known sum.

`coverage.sales_may_be_missing` is true when a sale in the window may not be
counted; `coverage.reasons` lists why:

| Reason | Meaning |
| --- | --- |
| `transport_gap` | Journal records are missing in transport. |
| `events_not_yet_processed` | Some received journal records still await processing. |
| `sale_retention_limit` | Sales were dropped at the 256-sale limit. The window starts at or before `coverage.latest_omitted_sale_at`, or at least one omitted sale had no valid time. |
| `sales_without_a_valid_time` | `coverage.sales_without_a_valid_time` retained sales have no valid game time and can't be placed. |
| `malformed_sales` | A sale was too malformed to use. |
| `unreadable_journal_lines` | A journal line could not be read and may have been a sale. |

The last two cover the whole journal, because such a record has no usable
time. `coverage.latest_omitted_sale_at` is null both when no sales were dropped
and when a dropped sale has no valid time. In the latter case,
`sale_retention_limit` appears in every window.
`credits_are_lower_bound` is true when a sale may be missing or an
amount is unknown. Sales made while no journal was captured are unknown.

## Request and response

```text
GET /v1/commander/unsold-data
GET /v1/commander/unsold-data?view=sales
GET /v1/commander/unsold-data?view=lost_systems&offset=20&limit=20
```

| View | Rows |
| --- | --- |
| `systems` (default), `organisms` | Held data, oldest first |
| `sales` | Past sales, newest first; at most 10 rows a page |
| `losses` | Deaths, newest first, with what each one cost |
| `lost_systems`, `lost_organisms` | Lost data, latest death first |

Other views allow 50 rows and default to 20. Follow `page.next_offset` until it
is `null`. Every response carries the totals in `unsold`, including the oldest
held record. System addresses, body IDs and sequences are decimal strings.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`truncated` and `omitted`. The index keeps up to 100,000 bodies and 10,000
samples held, 100,000 discovery scans without a held body, 200,000 system names,
256 sales with 64 systems each, and 64 deaths. `omitted` counts
what a bound left out, journal lines that could not be read
(`unreadable_lines`), and events too malformed to use (`invalid_events`,
`invalid_sales`). `truncated` is true when any of them is not zero. These counts
cover the whole journal and only a new commander resets them.

`holdings_may_be_overstated` is true when a sale or death may be missing: after
an unreadable line, a malformed sale, a name that did not fit, or during a
transport gap. A certain loss of the ship ends the first three, because nothing
held is left. It is also true while a held system is marked `possibly_lost` or
`possibly_sold`. A malformed sale clears nothing.

The read returns HTTP 503 while the index is behind the processed records.
