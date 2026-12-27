# Fines and bounties the commander owes

`GET /v1/commander/crime-debts` and the MCP tool `get_crime_debts` answer from the
commander's own journal: which factions and powers want payment, how much, and for
which crimes. The private reader credential authorizes both, as for other
commander reads.

This is debt. Bounty vouchers that the commander earned are
[vouchers](VOUCHERS.md), and the two are never added or set off.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Where the facts come from

| Event | Effect |
| --- | --- |
| `CommitCrime` | Adds a fine, a bounty or both. Since game update 4.5 `Jurisdictions` lists factions and powers. Before it, one `Faction` stood beside the event. |
| `CrimeConfirm` | Moves an unconfirmed crime onto the record. New in update 4.5. |
| `CrimeBountyPayoff` | Removes the fines and bounties that it lists. New in update 4.5. |
| `PayFines`, `PayBounties` | Removes the fines or bounties of `Faction`, or of everyone with `AllFines`. |
| `Died`, `Resurrect` | Removes nothing, and marks every debt; see [deaths](#deaths). |
| `ClearSavedGame`, `NewCommander` | Clears the index. Nothing is owed after it. |
| `Commander`, `LoadGame` | Clears the index when they name another commander, whose debts are unknown. |

No event lists what is owed. Each amount is the crimes minus the payments.

The [journal manual](https://elite-journal.readthedocs.io/en/latest/) doesn't
describe update 4.5 yet. The fields of its events come from
[community schemas](https://github.com/jixxed/ed-journal-schemas/tree/1d8bf3d2b9d6e4591e59ec43afdc8ef232693c55/schemas),
the rules from Frontier's [patch notes](https://steamdb.info/patchnotes/27235210/).

- Fines and bounties are separate, also for the same faction. So are a faction and
  a power that record the same crime.
- `name` is the game's own name or symbol, and rows are matched by it. `id` is
  known only for crimes since update 4.5.
- `CrimeVictim` is a crime by somebody else and no debt.
- `PayLegacyFines` is obsolete since update 3.0. The fines it paid are never listed.

### Payments

- The manual calls `Amount` in `PayFines` and `PayBounties` the total "including
  any broker fee". With `BrokerPercentage` 25, a payment of 1,250 pays a debt of
  1,000. A debt within the broker's rounding counts as paid.
- A payment for less leaves the rest listed, with the reason `less_than_known`.
  Before update 4.5, debts
  [belonged to the ship](https://forums.frontier.co.uk/goto/post?id=6420464), so
  the rest can be another ship's. No crime names its ship.
- `AllFines` with less than everything listed doesn't say which debts are left. It
  removes none and counts in `unmatched_payments`, as does a payment that names
  nobody.
- When a part of a faction's debt is unknown, a payment that covers the known part
  is taken to cover all of it.
- A payment for more than is listed removes the debt. It shows that a crime is
  missing, so the reason `more_than_known` stays.
- `WasGlobalPayoff` isn't used. By the patch notes, paying across all
  jurisdictions covers only the crime tiers that the contact can clear. Only what
  `Jurisdictions` lists is removed.

### Unconfirmed crimes

Since update 4.5, most crimes start as unconfirmed. By the patch notes, they
become confirmed when an authority scans the ship, at a death and in some other
cases, and are dropped when the commander leaves undetected. No event says that
they were dropped.

Unconfirmed crimes have `confirmed: false` and are not in `credits`. Each total has
them under `unconfirmed`. They stay listed until a `CrimeConfirm`, a payment or a
reset. When a confirmation is for a part, the latest crimes with exactly that sum
are the ones confirmed. When none add up, the confirmed crime has `crime: null`.
A confirmation with no unconfirmed crime adds a debt, unless that much is on the
record already.

## Deaths

The game can demand payment at a death: before update 4.5 at a detention center,
and since then on a prison ship, after losing to system security or bounty
hunters. The commander can also surrender, which may show as a `Resurrect`
without a `Died`.

`Died` names a killer and `Resurrect` an `Option` and a `Cost`, but neither says
which debts were paid. So every debt from before stays listed with `death_since`,
its crimes have `may_be_paid`, and the reason is `uncertain_death`. A later payment
to that faction settles it. `last_death` gives the latest of the two events, with
`respawn_option`.

## What is unknown

Read `standing` first. The answer has one, and so do `bounties` and `fines`:

| Standing | Meaning |
| --- | --- |
| `owes` | A confirmed debt is listed, and nothing suggests that it was paid. |
| `may_owe` | Everything listed is unconfirmed, or a death or payment came after it. |
| `no_known_debt` | Nothing is listed, but something can be missing. |
| `clean` | Everything since a new commander is accounted for. |

`no_known_debt` is not a clean record. Legacy fines and debts older than the
journal are never known, so only a journal from the start of a commander can say
`clean`. No standing says whether a station grants docking.

`credits` is `null` when a part is unknown, never zero. `known_credits` is the part
that is known. `may_be_outdated` and `reasons` are given for each type:

| Reason | Meaning | Settled by |
| --- | --- | --- |
| `start_unknown` | Debts from before the first record are unknown. | A reset |
| `transport_gap` | Journal records are missing in transport. | The records |
| `events_not_yet_processed` | Some received journal records still await processing. | The records |
| `unreadable_line` | A journal line could not be read. It may have been any event. | A reset |
| `malformed_event` | A crime or payment had an unusable part. | A payment to that faction if only the amount was unusable, otherwise a reset |
| `limit_reached` | A debt did not fit the index. | A reset |
| `unmatched_payment` | A payment can't be matched with the rows, which still include it. | A reset |
| `more_than_known` | A payment or confirmation was for more than was listed. A crime is missing. | A reset |
| `less_than_known` | A payment was for less than was listed. The rest may not be owed. | A payment to that faction |
| `uncertain_death` | A death may have paid debts that are listed. | A payment to that faction |
| `unconfirmed_crime` | An unconfirmed crime may have been dropped. | Its confirmation or payment |

A reset is `ClearSavedGame` or `NewCommander`; `settled_by` names it. A payment
says nothing about crimes that were missed, so it doesn't settle those reasons.

An unpaid fine could become a bounty before update 4.5. No event says so: the fine
stays listed, and paying the bounty gives `more_than_known`.

## Request and response

```text
GET /v1/commander/crime-debts
GET /v1/commander/crime-debts?view=crimes&limit=5
```

| View | Rows |
| --- | --- |
| `debts` (default) | One row for each type, jurisdiction and `confirmed`: confirmed debts first, bounties before fines, then the largest known amount |
| `crimes` | Each crime with its `crime`, `credits` and time in `committed`, the latest first |

A page has up to 50 rows and 20 by default. Follow `page.next_offset` until it is
`null`. `bounties` and `fines` have the totals of all rows, whatever the page
shows. Sequences and IDs are decimal strings. The victim's name is left out.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`debts_may_be_outdated` for either type, and `omitted`. The index keeps up to 1,024
debts and lists the latest 50 crimes of each. Older crimes still count in `crimes`
and in the amount. `omitted` counts since the last commander reset the debts that
did not fit, unreadable lines and malformed events.

The read returns HTTP 503 while it is behind the processed records.
