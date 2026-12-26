# Orbits of a system

[`GET /v1/galaxy/system/{address}`](../GALAXY-SEARCH.md#one-system-or-many) gives the
orbital elements of the bodies in a system, and
[`orbits.ts`](../../apps/edd-ui/src/next/orrery/orbits.ts) computes where the bodies are.
This page says what the numbers mean, how that was checked, and what is not known.

## What the read gives

A field that nobody reported is left out. It is never zero instead.

| Field | Unit | Meaning |
| --- | --- | --- |
| `body_id`, `parent_id` | | The parent is what the body orbits: a star, a planet or a barycenter. It is in the list too, even if all that is known of it is that others orbit it. |
| `kind` | | `star`, `planet` (moons too) or `barycenter` |
| `semi_major_axis_au` | au | Half the length of the ellipse, around the parent. In a pair, each has its own around the barycenter. |
| `eccentricity` | | From 0 to below 1 |
| `orbital_period_days` | days of 86,400 s | Negative if the body moves backwards |
| `inclination_deg` | degrees | Tilt of the orbit. Sources write −2.5 also as 357.5. Above 90 the orbit is retrograde too. |
| `ascending_node_deg` | degrees | Where the orbit crosses the plane of reference, from −180 to 180 |
| `periapsis_deg` | degrees | From the node to the point next to the parent, along the orbit |
| `mean_anomaly_deg` | degrees | How far the body is on its orbit since periapsis, as a share of the period |
| `mean_anomaly_at` | time | The instant of the mean anomaly |
| `mean_anomaly_by` | time | The mean anomaly is from this instant or some time before |
| `axial_tilt_deg` | degrees | Tilt of the axis against the orbit. Sources write it in radians. |
| `radius_km`, `arrival_ls` | km, light-seconds | The distance to the arrival star was measured at the scan, and changes with time |

`class`, `subclass`, `luminosity`, `landable`, `rings` and `signals` are as in the other
reads. The answer has at most 1000 bodies and 1000 stations, and `known_bodies` and
`known_stations` say how many there are. Stations come in the order of their distance to
the arrival star, and those without one are cut first. Addresses have room for 512 bodies,
barycenters and rings, so the list of bodies is complete. Neither source can add an ID
above 511 or below 0: such a body is refused, and a chain of parents with one is left out.

Spansh and the journal, which EDDN passes on, agree on all of these. They differ only in
units, which the [model](../../edd-galaxy-model/src/units.rs) converts: the journal has
meters and seconds where Spansh has astronomical units and days.

## The time of a mean anomaly

Everything else about an orbit stays as it is, but the mean anomaly is only true at one
instant.

- **EDDN**: the time of the `Scan` or `ScanBaryCentre` event. The answer has it as
  `mean_anomaly_at`.
- **Spansh**: a body has `updateTime`, and `timestamps.meanAnomaly` for the mean anomaly
  alone. In a sample of 705 bodies, 36 had an older one, by up to 26 days. A planet with a
  period of a few days can be anywhere by then. The importer moves the mean anomaly
  ahead to `updateTime`, so that it fits `scanned_at`. If there is no period to do that
  with, it is unknown.

Rows from before the importer did this kept the older mean anomaly with the later time,
and nothing in a row tells them apart. So a mean anomaly from Spansh has
`mean_anomaly_by` instead of `mean_anomaly_at`. A body gets the exact time with the next
scan that EDDN reports. Without either time there is an orbit, but no place on it.

`mean_anomaly_at` can be too late in one case. When a newer EDDN scan had no mean anomaly,
older imports kept the last one and moved the time. Such rows look like any other, so they
can't be found or marked. They too are right after the next scan with a mean anomaly.

A [merge](GALAXY-STORAGE.md) replaces the mean anomaly together with the time of the
scan. A newer scan without one leaves it unknown.

## From elements to a position

With the elements of one body, `t` days after the instant of its mean anomaly `M₀`:

1. `M = M₀ + 360° · t / period`
2. Solve `E − e · sin E = M` for the eccentric anomaly `E`.
3. The place in the plane of the orbit is `p = (a · (cos E − e), a · √(1 − e²) · sin E, 0)`.
4. The orbit is turned by `O = Rz(−node) · Rx(−inclination) · Rz(−periapsis)`.
5. The place relative to the parent is `F · O · p`, where `F` is the frame that the parent
   hands down. Add the place of the parent.

`Rz` and `Rx` turn counterclockwise about z and x. So node, inclination and periapsis
count clockwise, while a body with a positive period moves counterclockwise.

The frame is what matters most, and it is easy to miss: an orbit is not in the plane of
the system, but in one that its parent has turned.

- The root, a star or the outermost barycenter, hands down the system's own axes.
- Every other body hands down `F · O · Rx(−axial tilt)`. A barycenter has no tilt. Neither
  the mean anomaly nor the rotation of the body matters, so frames never change.
- Two bodies around a barycenter are a pair. They have the same period, eccentricity,
  inclination, node and mean anomaly, and periapsides 180° apart. Their own orbits are in
  the frame `F` of the barycenter. Everything else around that barycenter is in the frame
  `F · O` of the pair's first body.

### How this was checked

Records of 22 well-known systems have the distance of each body to the arrival star, with
its time. The table compares it with the computed one for 642 bodies in single, double and
multiple systems.

| How it was computed | Median error, ls | Largest error, ls | Bodies off by more than 0.2 ls |
| --- | ---: | ---: | ---: |
| As described | 0.0003 | 0.11 | 0 |
| With Spansh's `updateTime` as the time of the mean anomaly | | 18 | 166 |
| Without the rule for what orbits a pair | 0.0004 | 1,574 | 100 |
| Without the axial tilt | 0.08 | 144 | 237 |
| With all orbits in the plane of the system | 28 | 13,905 | 508 |

In these records a distance is from the same scan as the mean anomaly. So the table proves
the geometry, and says little about motion over a long time.

For motion, two public records of the same systems were compared, with scans 32 to 48 days
apart: 289 bodies in 5 systems, with up to 170 orbits in between. The period leads from the
first mean anomaly to the second one with an error of at most 0.006°.

That orbits inherit the frame of their parent, and those around a pair the frame of the
pair, was described before by an [orrery for the game](https://github.com/sdangit/orrery).

### What is not known

- **Places after more than 48 days.** Nobody has compared scans that are further apart. The
  error of the period adds up with every orbit. In the comparison that was at most 0.0001°
  per orbit, and it could be more if the game ever resets its clock.
  `orbits.ts` calls a place known for 45 days from a scan, and approximate after that.
- **Mirror image.** Distances are the same if up and down are swapped. The signs above
  follow that orrery, and were not compared with the game itself.
- **Direction in the galaxy.** Nothing says how a system's axes lie among the stars. Do
  not draw an orrery as if they were those of the galaxy map.
- **Negative periods.** The one in the sample had been scanned at the time of its mean
  anomaly, so the distance did not test which way it went. That it goes backwards is what
  the sign says.
- **The first body of a pair.** In all systems of the sample with something around a pair,
  the body with the lowest ID was also the heavier one. Either can be the one that
  counts. With the other, orbits around the pair would be turned by half a circle.

## What `orbits.ts` does with gaps

`buildOrrery` works out everything that stays the same, once per system. `positionsAt`
then fills one array for any time without allocating, in about 13 µs for 183 bodies on a
laptop. The middle is the main star, or the barycenter that it orbits. Without a main star
it is the star or barycenter with the most bodies around it. It is never a planet: one
without a parent orbits something that nobody reported, so its place is unknown.

Each body has two answers:

| | `orbit` | `place` |
| --- | --- | --- |
| `known` | All elements of the ellipse, and the frame, are reported | So is the exact time, for it and all that it orbits |
| `approximate` | An angle, the eccentricity or something about the frame was missing and taken as 0 | Some time is only `mean_anomaly_by`, or an orbit on the way is approximate |
| `unknown` | No size, or no ellipse | No time, no period or no mean anomaly, or the parent has no place |

`place` is about the times of the scans, and `placeAt` about any other time. It turns
`known` into `approximate` if the time is more than 45 days (`KNOWN_DAYS`) before or after
the scan of the body or of anything that it orbits. `ageAt` says how many days that is.
Show it with the place, and don't call an approximate place exact.

- A body with an unknown place has no position (NaN), and neither has what orbits it. Its
  orbit can still be drawn around the parent, and a moon still has its place relative to
  its planet.
- The two of a pair always stay opposite each other. They share the best mean anomaly and
  period that either has.
- Around a barycenter without a complete pair, orbits are approximate, because nobody
  knows whether a body is one of the pair.
