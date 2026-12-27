# Reading galaxy sources

[edd-galaxy-model](../../edd-galaxy-model) reads Spansh records and EDDN
messages into one report about a system. The report uses the names, codes and
units of the [typed schema](GALAXY-STORAGE.md#the-typed-schema), so that writers
and readers never deal with a source's own spelling.

`eddington galaxy-survey` reads a whole source without storing anything. It reports
what it found, what it rejected, and each field or value that the model does not
know:

```sh
pigz -dc galaxy.json.gz | eddington galaxy-survey spansh
pigz -dc messages.jsonl.gz | eddington galaxy-survey eddn
```

Run it on a new dump or a day of messages after a game update. To name a new
value, add it at the end of its list in `vocabulary/lists.rs` or `data/`. Codes
are stored, so never change or reuse one.

## What was checked

| | A complete Spansh dump | A day of EDDN |
| --- | ---: | ---: |
| Records | 203,339,502 systems | 1,054,000 messages |
| Rejected | 0 | 797 |
| Bodies, with the ancestors that records imply | 686,074,551 | |
| Stations | 864,950 | |
| Market items | 104,549,855 | 5,828,009 |
| Unfamiliar fields | `thargoidWar`, once | `ThargoidWar`, with no war in it |
| Unfamiliar values | 0 | 3 kinds of signal, 14 times |

At the time of this survey, all but one of the rejections were signal lists
with the name or position of another system. These now count as identity
conflicts. The other message had a malformed market ID.

For the systems in those messages, both sources were then compared. The names,
parents, classes, rings and atmospheres of bodies are always equal. Measures are
equal except where Spansh has an older scan, which can be rounded or say that a
planet with an atmosphere is not landable. The distance from the arrival star
and the mean anomaly change with time.

## What the sources leave unsaid

| Source | What it writes | What the model stores |
| --- | --- | --- |
| Spansh | `atmosphereType` is `null`, and there are no gases | No atmosphere. EDDN agreed for all 35,015 planets compared. |
| Spansh | `atmosphereType` is `null`, and there are gases | Unknown. There is an atmosphere that Spansh does not name. |
| Spansh | No `volcanismType` on a complete scan of a planet | No volcanism. EDDN agreed for all 24,991 planets compared. |
| Spansh | No `terraformingState` | Unknown. Some of these planets are terraformable. |
| Spansh | `rotationalPeriodTidallyLocked` is `false` on a star | Unknown. The game does not say it of stars. |
| Spansh | A `meanAnomaly` from another time than the scan | Where the body was at the time of the scan. [Without a period](GALAXY-ORBITS.md#the-time-of-a-mean-anomaly) it is unknown. |
| Spansh | Names of barycenters | Nothing. Spansh makes them up. |
| Spansh | A time before the game existed, or in the future | Unknown. The computer that reported it had a wrong clock. Messages with such a time are rejected. |
| EDDN | A jump without factions, conflicts or a power | There are none. A jump always lists them. |
| EDDN | `FSSBodySignals` without organisms | The counts only. It does not say which organisms there are. |

## Which system a message is about

A [system address](GALAXY-STORAGE.md#names-follow-from-addresses) says in which
cube of space the system is, and which generated name it has. If the position
or generated name contradicts the address, nothing in the message is merged.
For `FSSSignalDiscovered`, `FSSBodySignals` and `SAASignalsFound`, the worker
records `identity_conflict`. Replaying the same location cannot resolve the
contradiction. Other messages with this contradiction are rejected, as are
signal lists with missing identifiers, invalid times or malformed fields.

`FSSSignalDiscovered` contains neither a name nor a position. The program that
relays it adds them, and they can be those of the previous system. Such a report
cannot introduce or rename a system, and applies only if the stored name is the
same.

`NavRoute` lists the systems of a plotted route, and nobody has to fly it. It can
introduce a system and fill in what is unknown about it.

`commodity`, `outfitting` and `shipyard` messages give a system's name without
its address. The station's ID identifies the station; a generated name also gives
the address.

`dockinggranted`, `dockingdenied`, `fcmaterials_journal` and `fcmaterials_capi`
messages have only the market ID and the name of a station, and do not say where
it is. So they need a stored station with that market ID, and leave it where it
is. `station.placed_at` keeps the time of the place if the station was seen
later, so that a report from between the two still moves a carrier.

## Messages that come before their place

Some messages can only be merged once something else is stored:

| Message | Waits for |
| --- | --- |
| `commodity`, `outfitting` and `shipyard` | The system with that name. If several systems have the name, the station tells which one it is. |
| `fsssignaldiscovered` | The system with that address. If the stored name is another one, the message is dropped. |
| `dockinggranted`, `dockingdenied`, `fcmaterials_journal` and `fcmaterials_capi` | The station with that market ID |

Until then they are in `galaxy.held_message`, with the reason. The table has the
message itself, but not who sent it, and a repeated message is there once. The
merge that stores the place marks the messages that wait for it in the same
transaction, whether the place came from another message or from a dump. The next
turn of any writer then merges and deletes them. This costs a few lookups in small
indexes per merge: 2.5 ms each for 5,000 systems and 100,000 held messages.

A message is deleted after 7 days, so that a weekly dump can still bring its
place, and the oldest ones go when there are more than 100,000. The writer looks
for them every hour, and after every 1,000 messages that it holds. Its totals
count messages that were `held`, `released` and `expired`.

## When something was last seen

`SystemReport::seen_at` is the only rule for the last-seen time of a system. Dumps
and messages of every kind go through it.

| The report | Station last seen | System last seen |
| --- | --- | --- |
| Is from somebody in the system | If the report is about one | Yes |
| Has only the ID of a station that stays where it is | Yes | Yes |
| Has only the ID of a carrier, a megaship, or a station of an unknown type | Yes | No, it can be elsewhere by now |
| Is a plotted route | | No |

A system that is known only from routes has no last-seen time. The catalog doesn't store
when it first got a system either, so a missing last-seen time never shows that a system
was missing earlier. For a commander's own routes, a
[private check after capture](../COMPANION-FILES.md#what-the-catalog-lacked-before-a-plot)
can establish earlier membership or absence when the evidence allows it.

## What carriers trade on foot

Both forms give the same two lists: what the carrier sells, and what it buys. A
newer list replaces the older one of its side. A side that the message leaves out
stays as it was, and an empty side means that there is nothing. An order with
nothing left is not stored, because nobody can use it and the journal does not
say on which side it was. A message with an impossible offer is rejected: a
negative price or quantity, no name, or the same material twice.

## What is left out on purpose

| Source | Left out | Why |
| --- | --- | --- |
| EDDN | Belt clusters, and scans of rings as bodies | Positions within a belt. The belt or ring is on its body. |
| EDDN | Signal sources of type `USS` | They exist for minutes. |
| EDDN | Stations in lists of signals | Docking reports say more. Carriers are kept, as the place where they were last seen. |
| EDDN | `NumBodies` of `NavBeaconScan` | It counts belt clusters, so it is not the number of bodies. |
| EDDN | `ApproachSettlement` without a market ID | Surface sites that are not stations. |
| EDDN | Surface position, traits, nearest destination and voucher of `CodexEntry` | They are about one visit, and no search uses them. |
| EDDN | Carriers in lists of signals that are not stored | Without a market ID there is no station to move. |
| EDDN | The pad of `DockingGranted`, and the reason of `DockingDenied` | They are about the ship. A number does not say how large the pad is, and a denied ship does not say which pads there are. |
| EDDN | `ScanOrganic` with the type `Analyse` | It repeats what two samples said, and can be done elsewhere. |
| EDDN | Average prices, brackets and flags of commodities | They follow from the commodity, the supply and the demand. |
| EDDN | Prices of modules | One price per module and station would be as large as the markets, and no search uses it. |
| EDDN | The total size of a carrier's order for materials | What is left of the order is stored. |
| EDDN | Who caused a conflict zone, and its threat level | The kind of the zone says its strength. |
| EDDN | Messages of the Legacy galaxy, and test messages | Another galaxy. |

A field that is in neither this list nor the model is kept as an unmapped fact.
Messages of a schema that the model does not know are counted as `unknown`.
