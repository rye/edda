// Written by `EDDINGTON_WRITE_DOCS=1 cargo test -p edd-ingest-api --lib expeditions::tests::fixtures`
// from the synthetic trip in edd-ingest-api/src/expeditions/tests/fixtures.rs.
import type { ExpeditionsFeed } from "../src/next/explorer/expedition/progress";

export const activeExpedition: ExpeditionsFeed = {
	"caveat": "Your journal says what you observed. A public addition is confirmed only if the catalog lacked it shortly before and the public report that brought it has the time of your own event; whether you mapped a body is never published. Plotting a route is no visit. A system or body that was missing from the catalog, or that the game called undiscovered when you scanned it, is no award of a first discovery.",
	"expeditions": [
		{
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": true,
				"is_skipped": true,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "fuel",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "return",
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
		]
	}
};

export const finishedExpedition: ExpeditionsFeed = {
	"caveat": "Your journal says what you observed. A public addition is confirmed only if the catalog lacked it shortly before and the public report that brought it has the time of your own event; whether you mapped a body is never published. Plotting a route is no visit. A system or body that was missing from the catalog, or that the game called undiscovered when you scanned it, is no award of a first discovery.",
	"expeditions": [
		{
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": true,
				"is_skipped": true,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "fuel",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "return",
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
		]
	}
};

export const uncheckedExpedition: ExpeditionsFeed = {
	"caveat": "Your journal says what you observed. A public addition is confirmed only if the catalog lacked it shortly before and the public report that brought it has the time of your own event; whether you mapped a body is never published. Plotting a route is no visit. A system or body that was missing from the catalog, or that the game called undiscovered when you scanned it, is no award of a first discovery.",
	"expeditions": [
		{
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": true,
				"is_skipped": true,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "fuel",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "lead",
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
				"is_passed": false,
				"is_skipped": false,
				"kind": "return",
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
		]
	}
};

export const pastExpeditions: ExpeditionsFeed = {
	"caveat": "Your journal says what you observed. A public addition is confirmed only if the catalog lacked it shortly before and the public report that brought it has the time of your own event; whether you mapped a body is never published. Plotting a route is no visit. A system or body that was missing from the catalog, or that the game called undiscovered when you scanned it, is no award of a first discovery.",
	"expeditions": [
		{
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
	"caveat": "Your journal says what you observed. A public addition is confirmed only if the catalog lacked it shortly before and the public report that brought it has the time of your own event; whether you mapped a body is never published. Plotting a route is no visit. A system or body that was missing from the catalog, or that the game called undiscovered when you scanned it, is no award of a first discovery.",
	"expeditions": [],
	"schema_version": 1,
	"selected": null
};
