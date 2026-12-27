# Systems missing from numbered boxels

The game names most systems by a rule. `Wregoe BC-D d12-3` is system 3 of the
boxel `Wregoe BC-D d12-`, a cube of one size class in the sector Wregoe. If the
public records have numbers 0, 1, 3 and 5 of a boxel, then 2 and 4 are names to
try in the galaxy map of the game. The MCP tool `galaxy_boxel_gaps` and
`POST /v1/galaxy/search/boxel-gaps` list such candidates. The dashboard has the
same route under `/v1/dashboard/search/galaxy/`.
[Galaxy query routes](GALAXY-QUERY.md) has the credentials, body limit and errors.

A candidate is a lead. It proves neither that the system exists nor where it is,
and the search writes nothing, so candidates never get into the records.

## Requests

One boxel:

```json
{"boxel": "Wregoe BC-D d12-"}
```

Every boxel that a box in the galaxy touches:

```json
{"bounds": {"low_ly": [0, -50, 0], "high_ly": [100, 50, 100]}, "size_classes": ["c", "d"], "limit": 50}
```

| Field | Meaning |
| --- | --- |
| `boxel` | The name of a boxel, in any letter case, or the name or address of any system in it. A boxel's name ends with the size class (`Wregoe AA-A h`) or a dash (`Wregoe BC-D d12-`). `Wregoe BC-D d12` is system 12 of the boxel `Wregoe BC-D d`. |
| `bounds` | The low and the high corner in light-years from Sol as `[x, y, z]`. Each edge is longer than 0 and at most 1280 light-years. |
| `size_classes` | Only these classes in `bounds`, all if left out. `a` is 10 light-years wide, and each class doubles it: `b` 20, `c` 40, `d` 80, `e` 160, `f` 320, `g` 640, `h` 1280. |
| `limit` | Most candidates on a page, 1 to 100, 20 if left out. |
| `continue_at` | `continue_at` of the page before. Leave the rest of the request as it was. |

Give either `boxel` or `bounds`. The bounds choose boxels but never cut them: the
evidence and the candidates are about each whole boxel. A candidate of a large
class can therefore be far outside the bounds, so leave out the classes that are
much larger than your area.

## Answers

```json
{
	"boxels": [{
		"name": "Wregoe BC-D d12-",
		"size_class": "d",
		"bounds": {"low_ly": [x, y, z], "high_ly": [x, y, z]},
		"evidence": {"known_systems": 4, "own_names": 0, "undated": 1, "highest_number": 5,
			"highest_is_minimum": false, "missing_numbers": 2, "names": "reported"},
		"candidates": [{"number": 2, "address": "…", "proposed_names": ["Wregoe BC-D d12-2"],
			"reason": "No public record has the address of number 2, but number 5 of the same boxel is known."}]
	}],
	"finished": {"boxels": 1, "known_systems": 4, "missing_numbers": 2},
	"unread": [],
	"limited_size_classes": [],
	"search_complete": true,
	"stopped_by": null,
	"continue_at": null,
	"note": "…"
}
```

- `boxels` has those with candidates on this page. A boxel that the request
  names is there even without any.
- `bounds` is all that is known about where a candidate is. It has no
  coordinates.
- `address` is a decimal string, because it can be too large for a JavaScript number.
- `own_names` counts known systems with a name that the rule does not give, and
  `undated` those without a dated visit, including systems known only from
  routes. Both fill their number.
- `evidence.names` says where `proposed_names` come from. `reported`: known systems
  of the boxel are named like this. A boxel that a named region such as
  `Col 359 Sector` cuts through can have two names, the more common one first.
  `assumed`: the sector has this name, but no known system of the boxel uses it.
  `unknown`: the sector has no known name, so `name` is null and `proposed_names` is empty.
- `finished` sums the boxels that end on this page, including those without a gap.
  Each boxel ends on one page, so the pages of a search add up to its totals.

## What counts as a gap

A [system address](../edd-galaxy-model/src/address.rs) holds the cube and the
number, so the search groups systems by address, not by name. A number is a
candidate only if it is below the highest known number of its own boxel, and a
lookup of its exact address found no system. Systems with their own names, those
known only from routes and those with a wrong position all count as known. A lookup
that fails or runs out of time gives no candidates.

These stay unknown, and the search does not guess about them:

- **Numbers above the highest known one.** Nothing in the records says how many
  systems a boxel has. The next number can exist, or the boxel can end there.
- **Boxels without a known system.** They can be empty or unvisited. A
  boxel that the request names then has `highest_number: null`. In `bounds`, such
  boxels are left out.

`missing_numbers` compares the count of systems on the map with the highest number.
A system whose recorded position is outside its boxel can make it too high. The
candidates are right regardless, because each has its own lookup.

## Limits and further pages

An answer ends after `limit` candidates, 16,384 candidate checks or about four seconds, and
`stopped_by` says which: `limit`, `lookups` or `time`. Ask again with `continue_at`
to go on. It is the address of the next number to check. The order is always the
same, so with unchanged records the pages together have every candidate once:

1. Blocks of 320 light-years along x, then y, then z, with the boxels of classes
   `a` to `f` in each: by class, then by position, then by number.
2. The boxels of class `g`, then `h`, in the same way.

For classes `g` and `h`, the search reads numbers 0 through 4,095 in four
indexed batches per boxel to bound the cost of gathering evidence. An empty
batch does not rule out later numbers. Higher numbers may exist in the catalog,
so `highest_is_minimum` is true. The response lists these classes in
`limited_size_classes` and keeps `search_complete` false even on the last page
and even if no candidates were found.

A block that takes longer than a page allows is in `unread` with its bounds and
size classes. This includes a batch of address checks that still timed out
when retried with a fresh budget. The next page advances past that block.
Only the candidates already checked there have evidence.
Ask for smaller bounds or fewer classes. For complete coverage, check that the
last page has no `continue_at` and that every page has empty `unread` and
`limited_size_classes`. The flag `search_complete` describes this page only.

## Check a candidate in the game

1. Copy a name from `proposed_names` and search for it in the galaxy map.
2. If the map selects a system with exactly that name, it exists, and the map
   shows its real position. Compare the whole name, because the search can offer
   a similar one.
3. If the map finds nothing, try the other proposed names. If none works, the number
   can be unused, or the system can have a name of its own.
4. Plot a route to it or visit it with a program that sends to EDDN. The report
   adds the system, and the candidate disappears once the report is merged.
