# System survey

`GET /v1/commander/system-survey` and the MCP tool `get_system_survey` answer
how much of the current system the commander has surveyed: the number of
bodies, the bodies found and mapped, and whether the survey is complete. The
private reader credential authorizes both, as for other commander reads. The
read takes no query; any query string is refused with
`invalid_system_survey_query`.

The answer comes from the same in-memory index as
[`/v1/commander/body-scans`](COMPANION-FILES.md#route-scan-evidence), so a scan
is counted once. It is rebuilt at startup from the verified processed records
and needs no table, migration or particular parser version.

An [expedition](EXPEDITION-PROGRESS.md) counts the same facts for a span of time and several systems.

## Where the facts come from

| Event | Effect |
| --- | --- |
| `FSDJump`, `Location`, `CarrierJump` | Sets the current system. Without a `SystemAddress`, the system is unknown. |
| `FSSDiscoveryScan` | `body_count` and `non_body_count` of its system. |
| `Scan` | A body found, with its kind (star, planet, belt cluster) and how it was revealed. |
| `SAAScanComplete` | A body or ring mapped. |
| `FSSAllBodiesFound` | The survey of its system is complete. |
| `NavBeaconScan` | The navigation beacon was scanned, with its `NumBodies`. |
| `ClearSavedGame`, `NewCommander` | Clears the survey. The body-scan read keeps its scans. |

Every fact applies to the system that the event names, not to the current one.
The game can write a scan of the last system after a jump. Facts from earlier
visits still count after a return.

## What is counted

- `body_count` is `BodyCount` from `FSSDiscoveryScan`. It counts stars and
  planets, without belt clusters and rings. Without a captured discovery scan it
  is `null`, and so is `bodies_not_found`.
- `bodies_found` counts the stars and planets with a `Scan` of any kind, so it
  compares with `body_count`. `stars` and `planets` split it.
- `found_by` splits it again by the most direct scan of each body:
  `detailed_scan` (`ScanType` `Detailed`), `auto_scan` (`AutoScan` or `Basic`),
  `nav_beacon` (`NavBeacon` or `NavBeaconDetail`) and `other_scan`.
- `planets_mapped` counts planets with `SAAScanComplete`, and `rings_mapped`
  the rings. `belt_clusters` counts scanned belt clusters. `unclassified` counts
  bodies scanned or mapped whose kind the event doesn't give. None of these
  three is compared with `body_count`.
- `complete` is `true` with `complete_by: all_bodies_found` once
  `FSSAllBodiesFound` is captured, or with `complete_by: count` when
  `bodies_found` reaches `body_count`. Otherwise it is `false` with a body count
  and `null` without one. A navigation beacon can complete the count without a
  scan by the commander. Check `found_by` for the source.
- `non_body_count` is `null` without a usable `NonBodyCount`. A malformed
  `Count` or `NumBodies` cannot establish a new completion or beacon report.
  When a valid completion follows a missed scan, `bodies_found` still counts
  only captured scans.
  With a known total, `bodies_not_found` then becomes zero.

## Lost and malformed records

| Flag | Meaning | Settled by |
| --- | --- | --- |
| `coverage.current_system_may_be_outdated` | A record lost since the latest arrival may have been a jump. | The next arrival |
| `survey.may_be_outdated` | A lost record may have held a scan or a count of this system, or a body did not fit the bound. | A later `FSSAllBodiesFound` for the system |
| `survey.mapped_may_be_outdated` | The same for mappings. | A commander reset |

A transport gap or a backlog of unprocessed records sets all three flags.
Lost records include unreadable lines and events missing required fields,
such as a `Scan` without a system address or body ID. A malformed arrival
makes the position unknown until the next arrival.
Other malformed records affect the named system or the current one if unnamed.
An unreadable line may include a late scan, so it affects both the current
system and the one just left. Before any arrival it waits for the next one.
`coverage.omitted` counts them since the last commander reset.

## Bounds

The index keeps up to 1,000,000 bodies, scanned or only mapped, in up to 262,144
systems. A body that doesn't fit sets `survey.may_be_outdated` for its system.
When the current system itself may not have fit, `survey` is `null` and
`coverage.index_truncated` is `true`.

## Example

```json
{
  "schema_version": 1,
  "current_system": {
    "system_address": "18446744073709551615",
    "name": "Synthetic home",
    "arrived": {"event": "Location", "sequence": "8", "observed_at": "2026-01-01T00:08:00Z"},
    "survey": {
      "body_count": 3, "non_body_count": 1,
      "discovery_scan": {"sequence": "3", "observed_at": "2026-01-01T00:03:00Z"},
      "all_bodies_found": null, "nav_beacon": null,
      "complete": false, "complete_by": null,
      "bodies_found": 2, "bodies_not_found": 1,
      "found_by": {"detailed_scan": 1, "auto_scan": 1, "nav_beacon": 0, "other_scan": 0},
      "stars": 1, "planets": 1, "planets_mapped": 1, "rings_mapped": 0,
      "belt_clusters": 1, "unclassified": 0,
      "may_be_outdated": false, "mapped_may_be_outdated": false
    }
  },
  "coverage": {
    "processed_through": "8", "received_through": "8", "transport_gap": false,
    "current_system_may_be_outdated": false, "index_truncated": false,
    "indexed_systems": 1, "indexed_body_keys": 3,
    "omitted": {"invalid_events": 0, "unreadable_lines": 0, "unscoped_scans": 0}
  },
  "limits": {"systems": 262144, "body_keys": 1000000}
}
```

The response also carries a short `caveat`.
