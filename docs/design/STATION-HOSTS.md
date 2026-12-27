# Where ports are

A port is in space or on the ground, and most reports don't say at which body. This page
says how Eddington tells the two apart, how the dashboard works out the planet of a
station in space, and how often that is right.

## In space or on the ground

`whereIs` in [`whereabouts.ts`](../../apps/edd-ui/src/next/places/whereabouts.ts) decides it
for every page, and `ON_GROUND` in
[`station.rs`](../../edd-galaxy-search/src/station.rs) in the same way for the `surface`
filter of a search:

| What was reported | Where it is |
| --- | --- |
| The type of an outpost on the ground, with the name of a colonization ship or a stronghold carrier | In space. The game gives these ships that type. |
| Coordinates, or a type that is only on the ground | On the ground |
| A type that is only in space | In space |
| No type, but a body | On the ground, because only `ApproachSettlement` and messages from the ground name the body |
| Anything else | Unknown. It is in no filter, and the pages say that the kind is unknown. |

The game sometimes calls a starport in space a `SurfaceStation`. The
[merge](../../edd-galaxy-store/src/merge.rs) keeps a known type in space against that, and
lets a type in space replace it, unless coordinates on the ground are known.

`Location` names the body of a docked ship (`BodyID` with `BodyType` `Planet`). Only a
port whose type is always on the ground takes it. `CarrierJump` doesn't count: it says
what the carrier circles for now.

The words: stations are in space. On the ground are surface ports and settlements, and a
place without a type is a "port or settlement". All together are ports. Addresses and API
fields keep the word `station`.

## The planet of a station in space

No message says what a station in space circles. But somebody who docks reports how far
the station is from the arrival star, `arrival_ls`, and when that was, `docked_at`.
[`hosts.ts`](../../apps/edd-ui/src/next/orrery/hosts.ts) computes where every body was at that
time and compares the distances.

| Distance of the body | It fits within | All others have to be off by more than |
| --- | --- | --- |
| Computed from its orbit | 0.5 ls and 2 radii of the body | 2 ls |
| Only reported, at some other time | 2 ls and 2 radii | 20 ls |

A planet and its moons are one group. The station has a planet only if bodies of one group
fit and everything else is far enough off. If one body of the group clearly fits best, the
station is at that body, and otherwise near the planet: at it or at one of its moons. If two
groups fit, or a star is as close, it stays without one, because a wrong planet is worse
than none.

Carriers, megaships and colonization ships move, so they get no planet from an old report.

The pages never show the result as reported. The mark on the map has a dashed ring, lists say
"worked out", and the details say "Worked out from its distance to the star". What is left is
listed as reported without a planet, separately in space and on the ground.

## How often it is right

No station in space had a reported body to compare with. Ports and settlements on the ground
have both a distance and a body, so the rule was tried on those without telling it the body, in
59 systems with 1,031 bodies that all had a known orbit:

| | Places | Right body | Right planet, as "near" | Right planet, wrong moon | Wrong planet | Undecided |
| --- | --- | --- | --- | --- | --- | --- |
| Surface ports | 151 | 91 | 44 | 0 | 1 | 15 |
| Settlements | 1,130 | 311 | 399 | 4 | 2 | 414 |

Of 852 answers 845 are right, 4 have the wrong moon and 3 (0.4%) the wrong planet. The wrong
ones come from distances that are older than their date. With the orbits hidden, so that only
reported distances are left, 587 of 594 answers are right.

Of 199 stations in space in these systems that don't move, 129 get one body, 34 a planet
with its moons, and 36 stay without one. Settlements are undecided more often because
many stand on moons close to each other.

A station in space is farther from the middle of its body than a port on the ground, which
this test can't show. The tolerance has room for that: with 2 radii it is about 1
light-second at a large gas giant.

## Why in the dashboard

The orbits are computed only there, with tests against known positions. The same in SQL or
Rust would be a second version that has to agree with the first. The API gives what was
reported and nothing else, with all that the rule needs, so anybody can repeat it. Nothing is
stored: a better rule or a new scan changes the answer at once, without an import.
