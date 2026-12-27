// Written by `EDDINGTON_WRITE_DOCS=1 cargo test -p edd-ingest-api --lib expeditions::tests::fixtures`
// from the synthetic trip in edd-ingest-api/src/expeditions/tests/fixtures.rs.
import type { ExpeditionsFeed, TrailFeed } from "../src/next/explorer/expedition/progress";

export const activeExpedition: ExpeditionsFeed = {
	"caveat": "Your journal records what you observed. Confirmed public additions were missing from a complete catalog check and appeared with report times matching your journal. The catalog does not identify the sender. Mapping stays private here. Plotting a route does not count as a visit. Neither a catalog gap nor a scan proves a first discovery award.",
	"expeditions": [
		{
			"aims": [
				"survey"
			],
			"ended_at": null,
			"first_stop": "Synthuea North 1",
			"id": "00000000-0000-4000-8000-000000000001",
			"is_active": true,
			"last_stop": "Synthuea Start",
			"started_at": "2026-01-01T00:00:00Z",
			"stops": 7
		}
	],
	"schema_version": 1,
	"selected": {
		"aims": [
			"survey"
		],
		"baseline": {
			"checked": 7,
			"first_checked_at": "2026-01-01T00:00:03Z",
			"is_whole_catalog": true,
			"last_checked_at": "2026-01-01T00:30:50Z",
			"status": "complete",
			"systems": 7
		},
		"elsewhere": {
			"changes": [
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "system"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body_count"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body"
				}
			],
			"observed": {
				"arrivals": 1,
				"belt_clusters": 0,
				"bodies_found": 1,
				"game_undiscovered": 1,
				"game_unmapped": 0,
				"planets": 1,
				"planets_mapped": 0,
				"rings_mapped": 0,
				"stars": 0,
				"systems_honked": 1,
				"systems_surveyed": 0,
				"systems_visited": 1,
				"unclassified": 0
			}
		},
		"ended_at": null,
		"first_stop": "Synthuea North 1",
		"id": "00000000-0000-4000-8000-000000000001",
		"is_active": true,
		"journal": {
			"commander_reset": false,
			"is_behind": false,
			"is_truncated": false,
			"lost_records": 0,
			"may_be_incomplete": false
		},
		"jumps": 5,
		"last_stop": "Synthuea Start",
		"legs": [
			{
				"aim": "survey",
				"bodies": 7,
				"credits": 21376,
				"credits_per_hour": 42752,
				"ended_at": null,
				"footfalls": 0,
				"honked": 3,
				"jumps": 5,
				"light_years": 0.0,
				"mapped": 1,
				"minutes": null,
				"played_seconds": 1800,
				"possible_bonus": null,
				"sample_credits": null,
				"samples": 0,
				"started_at": "2026-01-01T00:00:00Z",
				"stops": {
					"all": 7,
					"done": 2,
					"left_out": 0
				},
				"systems": 5,
				"undiscovered": 5,
				"unmapped": 1,
				"untrodden": 0,
				"unvalued": 0
			}
		],
		"on_plan": {
			"changes": [
				{
					"count": 4,
					"outcome": "already_public",
					"reason": null,
					"what": "system"
				},
				{
					"count": 1,
					"outcome": "confirmed",
					"reason": null,
					"what": "body_count"
				},
				{
					"count": 1,
					"outcome": "already_public",
					"reason": null,
					"what": "body_count"
				},
				{
					"count": 2,
					"outcome": "confirmed",
					"reason": null,
					"what": "body"
				},
				{
					"count": 1,
					"outcome": "not_published",
					"reason": null,
					"what": "body"
				},
				{
					"count": 2,
					"outcome": "already_public",
					"reason": null,
					"what": "body"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "other_report",
					"what": "body"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_observation",
					"what": "body"
				}
			],
			"observed": {
				"arrivals": 4,
				"belt_clusters": 0,
				"bodies_found": 6,
				"game_undiscovered": 4,
				"game_unmapped": 1,
				"planets": 4,
				"planets_mapped": 1,
				"rings_mapped": 0,
				"stars": 2,
				"systems_honked": 2,
				"systems_surveyed": 1,
				"systems_visited": 4,
				"unclassified": 0
			}
		},
		"parts": [
			{
				"ended_at": null,
				"started_at": "2026-01-01T00:00:00Z"
			}
		],
		"place": {
			"address": "90000000401",
			"name": "Synthetic",
			"position_ly": null
		},
		"progress": {
			"done": 2,
			"passed": 1,
			"remaining": 4,
			"skipped": 1,
			"stops": 7
		},
		"started_at": "2026-01-01T00:00:00Z",
		"stops": [
			{
				"address": "90000000101",
				"changes": [
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "system"
					},
					{
						"count": 1,
						"outcome": "confirmed",
						"reason": null,
						"what": "body_count"
					},
					{
						"count": 1,
						"outcome": "confirmed",
						"reason": null,
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "not_published",
						"reason": null,
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "body"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 2,
							"lacking_detail": 0,
							"last_reported_at": "2026-01-01T00:15:01Z",
							"reported_total": 3,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": null,
							"route_only": false,
							"state": "no_total"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": true,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea North 1",
				"note": "2 bodies missing from the records",
				"observed": {
					"arrivals": 2,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 3,
					"bodies_not_found": 0,
					"body_count": 3,
					"complete": true,
					"first_arrived_at": "2026-01-01T00:10:00Z",
					"game_undiscovered": 2,
					"game_unmapped": 1,
					"last_arrived_at": "2026-01-01T00:20:00Z",
					"may_be_outdated": false,
					"planets": 2,
					"planets_mapped": 1,
					"rings_mapped": 0,
					"stars": 1,
					"systems_honked": 1,
					"systems_surveyed": 1,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": "2026-01-01T00:01:40Z",
				"position_ly": [
					0.0,
					0.0,
					18.0
				],
				"status": "surveyed"
			},
			{
				"address": "90000000102",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": true,
				"is_skipped": true,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea North 2",
				"note": "3 bodies missing from the records",
				"observed": null,
				"plotted_at": "2026-01-01T00:01:40Z",
				"position_ly": [
					0.0,
					0.0,
					36.0
				],
				"status": "plotted"
			},
			{
				"address": "90000000201",
				"changes": [
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "system"
					},
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "body_count"
					},
					{
						"count": 1,
						"outcome": "confirmed",
						"reason": null,
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "other_report",
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_observation",
						"what": "body"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 4,
							"lacking_detail": 0,
							"last_reported_at": "2026-01-01T00:28:20Z",
							"reported_total": 12,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 12,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 1",
				"note": "9 bodies missing from the records, 2 planets reported as unmapped",
				"observed": {
					"arrivals": 1,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 3,
					"bodies_not_found": 9,
					"body_count": 12,
					"complete": false,
					"first_arrived_at": "2026-01-01T00:25:00Z",
					"game_undiscovered": 2,
					"game_unmapped": 0,
					"last_arrived_at": "2026-01-01T00:25:00Z",
					"may_be_outdated": false,
					"planets": 2,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 1,
					"systems_honked": 1,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					36.0,
					0.0,
					0.0
				],
				"status": "honked"
			},
			{
				"address": "90000000401",
				"changes": [
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "system"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": true,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "fuel",
				"leg": 0,
				"name": "Synthuea Lantern",
				"note": null,
				"observed": {
					"arrivals": 1,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 0,
					"bodies_not_found": null,
					"body_count": null,
					"complete": null,
					"first_arrived_at": "2026-01-01T00:30:00Z",
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": "2026-01-01T00:30:00Z",
					"may_be_outdated": false,
					"planets": 0,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 0,
					"systems_honked": 0,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					72.0,
					0.0,
					0.0
				],
				"status": "visited"
			},
			{
				"address": "90000000202",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 2",
				"note": "12 bodies missing from the records",
				"observed": null,
				"plotted_at": "2026-01-01T00:30:10Z",
				"position_ly": [
					54.0,
					0.0,
					0.0
				],
				"status": "plotted"
			},
			{
				"address": "90000000203",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 3",
				"note": "14 bodies missing from the records",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					90.0,
					0.0,
					0.0
				],
				"status": "planned"
			},
			{
				"address": "90000000001",
				"changes": [
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "system"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "return",
				"leg": 0,
				"name": "Synthuea Start",
				"note": null,
				"observed": {
					"arrivals": 0,
					"began_here": true,
					"belt_clusters": 0,
					"bodies_found": 0,
					"bodies_not_found": null,
					"body_count": null,
					"complete": null,
					"first_arrived_at": null,
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": null,
					"may_be_outdated": false,
					"planets": 0,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 0,
					"systems_honked": 0,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					0.0,
					0.0,
					0.0
				],
				"status": "planned"
			}
		],
		"total": {
			"bodies": 7,
			"credits": 21376,
			"credits_per_hour": 42752,
			"footfalls": 0,
			"honked": 3,
			"jumps": 5,
			"light_years": 0.0,
			"mapped": 1,
			"played_seconds": 1800,
			"possible_bonus": null,
			"sample_credits": null,
			"samples": 0,
			"sold": {
				"credits": null,
				"may_lack_sales": false,
				"sales": 0
			},
			"systems": 5,
			"undiscovered": 5,
			"unmapped": 1,
			"untrodden": 0,
			"unvalued": 0
		},
		"trail_through": "17",
		"unsold": {
			"credits": 21376,
			"last_death_at": null,
			"possible_bonus": null,
			"samples": 0,
			"systems": 3,
			"uncertain_credits": null
		}
	}
};

export const finishedExpedition: ExpeditionsFeed = {
	"caveat": "Your journal records what you observed. Confirmed public additions were missing from a complete catalog check and appeared with report times matching your journal. The catalog does not identify the sender. Mapping stays private here. Plotting a route does not count as a visit. Neither a catalog gap nor a scan proves a first discovery award.",
	"expeditions": [
		{
			"aims": [
				"survey"
			],
			"ended_at": "2026-01-01T00:31:40Z",
			"first_stop": "Synthuea North 1",
			"id": "00000000-0000-4000-8000-000000000001",
			"is_active": false,
			"last_stop": "Synthuea Start",
			"started_at": "2026-01-01T00:00:00Z",
			"stops": 7
		}
	],
	"schema_version": 1,
	"selected": {
		"aims": [
			"survey"
		],
		"baseline": {
			"checked": 7,
			"first_checked_at": "2026-01-01T00:00:03Z",
			"is_whole_catalog": true,
			"last_checked_at": "2026-01-01T00:30:50Z",
			"status": "complete",
			"systems": 7
		},
		"elsewhere": {
			"changes": [
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "system"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body_count"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body"
				}
			],
			"observed": {
				"arrivals": 1,
				"belt_clusters": 0,
				"bodies_found": 1,
				"game_undiscovered": 1,
				"game_unmapped": 0,
				"planets": 1,
				"planets_mapped": 0,
				"rings_mapped": 0,
				"stars": 0,
				"systems_honked": 1,
				"systems_surveyed": 0,
				"systems_visited": 1,
				"unclassified": 0
			}
		},
		"ended_at": "2026-01-01T00:31:40Z",
		"first_stop": "Synthuea North 1",
		"id": "00000000-0000-4000-8000-000000000001",
		"is_active": false,
		"journal": {
			"commander_reset": false,
			"is_behind": false,
			"is_truncated": false,
			"lost_records": 0,
			"may_be_incomplete": false
		},
		"jumps": 5,
		"last_stop": "Synthuea Start",
		"legs": [
			{
				"aim": "survey",
				"bodies": 7,
				"credits": 21376,
				"credits_per_hour": 42752,
				"ended_at": "2026-01-01T00:31:40Z",
				"footfalls": 0,
				"honked": 3,
				"jumps": 5,
				"light_years": 0.0,
				"mapped": 1,
				"minutes": null,
				"played_seconds": 1800,
				"possible_bonus": null,
				"sample_credits": null,
				"samples": 0,
				"started_at": "2026-01-01T00:00:00Z",
				"stops": {
					"all": 7,
					"done": 2,
					"left_out": 0
				},
				"systems": 5,
				"undiscovered": 5,
				"unmapped": 1,
				"untrodden": 0,
				"unvalued": 0
			}
		],
		"on_plan": {
			"changes": [
				{
					"count": 4,
					"outcome": "already_public",
					"reason": null,
					"what": "system"
				},
				{
					"count": 1,
					"outcome": "confirmed",
					"reason": null,
					"what": "body_count"
				},
				{
					"count": 1,
					"outcome": "already_public",
					"reason": null,
					"what": "body_count"
				},
				{
					"count": 2,
					"outcome": "confirmed",
					"reason": null,
					"what": "body"
				},
				{
					"count": 1,
					"outcome": "not_published",
					"reason": null,
					"what": "body"
				},
				{
					"count": 2,
					"outcome": "already_public",
					"reason": null,
					"what": "body"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "other_report",
					"what": "body"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_observation",
					"what": "body"
				}
			],
			"observed": {
				"arrivals": 4,
				"belt_clusters": 0,
				"bodies_found": 6,
				"game_undiscovered": 4,
				"game_unmapped": 1,
				"planets": 4,
				"planets_mapped": 1,
				"rings_mapped": 0,
				"stars": 2,
				"systems_honked": 2,
				"systems_surveyed": 1,
				"systems_visited": 4,
				"unclassified": 0
			}
		},
		"parts": [
			{
				"ended_at": "2026-01-01T00:31:40Z",
				"started_at": "2026-01-01T00:00:00Z"
			}
		],
		"place": {
			"address": "90000000401",
			"name": "Synthetic",
			"position_ly": null
		},
		"progress": {
			"done": 2,
			"passed": 1,
			"remaining": 4,
			"skipped": 1,
			"stops": 7
		},
		"started_at": "2026-01-01T00:00:00Z",
		"stops": [
			{
				"address": "90000000101",
				"changes": [
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "system"
					},
					{
						"count": 1,
						"outcome": "confirmed",
						"reason": null,
						"what": "body_count"
					},
					{
						"count": 1,
						"outcome": "confirmed",
						"reason": null,
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "not_published",
						"reason": null,
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "body"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 2,
							"lacking_detail": 0,
							"last_reported_at": "2026-01-01T00:15:01Z",
							"reported_total": 3,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": null,
							"route_only": false,
							"state": "no_total"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": true,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea North 1",
				"note": "2 bodies missing from the records",
				"observed": {
					"arrivals": 2,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 3,
					"bodies_not_found": 0,
					"body_count": 3,
					"complete": true,
					"first_arrived_at": "2026-01-01T00:10:00Z",
					"game_undiscovered": 2,
					"game_unmapped": 1,
					"last_arrived_at": "2026-01-01T00:20:00Z",
					"may_be_outdated": false,
					"planets": 2,
					"planets_mapped": 1,
					"rings_mapped": 0,
					"stars": 1,
					"systems_honked": 1,
					"systems_surveyed": 1,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": "2026-01-01T00:01:40Z",
				"position_ly": [
					0.0,
					0.0,
					18.0
				],
				"status": "surveyed"
			},
			{
				"address": "90000000102",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": true,
				"is_skipped": true,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea North 2",
				"note": "3 bodies missing from the records",
				"observed": null,
				"plotted_at": "2026-01-01T00:01:40Z",
				"position_ly": [
					0.0,
					0.0,
					36.0
				],
				"status": "plotted"
			},
			{
				"address": "90000000201",
				"changes": [
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "system"
					},
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "body_count"
					},
					{
						"count": 1,
						"outcome": "confirmed",
						"reason": null,
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "other_report",
						"what": "body"
					},
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_observation",
						"what": "body"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 4,
							"lacking_detail": 0,
							"last_reported_at": "2026-01-01T00:28:20Z",
							"reported_total": 12,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 12,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 1",
				"note": "9 bodies missing from the records, 2 planets reported as unmapped",
				"observed": {
					"arrivals": 1,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 3,
					"bodies_not_found": 9,
					"body_count": 12,
					"complete": false,
					"first_arrived_at": "2026-01-01T00:25:00Z",
					"game_undiscovered": 2,
					"game_unmapped": 0,
					"last_arrived_at": "2026-01-01T00:25:00Z",
					"may_be_outdated": false,
					"planets": 2,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 1,
					"systems_honked": 1,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					36.0,
					0.0,
					0.0
				],
				"status": "honked"
			},
			{
				"address": "90000000401",
				"changes": [
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "system"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": true,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "fuel",
				"leg": 0,
				"name": "Synthuea Lantern",
				"note": null,
				"observed": {
					"arrivals": 1,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 0,
					"bodies_not_found": null,
					"body_count": null,
					"complete": null,
					"first_arrived_at": "2026-01-01T00:30:00Z",
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": "2026-01-01T00:30:00Z",
					"may_be_outdated": false,
					"planets": 0,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 0,
					"systems_honked": 0,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					72.0,
					0.0,
					0.0
				],
				"status": "visited"
			},
			{
				"address": "90000000202",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 2",
				"note": "12 bodies missing from the records",
				"observed": null,
				"plotted_at": "2026-01-01T00:30:10Z",
				"position_ly": [
					54.0,
					0.0,
					0.0
				],
				"status": "plotted"
			},
			{
				"address": "90000000203",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 3",
				"note": "14 bodies missing from the records",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					90.0,
					0.0,
					0.0
				],
				"status": "planned"
			},
			{
				"address": "90000000001",
				"changes": [
					{
						"count": 1,
						"outcome": "already_public",
						"reason": null,
						"what": "system"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:30:50Z",
						"is_complete": true
					},
					"start": {
						"catalog": {
							"cataloged": 1,
							"lacking_detail": 0,
							"last_reported_at": "2025-11-04T03:06:40Z",
							"reported_total": 20,
							"route_only": false,
							"state": "missing_bodies"
						},
						"checked_at": "2026-01-01T00:00:03Z",
						"is_complete": true
					}
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "return",
				"leg": 0,
				"name": "Synthuea Start",
				"note": null,
				"observed": {
					"arrivals": 0,
					"began_here": true,
					"belt_clusters": 0,
					"bodies_found": 0,
					"bodies_not_found": null,
					"body_count": null,
					"complete": null,
					"first_arrived_at": null,
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": null,
					"may_be_outdated": false,
					"planets": 0,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 0,
					"systems_honked": 0,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					0.0,
					0.0,
					0.0
				],
				"status": "planned"
			}
		],
		"total": {
			"bodies": 7,
			"credits": 21376,
			"credits_per_hour": 42752,
			"footfalls": 0,
			"honked": 3,
			"jumps": 5,
			"light_years": 0.0,
			"mapped": 1,
			"played_seconds": 1800,
			"possible_bonus": null,
			"sample_credits": null,
			"samples": 0,
			"sold": {
				"credits": null,
				"may_lack_sales": false,
				"sales": 0
			},
			"systems": 5,
			"undiscovered": 5,
			"unmapped": 1,
			"untrodden": 0,
			"unvalued": 0
		},
		"trail_through": "17",
		"unsold": {
			"credits": 21376,
			"last_death_at": null,
			"possible_bonus": null,
			"samples": 0,
			"systems": 3,
			"uncertain_credits": null
		}
	}
};

export const uncheckedExpedition: ExpeditionsFeed = {
	"caveat": "Your journal records what you observed. Confirmed public additions were missing from a complete catalog check and appeared with report times matching your journal. The catalog does not identify the sender. Mapping stays private here. Plotting a route does not count as a visit. Neither a catalog gap nor a scan proves a first discovery award.",
	"expeditions": [
		{
			"aims": [
				"survey"
			],
			"ended_at": null,
			"first_stop": "Synthuea North 1",
			"id": "00000000-0000-4000-8000-000000000001",
			"is_active": true,
			"last_stop": "Synthuea Start",
			"started_at": "2026-01-01T00:00:00Z",
			"stops": 7
		}
	],
	"schema_version": 1,
	"selected": {
		"aims": [
			"survey"
		],
		"baseline": {
			"checked": 0,
			"first_checked_at": null,
			"is_whole_catalog": false,
			"last_checked_at": null,
			"status": "pending",
			"systems": 7
		},
		"elsewhere": {
			"changes": [
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "system"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body_count"
				},
				{
					"count": 1,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body"
				}
			],
			"observed": {
				"arrivals": 1,
				"belt_clusters": 0,
				"bodies_found": 1,
				"game_undiscovered": 1,
				"game_unmapped": 0,
				"planets": 1,
				"planets_mapped": 0,
				"rings_mapped": 0,
				"stars": 0,
				"systems_honked": 1,
				"systems_surveyed": 0,
				"systems_visited": 1,
				"unclassified": 0
			}
		},
		"ended_at": null,
		"first_stop": "Synthuea North 1",
		"id": "00000000-0000-4000-8000-000000000001",
		"is_active": true,
		"journal": {
			"commander_reset": false,
			"is_behind": true,
			"is_truncated": false,
			"lost_records": 0,
			"may_be_incomplete": true
		},
		"jumps": 5,
		"last_stop": "Synthuea Start",
		"legs": [
			{
				"aim": "survey",
				"bodies": 7,
				"credits": 21376,
				"credits_per_hour": 42752,
				"ended_at": null,
				"footfalls": 0,
				"honked": 3,
				"jumps": 5,
				"light_years": 0.0,
				"mapped": 1,
				"minutes": null,
				"played_seconds": 1800,
				"possible_bonus": null,
				"sample_credits": null,
				"samples": 0,
				"started_at": "2026-01-01T00:00:00Z",
				"stops": {
					"all": 7,
					"done": 2,
					"left_out": 0
				},
				"systems": 5,
				"undiscovered": 5,
				"unmapped": 1,
				"untrodden": 0,
				"unvalued": 0
			}
		],
		"on_plan": {
			"changes": [
				{
					"count": 4,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "system"
				},
				{
					"count": 2,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body_count"
				},
				{
					"count": 6,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body"
				}
			],
			"observed": {
				"arrivals": 4,
				"belt_clusters": 0,
				"bodies_found": 6,
				"game_undiscovered": 4,
				"game_unmapped": 1,
				"planets": 4,
				"planets_mapped": 1,
				"rings_mapped": 0,
				"stars": 2,
				"systems_honked": 2,
				"systems_surveyed": 1,
				"systems_visited": 4,
				"unclassified": 0
			}
		},
		"parts": [
			{
				"ended_at": null,
				"started_at": "2026-01-01T00:00:00Z"
			}
		],
		"place": {
			"address": "90000000401",
			"name": "Synthetic",
			"position_ly": null
		},
		"progress": {
			"done": 2,
			"passed": 1,
			"remaining": 4,
			"skipped": 1,
			"stops": 7
		},
		"started_at": "2026-01-01T00:00:00Z",
		"stops": [
			{
				"address": "90000000101",
				"changes": [
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "system"
					},
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "body_count"
					},
					{
						"count": 3,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "body"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": true,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea North 1",
				"note": "2 bodies missing from the records",
				"observed": {
					"arrivals": 2,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 3,
					"bodies_not_found": 0,
					"body_count": 3,
					"complete": true,
					"first_arrived_at": "2026-01-01T00:10:00Z",
					"game_undiscovered": 2,
					"game_unmapped": 1,
					"last_arrived_at": "2026-01-01T00:20:00Z",
					"may_be_outdated": false,
					"planets": 2,
					"planets_mapped": 1,
					"rings_mapped": 0,
					"stars": 1,
					"systems_honked": 1,
					"systems_surveyed": 1,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					0.0,
					0.0,
					18.0
				],
				"status": "surveyed"
			},
			{
				"address": "90000000102",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": true,
				"is_skipped": true,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea North 2",
				"note": "3 bodies missing from the records",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					0.0,
					0.0,
					36.0
				],
				"status": "planned"
			},
			{
				"address": "90000000201",
				"changes": [
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "system"
					},
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "body_count"
					},
					{
						"count": 3,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "body"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 1",
				"note": "9 bodies missing from the records, 2 planets reported as unmapped",
				"observed": {
					"arrivals": 1,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 3,
					"bodies_not_found": 9,
					"body_count": 12,
					"complete": false,
					"first_arrived_at": "2026-01-01T00:25:00Z",
					"game_undiscovered": 2,
					"game_unmapped": 0,
					"last_arrived_at": "2026-01-01T00:25:00Z",
					"may_be_outdated": false,
					"planets": 2,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 1,
					"systems_honked": 1,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					36.0,
					0.0,
					0.0
				],
				"status": "honked"
			},
			{
				"address": "90000000401",
				"changes": [
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "system"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": true,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "fuel",
				"leg": 0,
				"name": "Synthuea Lantern",
				"note": null,
				"observed": {
					"arrivals": 1,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 0,
					"bodies_not_found": null,
					"body_count": null,
					"complete": null,
					"first_arrived_at": "2026-01-01T00:30:00Z",
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": "2026-01-01T00:30:00Z",
					"may_be_outdated": false,
					"planets": 0,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 0,
					"systems_honked": 0,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					72.0,
					0.0,
					0.0
				],
				"status": "visited"
			},
			{
				"address": "90000000202",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 2",
				"note": "12 bodies missing from the records",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					54.0,
					0.0,
					0.0
				],
				"status": "planned"
			},
			{
				"address": "90000000203",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 3",
				"note": "14 bodies missing from the records",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					90.0,
					0.0,
					0.0
				],
				"status": "planned"
			},
			{
				"address": "90000000001",
				"changes": [
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "system"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "return",
				"leg": 0,
				"name": "Synthuea Start",
				"note": null,
				"observed": {
					"arrivals": 0,
					"began_here": true,
					"belt_clusters": 0,
					"bodies_found": 0,
					"bodies_not_found": null,
					"body_count": null,
					"complete": null,
					"first_arrived_at": null,
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": null,
					"may_be_outdated": false,
					"planets": 0,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 0,
					"systems_honked": 0,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					0.0,
					0.0,
					0.0
				],
				"status": "planned"
			}
		],
		"total": {
			"bodies": 7,
			"credits": 21376,
			"credits_per_hour": 42752,
			"footfalls": 0,
			"honked": 3,
			"jumps": 5,
			"light_years": 0.0,
			"mapped": 1,
			"played_seconds": 1800,
			"possible_bonus": null,
			"sample_credits": null,
			"samples": 0,
			"sold": {
				"credits": null,
				"may_lack_sales": false,
				"sales": 0
			},
			"systems": 5,
			"undiscovered": 5,
			"unmapped": 1,
			"untrodden": 0,
			"unvalued": 0
		},
		"trail_through": "17",
		"unsold": {
			"credits": 21376,
			"last_death_at": null,
			"possible_bonus": null,
			"samples": 0,
			"systems": 3,
			"uncertain_credits": null
		}
	}
};

export const pastExpeditions: ExpeditionsFeed = {
	"caveat": "Your journal records what you observed. Confirmed public additions were missing from a complete catalog check and appeared with report times matching your journal. The catalog does not identify the sender. Mapping stays private here. Plotting a route does not count as a visit. Neither a catalog gap nor a scan proves a first discovery award.",
	"expeditions": [
		{
			"aims": [
				"survey"
			],
			"ended_at": "2026-01-01T00:31:40Z",
			"first_stop": "Synthuea North 1",
			"id": "00000000-0000-4000-8000-000000000001",
			"is_active": false,
			"last_stop": "Synthuea Start",
			"started_at": "2026-01-01T00:00:00Z",
			"stops": 7
		}
	],
	"schema_version": 1,
	"selected": null
};

export const noExpeditions: ExpeditionsFeed = {
	"caveat": "Your journal records what you observed. Confirmed public additions were missing from a complete catalog check and appeared with report times matching your journal. The catalog does not identify the sender. Mapping stays private here. Plotting a route does not count as a visit. Neither a catalog gap nor a scan proves a first discovery award.",
	"expeditions": [],
	"schema_version": 1,
	"selected": null
};

export const changedExpedition: ExpeditionsFeed = {
	"caveat": "Your journal records what you observed. Confirmed public additions were missing from a complete catalog check and appeared with report times matching your journal. The catalog does not identify the sender. Mapping stays private here. Plotting a route does not count as a visit. Neither a catalog gap nor a scan proves a first discovery award.",
	"expeditions": [
		{
			"aims": [
				"payday",
				"first_light"
			],
			"ended_at": null,
			"first_stop": "Synthuea North 1",
			"id": "00000000-0000-4000-8000-000000000002",
			"is_active": true,
			"last_stop": "Synthuea Start",
			"started_at": "2026-01-01T00:00:00Z",
			"stops": 7
		}
	],
	"schema_version": 1,
	"selected": {
		"aims": [
			"payday",
			"first_light"
		],
		"baseline": {
			"checked": 0,
			"first_checked_at": null,
			"is_whole_catalog": false,
			"last_checked_at": null,
			"status": "pending",
			"systems": 7
		},
		"elsewhere": {
			"changes": [
				{
					"count": 4,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "system"
				},
				{
					"count": 3,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body_count"
				},
				{
					"count": 3,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body"
				}
			],
			"observed": {
				"arrivals": 4,
				"belt_clusters": 0,
				"bodies_found": 3,
				"game_undiscovered": 2,
				"game_unmapped": 1,
				"planets": 2,
				"planets_mapped": 1,
				"rings_mapped": 0,
				"stars": 1,
				"systems_honked": 3,
				"systems_surveyed": 0,
				"systems_visited": 4,
				"unclassified": 0
			}
		},
		"ended_at": null,
		"first_stop": "Synthuea North 1",
		"id": "00000000-0000-4000-8000-000000000002",
		"is_active": true,
		"journal": {
			"commander_reset": false,
			"is_behind": false,
			"is_truncated": false,
			"lost_records": 0,
			"may_be_incomplete": false
		},
		"jumps": 6,
		"last_stop": "Synthuea Start",
		"legs": [
			{
				"aim": "payday",
				"bodies": 5,
				"credits": 3568070,
				"credits_per_hour": 3293603,
				"ended_at": "2026-01-01T01:06:40Z",
				"footfalls": 0,
				"honked": 2,
				"jumps": 4,
				"light_years": 87.5,
				"mapped": 3,
				"minutes": null,
				"played_seconds": 3900,
				"possible_bonus": null,
				"sample_credits": null,
				"samples": 0,
				"started_at": "2026-01-01T00:00:00Z",
				"stops": {
					"all": 5,
					"done": 1,
					"left_out": 3
				},
				"systems": 5,
				"undiscovered": 0,
				"unmapped": 0,
				"untrodden": 0,
				"unvalued": 0
			},
			{
				"aim": "first_light",
				"bodies": 3,
				"credits": 9462498,
				"credits_per_hour": 9206754,
				"ended_at": null,
				"footfalls": 1,
				"honked": 3,
				"jumps": 2,
				"light_years": 41.8,
				"mapped": 1,
				"minutes": null,
				"played_seconds": 3700,
				"possible_bonus": 18000000,
				"sample_credits": 4500000,
				"samples": 2,
				"started_at": "2026-01-01T01:06:40Z",
				"stops": {
					"all": 2,
					"done": 0,
					"left_out": 0
				},
				"systems": 3,
				"undiscovered": 2,
				"unmapped": 1,
				"untrodden": 1,
				"unvalued": 1
			}
		],
		"on_plan": {
			"changes": [
				{
					"count": 3,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "system"
				},
				{
					"count": 2,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body_count"
				},
				{
					"count": 5,
					"outcome": "unresolved",
					"reason": "no_baseline",
					"what": "body"
				}
			],
			"observed": {
				"arrivals": 2,
				"belt_clusters": 0,
				"bodies_found": 5,
				"game_undiscovered": 0,
				"game_unmapped": 0,
				"planets": 3,
				"planets_mapped": 3,
				"rings_mapped": 0,
				"stars": 2,
				"systems_honked": 2,
				"systems_surveyed": 1,
				"systems_visited": 3,
				"unclassified": 0
			}
		},
		"parts": [
			{
				"ended_at": null,
				"started_at": "2026-01-01T00:00:00Z"
			}
		],
		"place": {
			"address": "90000000504",
			"name": "Synthuea Bend 4",
			"position_ly": [
				38.0,
				2.0,
				47.0
			]
		},
		"progress": {
			"done": 0,
			"passed": 0,
			"remaining": 2,
			"skipped": 0,
			"stops": 2
		},
		"started_at": "2026-01-01T00:00:00Z",
		"stops": [
			{
				"address": "90000000101",
				"changes": [
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "system"
					},
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "body_count"
					},
					{
						"count": 3,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "body"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": true,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea North 1",
				"note": "2 bodies missing from the records",
				"observed": {
					"arrivals": 1,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 3,
					"bodies_not_found": 0,
					"body_count": 3,
					"complete": true,
					"first_arrived_at": "2026-01-01T00:05:00Z",
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": "2026-01-01T00:05:00Z",
					"may_be_outdated": false,
					"planets": 2,
					"planets_mapped": 2,
					"rings_mapped": 0,
					"stars": 1,
					"systems_honked": 1,
					"systems_surveyed": 1,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					0.0,
					0.0,
					18.0
				],
				"status": "surveyed"
			},
			{
				"address": "90000000102",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": true,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea North 2",
				"note": "3 bodies missing from the records",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					0.0,
					0.0,
					36.0
				],
				"status": "planned"
			},
			{
				"address": "90000000201",
				"changes": [
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "system"
					},
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "body_count"
					},
					{
						"count": 2,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "body"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 1",
				"note": "9 bodies missing from the records, 2 planets reported as unmapped",
				"observed": {
					"arrivals": 1,
					"began_here": false,
					"belt_clusters": 0,
					"bodies_found": 2,
					"bodies_not_found": 10,
					"body_count": 12,
					"complete": false,
					"first_arrived_at": "2026-01-01T00:35:00Z",
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": "2026-01-01T00:35:00Z",
					"may_be_outdated": false,
					"planets": 1,
					"planets_mapped": 1,
					"rings_mapped": 0,
					"stars": 1,
					"systems_honked": 1,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					36.0,
					0.0,
					0.0
				],
				"status": "honked"
			},
			{
				"address": "90000000202",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": true,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 2",
				"note": "12 bodies missing from the records",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					54.0,
					0.0,
					0.0
				],
				"status": "planned"
			},
			{
				"address": "90000000203",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": true,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 0,
				"name": "Synthuea East 3",
				"note": "14 bodies missing from the records",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					90.0,
					0.0,
					0.0
				],
				"status": "planned"
			},
			{
				"address": "90000000505",
				"changes": [],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
				"leg": 1,
				"name": "Synthuea Bend 5",
				"note": "no record of how many bodies there are",
				"observed": null,
				"plotted_at": null,
				"position_ly": [
					22.0,
					-5.0,
					58.0
				],
				"status": "planned"
			},
			{
				"address": "90000000001",
				"changes": [
					{
						"count": 1,
						"outcome": "unresolved",
						"reason": "no_baseline",
						"what": "system"
					}
				],
				"comparison": {
					"before_plot": null,
					"latest": null,
					"start": null
				},
				"is_done": false,
				"is_left_out": false,
				"is_passed": false,
				"is_skipped": false,
				"kind": "return",
				"leg": 1,
				"name": "Synthuea Start",
				"note": null,
				"observed": {
					"arrivals": 0,
					"began_here": true,
					"belt_clusters": 0,
					"bodies_found": 0,
					"bodies_not_found": null,
					"body_count": null,
					"complete": null,
					"first_arrived_at": null,
					"game_undiscovered": 0,
					"game_unmapped": 0,
					"last_arrived_at": null,
					"may_be_outdated": false,
					"planets": 0,
					"planets_mapped": 0,
					"rings_mapped": 0,
					"stars": 0,
					"systems_honked": 0,
					"systems_surveyed": 0,
					"systems_visited": 1,
					"unclassified": 0
				},
				"plotted_at": null,
				"position_ly": [
					0.0,
					0.0,
					0.0
				],
				"status": "planned"
			}
		],
		"total": {
			"bodies": 8,
			"credits": 13030568,
			"credits_per_hour": 6172374,
			"footfalls": 1,
			"honked": 5,
			"jumps": 6,
			"light_years": 129.2,
			"mapped": 4,
			"played_seconds": 7600,
			"possible_bonus": 18000000,
			"sample_credits": 4500000,
			"samples": 2,
			"sold": {
				"credits": null,
				"may_lack_sales": false,
				"sales": 0
			},
			"systems": 7,
			"undiscovered": 2,
			"unmapped": 1,
			"untrodden": 1,
			"unvalued": 1
		},
		"trail_through": "29",
		"unsold": {
			"credits": 13030568,
			"last_death_at": null,
			"possible_bonus": 18000000,
			"samples": 2,
			"systems": 4,
			"uncertain_credits": null
		}
	}
};

export const changedTrail: TrailFeed = {
	"expedition": "00000000-0000-4000-8000-000000000002",
	"first": 0,
	"omitted": 0,
	"schema_version": 1,
	"steps": [
		{
			"address": "90000000001",
			"by": "began",
			"leg": 0,
			"name": "Synthuea Start",
			"position_ly": [
				0.0,
				0.0,
				0.0
			]
		},
		{
			"address": "90000000101",
			"arrived_at": "2026-01-01T00:05:00Z",
			"bodies": 3,
			"body_count": 3,
			"by": "jump",
			"credits": 2584104,
			"honked": 1,
			"leg": 0,
			"mapped": 2,
			"name": "Synthuea North 1",
			"position_ly": [
				0.0,
				0.0,
				18.0
			]
		},
		{
			"address": "90000000501",
			"arrived_at": "2026-01-01T00:33:20Z",
			"by": "jump",
			"leg": 0,
			"name": "Synthuea Bend 1",
			"position_ly": [
				14.0,
				3.0,
				26.0
			]
		},
		{
			"address": "90000000201",
			"arrived_at": "2026-01-01T00:35:00Z",
			"bodies": 2,
			"body_count": 12,
			"by": "jump",
			"credits": 983966,
			"honked": 1,
			"leg": 0,
			"mapped": 1,
			"name": "Synthuea East 1",
			"position_ly": [
				36.0,
				0.0,
				0.0
			]
		},
		{
			"address": "90000000502",
			"arrived_at": "2026-01-01T01:05:00Z",
			"by": "jump",
			"leg": 0,
			"name": "Synthuea Bend 2",
			"position_ly": [
				48.0,
				-4.0,
				14.0
			]
		},
		{
			"address": "90000000502",
			"body_count": 1,
			"by": "began",
			"honked": 1,
			"leg": 1,
			"name": "Synthuea Bend 2",
			"position_ly": [
				48.0,
				-4.0,
				14.0
			]
		},
		{
			"address": "90000000503",
			"arrived_at": "2026-01-01T01:11:40Z",
			"bodies": 2,
			"body_count": 7,
			"by": "jump",
			"credits": 4460202,
			"honked": 1,
			"leg": 1,
			"mapped": 1,
			"name": "Synthuea Bend 3",
			"position_ly": [
				52.0,
				6.0,
				31.0
			],
			"undiscovered": 1,
			"unmapped": 1
		},
		{
			"address": "90000000504",
			"arrived_at": "2026-01-01T01:30:00Z",
			"bodies": 1,
			"body_count": 9,
			"by": "jump",
			"credits": 5002296,
			"footfalls": 1,
			"honked": 1,
			"leg": 1,
			"name": "Synthuea Bend 4",
			"position_ly": [
				38.0,
				2.0,
				47.0
			],
			"possible_bonus": 18000000,
			"sample_credits": 4500000,
			"samples": [
				{
					"credits": 4500000,
					"name": "Synthetic moss",
					"was_logged": false
				},
				{
					"credits": null,
					"name": "Synthetic fungus",
					"was_logged": false
				}
			],
			"undiscovered": 1,
			"untrodden": 1,
			"unvalued": 1
		}
	],
	"through": "29"
};
