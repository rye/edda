# Searches in the typed galaxy tables

The API and the MCP bridge answer questions from the PostgreSQL schema `galaxy`
([how it stores things](design/GALAXY-STORAGE.md)). The older searches
([query guide](GALAXY-QUERY.md)) still read the older tables.

| MCP tool | API route `/v1/galaxy/search/…` | Question |
| --- | --- | --- |
| `galaxy_systems` | `systems` | Which systems are like this? |
| `galaxy_bodies` | `bodies` | Which stars, planets and moons are like this? |
| `galaxy_stations` | `stations` | Which stations, settlements and carriers are like this? |
| `galaxy_markets` | `markets` | Where can I buy or sell this, or rare goods? |
| `galaxy_trades` | `trades` | Which two stations trade best there and back? |
| `galaxy_hotspots` | `hotspots` | Where is a hotspot of this mineral, and who pays most for it? |
| `galaxy_materials` | `materials` | Where do I collect a raw material, and where is the next trader? |
| `galaxy_changes` | `changes` | What changed near me since my last visit? |
| `galaxy_read_systems` | `read-systems` | What is in these systems? |
| `galaxy_read_station` | `read-station` | What does this station have? |
| `galaxy_history` | `history` | How did population, influence or prices change? |
| `galaxy_terms` | `terms` | Which values does a filter know? |

The dashboard has the same routes under `/v1/dashboard/search/galaxy/`. All are
`POST` with a JSON body of at most 4096 bytes and need the reader credential.

## Searches near a point

```json
{"near_system": "Sol", "radius_ly": 200, "limit": 10,
	"filter": {"materials": [{"name": "polonium", "min_percent": 0.8}], "landable": true, "order": "material"}}
```

Start from `near_system` (a name or address), from `center` (`[x, y, z]` in
light-years), or without both from the last confirmed place of the commander.
`radius_ly` is 100 and `limit` 20 if left out, and the most are 100000 and 100.

Everything in `filter` is optional. A list accepts any of its values, except
where the table says *every*. A value that nobody reported satisfies no filter.
Names of values ignore case, spaces and punctuation, so `high_tech` and
`High Tech` are the same. A name that does not exist is refused, and the answer
lists those that do.

| Search | Filters |
| --- | --- |
| `systems` | `min_population`, `max_population`, `allegiances`, `governments`, `economies`, `securities`, `powers`, `power_states`, `star_classes`, `min_bodies`, `faction` with `min_influence_percent`, `faction_states`, `conflicts`, `signals` (*every*), `colonizable`, `bodies` (*every*: `like` with the filters of `bodies`, and `min_count`) |
| `bodies` | `classes`, `landable`, `atmospheres`, `volcanic`, `volcanism`, `terraforming`, least and most of `gravity_g`, `temperature_k`, `mass_earths` and `radius_km`, `max_arrival_ls`, `materials` (*every*: `name`, `min_percent`), `signals` (*every*: `name`, `min_count`), `ring_classes`, `reserves`, `no_footfall`, `order` (`distance`, `material`, `signal`, `gravity`) |
| `stations` | `name`, `types`, `include_carriers`, `surface`, `services` (*every*), `material_trader` (`raw`, `manufactured`, `encoded`), `modules` (*every*: `name`, `class`, `rating`), `ships` (*every*), `min_pad`, `allegiances`, `governments`, `economies`, `faction`, `max_arrival_ls`, `max_age_hours` |
| `markets` | `commodity` or `rare`, `side` (`buy`, `sell`), `min_quantity`, `price_limit`, `max_market_age_hours`, `order` (`price`, `distance`), `station` with the filters of `stations` |
| `trades` | `max_hop_ly` (40), `cargo` (100), `max_market_age_hours` (48), `station` |
| `hotspots` | `mineral`, `min_count`, `ring_classes`, `reserves`, `max_arrival_ls`, `min_demand`, `max_market_age_hours`, `station` |
| `materials` | `materials` (*every*; the first decides the order), `max_gravity_g`, `max_arrival_ls`, `volcanic`, `max_trader_ly` (100), `station` |
| `changes` | `hours` (168), `min_influence_points` (5), `min_price_percent` (20) |

The answer has `rows`, nearest first unless the search ranks them. With
`search_complete: false` the time was up: nothing is missing nearer than
`searched_radius_ly`, and nothing is known beyond it. Ask again with a smaller
radius or more filters, not with a higher limit. A commodity, module or ship that
at most 1,000 stations trade is found in the whole radius, however large.
`markets` in order of price reads the best prices first from a radius of 50
light-years, so a commodity that every station trades has an answer too. `hotspots` answers with two such lists, `hotspots` and
`markets`.

IDs and addresses are decimal strings. Null means that nobody reported the value,
which differs from a reported `none` or 0. Times such as `updated_at` and
`market_at` say how old the facts are. A system without `updated_at` is known only
from plotted routes. The reports come from players, so no match does not prove
that there is nothing.

## What to know about some answers

- **Landing pads.** `largest_pad`, which `min_pad` compares, comes from the
  reported `pads`. If nobody reported them, it is the pad that every station of
  the type has, and the numbers in `pads` are null. Types without such a pad,
  like settlements, then have no `largest_pad`.
- **Carriers** count only with `include_carriers`, or if `types` or `name` asks
  for them. A station of an unknown type is a carrier if it reports who may dock.
- **Markets** count only in the system where they were reported. After a carrier
  or megaship has moved, its market is left out until somebody reports it there.
- **`min_quantity`** is 1 if left out. With 0 the search also finds stations that
  trade the commodity but have nothing left to sell, or need no more of it.
- **Clocks.** `docked_at` belongs to services, pads and everything else that only
  a visit tells, `market_at`, `modules_at` and `ships_at` to what is for sale.
  `updated_at` is the newest report of any kind, also from a distance.
  `max_age_hours` goes by `updated_at`, and by the clocks of the services, modules
  and ships that the search asks for.
- **Material traders.** No source says what a trader exchanges. The search goes
  by the economy of the station.
- **Colonizable** means uninhabited, without a station, and within 15 light-years
  of an inhabited system. A claim by somebody else may not be reported yet.
- **Signal sources** have the time when somebody last saw them. An old one may be
  gone.
- **No footfall** is what the newest report said, and not a promise.
- **Trade pairs** compare the nearest 1500 markets. With a large radius, set
  `station` filters so that the markets far away count too.

## Errors

| Status | `error` | Meaning |
| --- | --- | --- |
| 400 | `refused` | `detail` says what is wrong with the request |
| 409 | `center_unavailable` | There is no confirmed place of the commander |
| 503 | `typed_galaxy_unavailable` | The schema is missing, or its indexes are not built yet |
| 503 | `galaxy_query_timeout`, `galaxy_query_busy` | Try a smaller search, or again later |

## A login of its own

The API needs a role that can read the schema:

```sql
GRANT USAGE ON SCHEMA galaxy TO galaxy_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA galaxy TO galaxy_reader;
```

They cover the tables that exist at the time, so repeat them after a migration
that adds one. The schema's own migrations grant the same to the bound
`public_reader`, and `edda_galaxy::grant_reader` to any role that it is given.

The dashboard's storage page needs no more than a login. Its maintenance needs the
owner of the tables.
