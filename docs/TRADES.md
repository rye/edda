# Trades and the cost of cargo

`GET /v1/commander/trades` and the MCP tool `get_trades` answer from the
commander's own journal: what each trade earned, what all trades in a time range
earned, and what the cargo aboard cost. The private reader credential authorizes
both, as for other commander reads.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Profit of a sale

`MarketSell` states what the units cost on average, in `AvgPricePaid`. So a profit
needs no purchase in the journal: it is `TotalSale` minus `Count` times
`AvgPricePaid`, and negative for a loss. `AvgPricePaid` is a whole number, so the
profit can be off by up to a credit for each unit.

- `stolen`, `illegal` and `black_market` repeat what the game says of a sale.
- When `AvgPricePaid` is 0, all of the sale counts as profit, and
  `without_price_paid` is true. The game doesn't say why there is no price. Totals
  have such sales in `sales_without_price_paid` and `credits_without_price_paid`.
- `station_name` and `star_system` are known when the arrival at the market was
  captured. `market_id` is always the one of the event.
- Limpets, fuel, repairs, outfitting, mission rewards, fines and the running costs
  of a carrier are not trades. There are no credits per hour.

## Cost of the cargo aboard

No event states this. It is the sum of `TotalCost` of the purchases since the hold
was last empty. Units leave at the average price of their commodity, so a sale of
a part leaves that part of the cost.

| Event | Effect |
| --- | --- |
| `MarketBuy` | Adds units at their price. |
| `MarketSell` | Removes units, from the stolen ones when `StolenGoods` is set. |
| `MiningRefined`, `CollectCargo`, `PowerplayCollect` | Adds units without a price. |
| `CargoTransfer` | Adds units without a price from a carrier or SRV, also when the commander had bought them, and removes the ones that go there. |
| `CargoDepot`, `MissionCompleted` | Adds mission cargo and rewards without a price, and removes what was handed in, once. |
| `MissionAccepted` | A delivery may put its cargo aboard. The event doesn't say so, so its units are unknown. |
| `EjectCargo`, `ColonisationContribution`, `EngineerContribution`, `TechnologyBroker`, `SearchAndRescue`, `PowerplayDeliver` | Removes units with their cost. This is no sale. |
| `CarrierDepositFuel` | Leaves the units of tritium unknown. It can come from the carrier's own hold. |
| `Cargo` | States the whole hold at a game start, and later only the number of units. |
| `Died`, `Resurrect` | See [deaths](#deaths). |
| `ClearSavedGame`, `NewCommander` | Clears the index. The hold is empty after it. |
| `Commander`, `LoadGame` | Clears the index when they name another commander, whose cargo is unknown. |

`Docked`, `Location` and `CarrierJump` give the market's place. The events of
[unsold data](UNSOLD-DATA.md#deaths) say where the commander is. The fields are
those of the [journal manual](https://elite-journal.readthedocs.io/en/latest/Trade.html).

- Legal, stolen and mission cargo of one commodity are separate rows (`stack`).
  When an event doesn't say which one it took from and several are aboard, the units
  and cost of each become unknown.
- `cost` is `null` when some units came without a price. `unpriced` says how:
  `mined`, `collected`, `mission`, `transferred`, `powerplay` or `unknown`.
  `known_cost` is the part that was paid for. After some units of such a row leave,
  that is unknown too, until the rest is gone.
- Limpets are not listed. `latest_count` is the game's count and includes them.
- `cost_is_estimated` means that the average doesn't come out even.

### Deaths

The journal doesn't say what a death cost. Eddington follows player reports, which
are not an official rule:

| Where | Cargo |
| --- | --- |
| In the ship | Lost. The hold is empty after it. |
| On foot, in an SRV, or unclear | Still listed, with the reason `uncertain_death` |

`Resurrect` corrects this as for [unsold data](UNSOLD-DATA.md#deaths). `last_death`
gives the latest death with its `rule`, and the units and cost aboard just before.
A loss is not part of the profit of any time range.

## What is unknown

`trades` and `cargo` each have `may_be_outdated` and `reasons`. In `trades`, they
are about the requested time range only: a sale is missing or a part of it could not
be used.

| Reason | Meaning | In `trades` | Settled for `cargo` by |
| --- | --- | --- | --- |
| `start_unknown` | What was before the first record is unknown. | Until the first record | Full list |
| `transport_gap` | Journal records are missing in transport. | Until they arrive | The records |
| `events_not_yet_processed` | Some received journal records still await processing. | Until they are processed | The records |
| `unreadable_line` | A journal line could not be read. It may have been any event. | Around the time of the line | Full list |
| `malformed_event` | An event had an unusable part. | At its time | Full list |
| `limit_reached` | Something did not fit the index. | Up to the oldest trade kept | Full list |
| `more_than_known` | More left the hold than was known to be in it. A purchase may be missing. | | Full list |
| `price_disagrees` | A sale stated an average price that the known purchases don't give. One may be missing. | | Full list |
| `fewer_aboard` | The game counted fewer units than are listed. | | Full list |
| `uncertain_death` | A death may have cost the cargo. | | Full list |

A full list is the `Cargo` of a game start or one that counts no units. The loss of
the ship and a reset settle everything too. A list says what is aboard, not at which
price: after a reason that can hide a purchase, the listed cargo has an unknown cost.
After `fewer_aboard` or `uncertain_death`, a commodity keeps its cost when its units
agree. An empty hold leaves nothing unknown.

`units` and `cost` of `cargo`, and `cost` of each row, are `null` while there is any
reason. Unknown amounts are `null`, never zero. A total of `trades` is `null` when a
part of it is unknown, and when the range has no trade but one can be missing.
`known_profit` is the part of the profit that is known.
When `trades.may_be_outdated` is true, report any totals as partial and include
`reasons`. Missing sales could raise or lower profit.

## Request and response

```text
GET /v1/commander/trades
GET /v1/commander/trades?from=2026-01-01T00:00:00Z&to=2026-01-02T00:00:00Z
GET /v1/commander/trades?view=cargo
```

| View | Rows |
| --- | --- |
| `trades` (default) | Purchases and sales in the time range, the latest first |
| `cargo` | What is aboard now, the largest known cost first |

`from` is inclusive and `to` exclusive. Both are optional RFC 3339 times and are
compared with the game's time of the event. They choose the rows and totals of
`trades`. The cargo is always what is aboard now.

A page has up to 50 rows and 20 by default. Follow `page.next_offset` until it is
`null`. `trades` and `cargo` have the totals of all rows, whatever the page shows.
Sequences and market IDs are decimal strings.

`coverage` has `processed_through`, `received_through`, `transport_gap` and
`omitted`. The index keeps the latest 10,000 trades and up to 1,024 rows of cargo.
`omitted` counts since the last commander reset the older trades, malformed events
and unreadable lines.

The read returns HTTP 503 while it is behind the processed records.
