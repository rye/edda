# Owned ships and modules

`GET /v1/commander/ships` and the MCP tool `get_owned_ships` answer three
questions from the commander's own journal: which ships are owned and where,
what is fitted to a ship, and which modules are stored where. The private reader
credential authorizes both, as for other commander reads.

The answer is an in-memory index. It is rebuilt at startup from the verified
processed records and needs no table, migration or particular parser version.

## Where the facts come from

Three events are full statements at their time:

| Event | States |
| --- | --- |
| `StoredShips` | Every ship except the one the commander came in |
| `Loadout` | The ship flown and its modules |
| `StoredModules` | Every module in storage |

Other events apply between them, or only mark a statement as older:

| Event | Effect |
| --- | --- |
| `ShipyardBuy`, `ShipyardNew`, `ShipyardSwap` | Changes the active ship. The old one is stored at that station or sold. |
| `ShipRedeemed` | Adds the ship. Its place is `unknown` until a list has it. |
| `ShipyardSell`, `SellShipOnRebuy` | Ends the ownership. |
| `ShipyardTransfer` | The ship is `in_transit` to that station. |
| `SetUserShipName` | Changes the name and ident. |
| `Location`, `FSDJump`, `CarrierJump`, `Docked`, `Undocked` | Moves the active ship, unless the commander is on foot, in a taxi or in another commander's ship. |
| `Embark`, `Disembark`, `LaunchSRV`, `DockSRV`, `SRVDestroyed`, `Liftoff`, `JoinACrew` | Says whether the commander was in the ship at a death. |
| `Died`, `Resurrect` | See [deaths](#deaths). |
| `ModuleBuy`, `ModuleSell`, `ModuleSwap`, `EngineerCraft` | Sets `changed_since` on the ship's loadout. |
| `ModuleStore`, `ModuleRetrieve`, `MassModuleStore` | Sets it on the loadout and the stored modules. So does a `ModuleBuy` that stores the old module. |
| `ModuleSellRemote`, `FetchRemoteModule` | Sets it on the stored modules. |
| `ClearSavedGame`, `NewCommander` | Clears the index. |

Module changes are not applied, because the game writes a full statement soon
after them. Cosmetic changes have no event, so only the next `Loadout` shows
them. `LoadGame` is not used for ships: it can name an SRV or a suit, and `Loadout`
follows it with the ship.

Every fact has a `source` with the event, its sequence and the game's time.

## Places

| `place.kind` | Meaning |
| --- | --- |
| `flown` | Where the commander last flew the ship. `market_id` is set while it is docked. |
| `stored` | In the shipyard at `market_id`. |
| `in_transit` | On the way. `market_id` and `arrival_due_at` are known when the transfer order was captured. |
| `unknown` | No event says where it is. |

- The due time is the order's time plus `TransferTime`. Only a later list turns
  `in_transit` into `stored`.
- `transfer_price` and `transfer_time_seconds` apply to a transfer to the station
  in `ships.last_listed`. Ships at that station have none.
- After a taxi ride, `StoredShips` also lists the ship flown last. It is stored
  then, and `active_ship_id` is `null` until the commander boards a ship.
  `active_ship_id` is also `null` when no event says which ship is flown.
  `ships_may_be_outdated` is true in that case.
- Carriers move. When `CarrierJump`, `Docked`, `Location` or a list names a
  market in another system, everything recorded there follows: the ship docked,
  stored ships, ships on the way and stored modules. `system_source` names that
  event, and transfer prices from the old system become `null`. A move that no
  event shows leaves the old system.
- `station_name` is the name last seen for the market. It can be `null`.

## Ships that are gone

No ship disappears silently. `former_ships` gives the reason:

| `reason` | Meaning |
| --- | --- |
| `sold` | A sale was captured. |
| `lost` | Destroyed, and the commander took the free ship. |
| `not_listed` | A later `StoredShips` doesn't have it, and no sale was captured. |
| `id_reused` | Another ship has its ID, and no sale was captured. |

The journal documentation doesn't say whether the game reuses a ship's ID. A
different type under a known ID, or a new ship with that ID, is therefore
another ship and takes over nothing. A ship that shows up again after
`not_listed` or `lost` returns to the owned ships.

### Deaths

`Died` marks the active ship `possibly_lost`. `Resurrect` with the option `free`
then ends its ownership if the commander was in the ship. After a death on foot,
in an SRV or in an unclear place, the mark stays until a list shows whether the
ship is there. The place comes from the same evidence as for
[unsold data](UNSOLD-DATA.md#deaths). Any other option, the ship's next `Loadout`
or a list that has the ship removes the mark.

## Modules

`view=modules` lists the modules from a ship's last `Loadout` with blueprint,
level, quality and experimental effect. It leaves out the modified statistics.
`StoredModules` doesn't state the experimental effect or, for a module in
transit, the place. Figures such as `max_jump_range_ly`, `cargo_capacity` and
`rebuy` are the game's own.

`loadout.may_be_outdated` is false when no change was recorded since that
`Loadout`. That is no proof that nothing changed: a module can disappear without
any journal event. Module health, hull health and ammunition are as old as the
`Loadout`, because later damage, repairs and shots are not tracked.

`ship.loadout` is `null` when no `Loadout` of that ship was captured. `ship` is
`null` when the ID is not an owned ship or no ship is active.

### Slots and names

The read adds these to what the event states:

| Field | Meaning |
| --- | --- |
| `slot_kind` | `core`, `optional`, `military`, `hardpoint`, `utility` or `other`, from the slot name. `optional` includes slots for some modules alone, such as `Cargo01`, and `hardpoint` those for mining tools, such as `LargeMiningHardpoint1`. `other` holds paint, decals and the parts every ship has. |
| `slot_size` | From the slot name: the number after `_Size`, 1 to 4 for a small to huge hardpoint, 0 for a utility mount. `null` where the name leaves it out, as for core, military and other restricted slots. |
| `module` | `name`, `category`, `class`, `rating` and `mount` (`fixed`, `gimballed`, `turreted`) from the module catalog, or `null` for a symbol it lacks. Stored modules have it too. |

- `Loadout` lists fitted modules only. An empty slot is not in the list, and
  nothing in the journal says how many slots a ship has. The dashboard adds them
  from [a table of its own](#slots-of-each-ship).
- The size in a slot name is wrong on a few ships. `Slot03_Size5` of the Type-7
  has size 6, for example. `slot_size` is what the name says.
- `module.class` is the size of the module, which can be smaller than its slot.
- Some modules have a special version with the same symbol. `module.name` is the
  ordinary name, or `null` when the catalog knows only the special one.
- Speed, shields, damage and power draw are not in the journal, so the read
  doesn't give them.

### Slots of each ship

The dashboard's page of a ship shows every slot, also the empty ones.
[`ship-layouts.ts`](../apps/edd-ui/src/next/commander/ship-layouts.ts) has the
hardpoints, utility mounts, core and optional slots of all 50 ships that the
[catalog](../edd-galaxy-model/data/ships.tsv) knows, with manufacturer, landing
pad and seats.

The journal is right where it disagrees. If a `Loadout` has a slot that the table
lacks, or a module that is too large for its slot, that group (core, optional,
hardpoints or utility mounts) shows only what the journal lists, and the page
says so. A ship without a layout shows only what is fitted.

The table is our own list of facts about the game, checked in December 2026
against these sources. No file of theirs is copied.

| Source | Read | Used for | Terms |
| --- | --- | --- | --- |
| [Update notes](https://store.steampowered.com/news/app/359320) by Frontier, on Steam | 2026-12-27 | Slots added in October 2026, core and optional slots of the Lynx Highliner and the Copperhead | – |
| [coriolis-data](https://github.com/EDCD/coriolis-data/tree/develop), branch `develop` of 2026-10-25 | 2026-12-27 | 49 ships | The data is Frontier's |
| [EDSY](https://github.com/taleden/EDSY), 2026-12-11 | 2026-12-27 | 50 ships and the slot names | CC BY-NC 4.0 |
| [Elite Dangerous Almanac](https://github.com/Elite-Dangerous-Almanac/Almanac-Core), 2026-12-25 | 2026-12-27 | 50 ships, partly from the game itself, and 27 exported loadouts and 182 builds to test the slot names with | MIT for the code and the organization of the data, which partly comes from EDSY |
| [EDDI](https://github.com/EDCD/EDDI), 2026-12-17 | 2026-12-27 | 3 captured loadouts to test the slot names with | Not copied |
| [FDevIDs](https://github.com/EDCD/FDevIDs), 2026-12-12 | 2026-12-27 | Symbols and names | None stated |

The three agree on every ship that they have, in slots, landing pad and seats.
They are not fully independent of each other: the Almanac started from the other
two. What to know about single ships:

- **Copperhead.** coriolis-data doesn't have it. Frontier's notes confirm its core
  and optional slots. The hardpoints and utility mounts rest on EDSY and the
  Almanac's observation in the game. No captured `Loadout` was available.
- **Type-6, Type-7, Imperial Clipper, Federal Dropship and Asp Scout** got a slot
  each in the update of 20 October 2026, and the Clipper a larger fuel tank. The
  branch `master` of coriolis-data still has the old layouts. Frontier's notes name
  one new slot of size 7 for the Type-7, while all three sources have another of
  size 6 too.
- **Type-7 and Type-8.** EDSY and the Almanac number the small hardpoints of the
  Type-8 1, 2, 4, 5 and 6, and call the last slot of the Type-7 `Slot09_Size1`.
  A list in coriolis-data has 1 to 5 and `Slot10_Size1`. If it is right, the page
  leaves out the empty slots of that group.

To add or change a ship, compare at least two sources, prefer a captured `Loadout`
for the slot names, and leave the ship out if they don't settle it.

## Request and response

```text
GET /v1/commander/ships
GET /v1/commander/ships?view=modules&ship_id=12
GET /v1/commander/ships?view=stored_modules&offset=20&limit=20
```

| View | Rows |
| --- | --- |
| `ships` (default) | Owned ships, the active one first, then by ID |
| `modules` | Modules of `ship_id`, or of the active ship without it |
| `stored_modules` | Modules in storage, in the game's order |
| `former_ships` | Ships that are gone, newest first |

A page has up to 50 rows and 20 by default. Follow `page.next_offset` until it
is `null`. Ship IDs, market IDs and sequences are decimal strings.

`coverage` has `processed_through`, `received_through`, `transport_gap`,
`truncated` and `omitted`. The index keeps up to 1,000 ships, 256 modules a
ship, 2,000 stored modules, 20,000 station names and 256 former ships. A longer
list is refused as a whole. `omitted` counts what a bound left out, unreadable
journal lines and malformed events. A malformed event changes nothing.

- `ships_may_be_outdated` is true during a transport gap and in these cases:
  - No `StoredShips` was captured.
  - No event says which ship is flown, or a list leaves out a known ship. A list
    can't settle it, because it never has the ship that the commander came in.
    The next boarding or `Loadout` does.
  - The place of another ship is `unknown`.
  - A line was unreadable or an event malformed. A new `StoredShips`, a new
    boarding or `Loadout`, and a new place of the ship flown end it together.
  - A `CarrierJump` did not name its carrier, so anything stored can have moved.
    A new `StoredShips` and a new place of the ship flown end it.
- `stored_modules_may_be_outdated` is true without a `StoredModules`, and after a
  module change, an unreadable or malformed record or an unnamed carrier's jump
  until the next one.
- `loadout.may_be_outdated` is true after a module change, or an unreadable or
  malformed record. A stored ship keeps it until the commander boards it again.

The index assumes one commander per journal. The read returns HTTP 503 while it
is behind the processed records.
