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
| `Died` | Moves everything held to the lost lists, with the time of the death. |

- `Scan` events from a navigation beacon (`NavBeaconDetail`) are left out. That
  data can't be sold.
- A body scanned again after its system was sold or lost is held as new data.
- The journal doesn't say whether a death cost any data, so every `Died` counts
  as a full loss.
- Data sold or collected while no journal was captured is unknown.

### Names that fit several systems

An exploration sale names systems without their addresses. Edda matches a name
with the addresses seen in `Location`, `FSDJump`, `CarrierJump` and `Scan`. When
a name belongs to more than one address, the sale clears none of them. The sale
row reports `ambiguous`, and each candidate that is still held is marked
`possibly_sold`.

A biological sale doesn't name the body. Edda clears the oldest match and marks
the same species on other bodies `body_ambiguous`.

## Estimates

Bodies use the formula in
[`body_value.rs`](../edda-exploration-scoring/src/body_value.rs) with the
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
- Body estimates leave out credit for the discovery scan of a system and bonuses
  for scanning or mapping all of it. They usually run below the real payout.

Each sale compares its estimate, made before the sale, with the reported
`BaseValue + Bonus` in `reported_minus_estimated`. `total_earnings` is reported
on its own because it can be smaller than that sum.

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

`coverage` has `processed_through`, `received_through`, `transport_gap` and
`truncated`. The index keeps up to 100,000 bodies and 10,000 samples held, 256
sales with 64 systems each, and 64 deaths. `omitted` counts what a bound left
out, and events that were too malformed to use in `invalid_events`. The read
returns HTTP 503 while the index is behind the processed records.
