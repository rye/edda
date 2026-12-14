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
| `Died`, `Resurrect` | See [deaths](#deaths). |
| `ModuleBuy`, `ModuleSell`, `ModuleSwap`, `EngineerCraft` | Sets `changed_since` on the ship's loadout. |
| `ModuleStore`, `ModuleRetrieve`, `MassModuleStore` | Sets it on the loadout and the stored modules. So does a `ModuleBuy` that stores the old module. |
| `ModuleSellRemote`, `FetchRemoteModule` | Sets it on the stored modules. |
| `ClearSavedGame`, `NewCommander` | Clears the index. |

Module changes are not applied, because the game writes a full statement soon
after them. Cosmetic changes have no event, so only the next `Loadout` shows
them. `LoadGame` is not used: it can name an SRV or a suit, and `Loadout`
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
- A `CarrierJump` moves the ships stored on that carrier when it names the
  carrier's market. Jumps that were not captured leave the old system.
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
then ends its ownership. Any other option, the ship's next `Loadout` or a list
that has the ship removes the mark.

## Modules

`view=modules` lists the modules from a ship's last `Loadout` with blueprint,
level, quality and experimental effect. It leaves out the modified statistics.
`StoredModules` doesn't state the experimental effect or, for a module in
transit, the place. Figures such as `max_jump_range_ly`, `cargo_capacity` and
`rebuy` are the game's own.

`ship.loadout` is `null` when no `Loadout` of that ship was captured. `ship` is
`null` when the ID is not an owned ship or no ship is active.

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

- `ships_may_be_outdated` is true without a captured `StoredShips`, during a
  transport gap, and after an unreadable line or malformed event until both a
  new `StoredShips` and a new boarding or `Loadout` follow.
- `stored_modules_may_be_outdated` works the same with `StoredModules`. It is
  also true after a module change.
- `loadout.may_be_outdated` is the same for one ship. A stored ship keeps it
  until the commander boards it again.

The index assumes one commander per journal. The read returns HTTP 503 while it
is behind the processed records.
