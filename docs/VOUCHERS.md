# Bounty vouchers and combat bonds

`GET /v1/commander/vouchers` and the MCP tool `get_vouchers` answer three
questions from the commander's own journal: which bounty vouchers and combat
bonds are not redeemed, what each faction owes for them, and what deaths may
have cost. The private reader credential authorizes both, as for other
commander reads.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Where the facts come from

| Event | Effect |
| --- | --- |
| `Bounty` | Adds a bounty voucher for each faction in `Rewards`. For a skimmer, `Faction` and `Reward` stand beside the event instead. |
| `FactionKillBond`, `CapShipBond` | Adds a combat bond for `AwardingFaction`. |
| `RedeemVoucher` | Removes what it names of `Type` `bounty` or `CombatBond`, by faction. Other types change nothing. |
| `Died` | Takes all vouchers off the list; see [deaths](#deaths). |
| `ClearSavedGame`, `NewCommander` | Clears the index. Nothing is held after it. |
| `Commander`, `LoadGame` | Clears the index when they name another commander, whose vouchers are unknown. |

No event lists the vouchers held. Each amount is what was awarded minus what was
redeemed, so a missed record stays in the answer until something settles it.

- Bounties and bonds are never added together, also for the same faction.
- A redemption can be for a part. The rest stays.
- The journal doesn't say which stations redeem a faction's vouchers.
- `TotalReward` must equal the sum of `Rewards`. When it doesn't, the factions
  are listed with unknown amounts.

### A broker's cut

The [journal manual](https://elite-journal.readthedocs.io/en/latest/Station%20Services.html)
calls `Amount` in `RedeemVoucher` the net amount after any broker fee. The rows
subtract what the vouchers were worth: with `BrokerPercentage` 25, a payment of
750 redeems 1,000.

The manual doesn't say whether the amounts in `Factions` are before or after the
fee, so their sum decides. When it equals `Amount`, they are after it. When
`Amount` is that sum minus the fee, they are before it. When it is neither, the
amounts by faction are unknown.

A broker pays whole credits. After a redemption in part, the rest can be off by
a few credits, and `credits_are_estimated` is true. A rest within that rounding
counts as redeemed.

Brokers can leave the faction blank. Such a redemption is not matched with a row.
`redeemed_without_faction` counts these and adds what they were worth; the rows
still include it.

## Deaths

The journal doesn't say what a death cost. Eddington follows player reports, which
are not an official rule. `Resurrect` corrects where the commander was, as for
[unsold data](UNSOLD-DATA.md#deaths).

| Where | Bounties | Combat bonds |
| --- | --- | --- |
| In the ship | Lost | Possibly lost: players report that bonds can survive |
| On foot, in an SRV, or unclear | Possibly lost | Possibly lost |

Either way, the vouchers move from `view=held` to `view=lost`.

- `loss_is_certain` is true only for bounties when the ship was lost, and nothing
  suggests that they were redeemed before. An unreadable line or a redemption
  without a faction does.
- After a possible loss, the total of that type is `null` while nothing is
  listed, because the vouchers may still be held.
- `redeemed_later` on a lost row is the first later redemption for the same
  faction that paid for more than was held. Those vouchers may not have been lost.
  A bonus can also explain it, so the row and its amount stay.
- `last_death` gives the latest death, the place and the rule applied, also when
  no voucher was known to be held.

## What is unknown

`credits` is `null` when a part is unknown, never zero. `known_credits` is the part
that is known. A total of zero means that the journal says that nothing is held.

`may_be_outdated` and `reasons` are given for each type:

| Reason | Meaning |
| --- | --- |
| `start_unknown` | Vouchers from before the first record are unknown. |
| `transport_gap` | Journal records are missing in transport. |
| `events_not_yet_processed` | Some received journal records still await processing. |
| `unreadable_line` | A journal line could not be read. It may have been any event. |
| `malformed_event` | A voucher event had a part that was unusable or contradicted the rest. The usable parts count. |
| `limit_reached` | An award did not fit the index. |
| `redeemed_without_faction` | A redemption named no faction. |
| `redeemed_more_than_known` | A redemption paid for more than was held. An award is missing, or the game added a bonus. |
| `uncertain_death` | A death took vouchers off the list and may not have cost them. |

`settled_by` is the event that ended all earlier reasons except the two about
records that wait:

- The loss of the ship settles bounties. It doesn't settle combat bonds.
- `ClearSavedGame` and `NewCommander` settle both.

A redemption settles nothing, because it doesn't say what is left.

## Request and response

```text
GET /v1/commander/vouchers
GET /v1/commander/vouchers?view=lost&limit=5
```

| View | Rows |
| --- | --- |
| `held` (default) | Vouchers not redeemed, one row for each type and faction: bounties first, then the largest known amount |
| `lost` | Vouchers taken off the list at deaths, the latest death first |

A page has up to 50 rows and 20 by default. Follow `page.next_offset` until it
is `null`. `bounties` and `combat_bonds` have the totals of all held rows,
whatever the page shows. Sequences are decimal strings. `faction` is the game's
own name or symbol, and `faction_name` its text for display when it wrote one.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`vouchers_may_be_outdated` for either type, and `omitted`. The index keeps up to
1,024 held rows, and the latest 32 deaths that took vouchers with up to 2,048
rows together. `omitted` counts since the last commander reset what did not fit,
unreadable lines and malformed events.

The read returns HTTP 503 while it is behind the processed records.
