// Written by `EDDINGTON_WRITE_DOCS=1 cargo test -p edd-ingest-api --lib commander_fixtures`
// from the synthetic journals in edd-ingest-api/src/commander_fixtures_tests.rs.
import type { CommanderReads } from "../src/next/commander-api";

export const richCommander: CommanderReads = {
	"bodyContext": {
		"caveats": [
			"Signal counts are not named POIs or surface coordinates; contents and legality are unknown.",
			"Footfall flags are observations, not guarantees of an unvisited body."
		],
		"current_body": {
			"basis": "approach",
			"body_id": 1,
			"body_name": "Synthetic Verge 1",
			"dossier": {
				"body_id": 1,
				"body_name": "Synthetic Verge 1",
				"identity": {
					"body_id": "1",
					"system_address": "1002",
					"version": 1
				},
				"name_evidence": {
					"event_kind": "ApproachBody",
					"observation": {
						"event_kind": "ApproachBody",
						"observed_at": "2026-01-02T08:38:00Z",
						"receipt_age_seconds": 12115,
						"receipt_age_status": "known",
						"received_at_unix": 1767343085,
						"sequence": "38",
						"source": "private_journal",
						"source_age_seconds": 12120,
						"source_age_status": "known",
						"source_time_status": "reported",
						"stale": null,
						"version": 1
					},
					"observed_at": "2026-01-02T08:38:00Z",
					"sequence": 38,
					"source": "private_journal",
					"source_time_status": "reported"
				},
				"scan": {
					"atmosphere_type": "CarbonDioxide",
					"distance_from_arrival_ls": 310.5,
					"evidence": {
						"event_kind": "Scan",
						"observation": {
							"event_kind": "Scan",
							"observed_at": "2026-01-02T08:32:00Z",
							"receipt_age_seconds": 12475,
							"receipt_age_status": "known",
							"received_at_unix": 1767342725,
							"sequence": "32",
							"source": "private_journal",
							"source_age_seconds": 12480,
							"source_age_status": "known",
							"source_time_status": "reported",
							"stale": null,
							"version": 1
						},
						"observed_at": "2026-01-02T08:32:00Z",
						"sequence": 32,
						"source": "private_journal",
						"source_time_status": "reported"
					},
					"landable": true,
					"planet_class": "High metal content body",
					"star_type": null,
					"temperature_k": 188.5,
					"was_discovered": false,
					"was_footfalled": false,
					"was_mapped": false
				},
				"signal_reports": [
					{
						"evidence": {
							"event_kind": "SAASignalsFound",
							"observation": {
								"event_kind": "SAASignalsFound",
								"observed_at": "2026-01-02T08:37:00Z",
								"receipt_age_seconds": 12175,
								"receipt_age_status": "known",
								"received_at_unix": 1767343025,
								"sequence": "37",
								"source": "private_journal",
								"source_age_seconds": 12180,
								"source_age_status": "known",
								"source_time_status": "reported",
								"stale": null,
								"version": 1
							},
							"observed_at": "2026-01-02T08:37:00Z",
							"sequence": 37,
							"source": "private_journal",
							"source_time_status": "reported"
						},
						"signals": [
							{
								"canonical_type": "$SAA_SignalType_Biological;",
								"category": "biological",
								"count": 2,
								"display_name": "Biological"
							}
						],
						"truncated": false
					}
				]
			},
			"evidence": {
				"event_kind": "ApproachBody",
				"observation": {
					"event_kind": "ApproachBody",
					"observed_at": "2026-01-02T08:38:00Z",
					"receipt_age_seconds": 12115,
					"receipt_age_status": "known",
					"received_at_unix": 1767343085,
					"sequence": "38",
					"source": "private_journal",
					"source_age_seconds": 12120,
					"source_age_status": "known",
					"source_time_status": "reported",
					"stale": null,
					"version": 1
				},
				"observed_at": "2026-01-02T08:38:00Z",
				"sequence": 38,
				"source": "private_journal",
				"source_time_status": "reported"
			},
			"identity": {
				"body_id": "1",
				"system_address": "1002",
				"version": 1
			}
		},
		"freshness_policy": null,
		"identity_encoding": "Use scoped identity version1 decimal strings; numeric body_id fields are compatibility-only.",
		"journal_coverage": {
			"bodies_retained": 4,
			"complete": false,
			"max_bodies": 128,
			"scope": "current_confirmed_system",
			"truncated": false
		},
		"last_scanned_body": {
			"basis": "scanned",
			"body_id": 3,
			"body_name": "Synthetic Verge 3",
			"dossier": {
				"body_id": 3,
				"body_name": "Synthetic Verge 3",
				"identity": {
					"body_id": "3",
					"system_address": "1002",
					"version": 1
				},
				"name_evidence": {
					"event_kind": "Scan",
					"observation": {
						"event_kind": "Scan",
						"observed_at": "2026-01-02T08:35:00Z",
						"receipt_age_seconds": 12295,
						"receipt_age_status": "known",
						"received_at_unix": 1767342905,
						"sequence": "35",
						"source": "private_journal",
						"source_age_seconds": 12300,
						"source_age_status": "known",
						"source_time_status": "reported",
						"stale": null,
						"version": 1
					},
					"observed_at": "2026-01-02T08:35:00Z",
					"sequence": 35,
					"source": "private_journal",
					"source_time_status": "reported"
				},
				"scan": {
					"atmosphere_type": "Ammonia",
					"distance_from_arrival_ls": 1450.0,
					"evidence": {
						"event_kind": "Scan",
						"observation": {
							"event_kind": "Scan",
							"observed_at": "2026-01-02T08:35:00Z",
							"receipt_age_seconds": 12295,
							"receipt_age_status": "known",
							"received_at_unix": 1767342905,
							"sequence": "35",
							"source": "private_journal",
							"source_age_seconds": 12300,
							"source_age_status": "known",
							"source_time_status": "reported",
							"stale": null,
							"version": 1
						},
						"observed_at": "2026-01-02T08:35:00Z",
						"sequence": 35,
						"source": "private_journal",
						"source_time_status": "reported"
					},
					"landable": true,
					"planet_class": "Rocky body",
					"star_type": null,
					"temperature_k": 171.0,
					"was_discovered": false,
					"was_footfalled": false,
					"was_mapped": false
				},
				"signal_reports": [
					{
						"evidence": {
							"event_kind": "FSSBodySignals",
							"observation": {
								"event_kind": "FSSBodySignals",
								"observed_at": "2026-01-02T08:34:00Z",
								"receipt_age_seconds": 12355,
								"receipt_age_status": "known",
								"received_at_unix": 1767342845,
								"sequence": "34",
								"source": "private_journal",
								"source_age_seconds": 12360,
								"source_age_status": "known",
								"source_time_status": "reported",
								"stale": null,
								"version": 1
							},
							"observed_at": "2026-01-02T08:34:00Z",
							"sequence": 34,
							"source": "private_journal",
							"source_time_status": "reported"
						},
						"signals": [
							{
								"canonical_type": "$SAA_SignalType_Biological;",
								"category": "biological",
								"count": 3,
								"display_name": "Biological"
							}
						],
						"truncated": false
					}
				]
			},
			"evidence": {
				"event_kind": "Scan",
				"observation": {
					"event_kind": "Scan",
					"observed_at": "2026-01-02T08:35:00Z",
					"receipt_age_seconds": 12295,
					"receipt_age_status": "known",
					"received_at_unix": 1767342905,
					"sequence": "35",
					"source": "private_journal",
					"source_age_seconds": 12300,
					"source_age_status": "known",
					"source_time_status": "reported",
					"stale": null,
					"version": 1
				},
				"observed_at": "2026-01-02T08:35:00Z",
				"sequence": 35,
				"source": "private_journal",
				"source_time_status": "reported"
			},
			"identity": {
				"body_id": "3",
				"system_address": "1002",
				"version": 1
			}
		},
		"processed_through": 40,
		"public_catalog": {
			"reason": "not implemented in this endpoint",
			"status": "unavailable"
		},
		"receipt_evidence": "Receipt times belong to each retained evidence event; missing legacy receipts remain unknown. Receipt time does not establish source freshness.",
		"received_through": 40,
		"schema_version": 2,
		"selected_target": {
			"reason": "UI selection is not observed by supported journal events",
			"status": "unsupported"
		},
		"stale": null,
		"system": {
			"evidence": {
				"event_kind": "FSDJump",
				"observation": {
					"event_kind": "FSDJump",
					"observed_at": "2026-01-02T08:29:00Z",
					"receipt_age_seconds": 12655,
					"receipt_age_status": "known",
					"received_at_unix": 1767342545,
					"sequence": "29",
					"source": "private_journal",
					"source_age_seconds": 12660,
					"source_age_status": "known",
					"source_time_status": "reported",
					"stale": null,
					"version": 1
				},
				"observed_at": "2026-01-02T08:29:00Z",
				"sequence": 29,
				"source": "private_journal",
				"source_time_status": "reported"
			},
			"system_address": "1002",
			"system_name": "Synthetic Verge"
		},
		"transport_gap": false
	},
	"cargo": {
		"caveat": "The hold as the game last wrote it to Cargo.json. vessel is the game's word: while it is SRV, the file lists the SRV's cargo and says nothing about the ship's. items null is unknown; an empty list is an empty hold. A commodity has one row for each mission it belongs to. category is null for a commodity that the catalog lacks. written_at is the game's time.",
		"file": {
			"captured_at_unix": 7,
			"received_at_unix": 9,
			"status": "captured",
			"written_at": "2026-01-02T08:30:00Z"
		},
		"items": [
			{
				"category": "Legal Drugs",
				"count": 16,
				"mission_id": "9002",
				"name": "Beer",
				"stolen": 0,
				"symbol": "beer"
			},
			{
				"category": "Metals",
				"count": 5,
				"mission_id": null,
				"name": "Gold",
				"stolen": 2,
				"symbol": "gold"
			}
		],
		"schema_version": 1,
		"total_count": 21,
		"unreadable_rows": 0,
		"vessel": "Ship"
	},
	"communityGoals": {
		"as_of": "2026-01-02T12:00:00Z",
		"caveat": "Joined goals are ordered by deadline (expiry), soonest first. Their numbers are as old as listed.observed_at, the CommunityGoal that gave them, because other players keep contributing. null is unknown, not zero: a joined goal has null numbers until the next CommunityGoal, and tier_reached and bonus are null in a listed goal that has reached no tier. past_deadline compares expiry with as_of, the server's clock. status not_listed means that a later list left the goal out without a captured discard or reward. reward is the latest CommunityGoalReward; null means none was captured. For not_listed goals, end_may_be_missed warns of a possible lost payout or discard even after membership is current. Read coverage first: may_be_outdated means that a lost, unreadable or malformed record may have changed a goal, until the next readable CommunityGoal.",
		"coverage": {
			"may_be_outdated": false,
			"omitted": {
				"ended_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"transport_gap": false
		},
		"ended": [
			{
				"bonus": null,
				"cgid": "802",
				"contributors": 300,
				"current_total": 77000,
				"end_may_be_missed": false,
				"ended": {
					"event": "CommunityGoalReward",
					"observed_at": "2026-01-02T08:25:00Z",
					"sequence": "25"
				},
				"expiry": "2026-01-02T10:00:00Z",
				"is_complete": true,
				"joined": null,
				"listed": {
					"event": "CommunityGoal",
					"observed_at": "2026-01-02T08:17:00Z",
					"sequence": "17"
				},
				"market": "Trial Dock",
				"past_deadline": true,
				"percentile_band": 100,
				"player_contribution": 0,
				"player_in_top_rank": null,
				"reward": 150000,
				"status": "rewarded",
				"system": "Fixture Reach",
				"tier_reached": null,
				"title": "Example Defense Drive",
				"top_rank_size": null,
				"top_tier": null,
				"unreadable_fields": []
			}
		],
		"joined": [
			{
				"bonus": 400000,
				"cgid": "801",
				"contributors": 2100,
				"current_total": 1250000,
				"end_may_be_missed": false,
				"ended": null,
				"expiry": "2026-01-08T06:00:00Z",
				"is_complete": false,
				"joined": null,
				"listed": {
					"event": "CommunityGoal",
					"observed_at": "2026-01-02T08:17:00Z",
					"sequence": "17"
				},
				"market": "Sample Port",
				"past_deadline": false,
				"percentile_band": 25,
				"player_contribution": 640,
				"player_in_top_rank": false,
				"reward": null,
				"status": "joined",
				"system": "Example Prime",
				"tier_reached": "Tier 2",
				"title": "Example Haulage Appeal",
				"top_rank_size": 10,
				"top_tier": {
					"bonus": "A synthetic decal",
					"name": "Tier 6"
				},
				"unreadable_fields": []
			}
		],
		"last_list": {
			"event": "CommunityGoal",
			"observed_at": "2026-01-02T08:17:00Z",
			"sequence": "17"
		},
		"limits": {
			"ended_goals": 32,
			"joined_goals": 16,
			"text_bytes": 256
		},
		"schema_version": 1
	},
	"context": {
		"confirmed_location": {
			"observation": {
				"event_kind": null,
				"observed_at": "2026-01-02T08:29:00Z",
				"receipt_age_seconds": 12655,
				"receipt_age_status": "known",
				"received_at_unix": 1767342545,
				"sequence": "29",
				"source": "private_journal",
				"source_age_seconds": 12660,
				"source_age_status": "known",
				"source_time_status": "reported",
				"stale": null,
				"version": 1
			},
			"observed_at": "2026-01-02T08:29:00Z",
			"received_at_unix": 1767342545,
			"sequence": 29,
			"source_time_status": "reported",
			"star_pos_ly": [
				25.0,
				-8.5,
				41.75
			],
			"system_address": "1002",
			"system_name": "Synthetic Verge"
		},
		"freshness_policy": null,
		"location_confidence": "last_confirmed_observation",
		"malformed_events": 0,
		"parser_version": 5,
		"processed_through": 40,
		"received_through": 40,
		"schema_version": 2,
		"stale": null,
		"transport_gap": false,
		"unknown_events": 0,
		"warnings": []
	},
	"endedMissions": {
		"caveat": "Expiry is compared with as_of, the server's clock. An expired mission stays open until the journal ends it or a later list leaves it out. With accepted null, every other null detail is unknown, not absent. The journal doesn't count kills or other progress, except cargo at a mission depot.",
		"coverage": {
			"missions_may_be_outdated": false,
			"omitted": {
				"invalid_events": 0,
				"older_ended_missions": 0,
				"open_missions": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"ended_missions": 256,
			"open_missions": 256,
			"page_rows": 50
		},
		"missions": {
			"as_of": "2026-01-02T12:00:00Z",
			"ended": 2,
			"expired": 1,
			"last_listed": {
				"event": "Missions",
				"observed_at": "2026-01-02T08:13:00Z",
				"sequence": "13"
			},
			"offered_reward": {
				"credits": 310000,
				"missions_without_stated_reward": 1
			},
			"open": 3
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"accepted": {
						"event": "MissionAccepted",
						"observed_at": "2026-01-02T08:22:00Z",
						"sequence": "22"
					},
					"cargo": null,
					"cargo_progress": null,
					"destination": null,
					"donated": null,
					"donation": null,
					"ended": {
						"event": "MissionFailed",
						"observed_at": "2026-01-02T08:23:00Z",
						"sequence": "23"
					},
					"expires_at": "2026-01-04T08:00:00Z",
					"faction": "Fixture Travel",
					"fine": 20000,
					"influence": null,
					"kind": "Mission_Rescue",
					"listed_as": null,
					"mission_id": "9005",
					"outcome": "failed",
					"passenger_mission": null,
					"passengers": null,
					"redirected": null,
					"reputation": null,
					"reward": 500000,
					"reward_paid": null,
					"target": null,
					"title": "Rescue a sample crew",
					"unreadable_fields": [],
					"wing": null
				},
				{
					"accepted": {
						"event": "MissionAccepted",
						"observed_at": "2026-01-02T08:20:00Z",
						"sequence": "20"
					},
					"cargo": null,
					"cargo_progress": null,
					"destination": {
						"settlement_name": null,
						"star_systems": [
							"Fixture Reach"
						],
						"station_name": null
					},
					"donated": null,
					"donation": null,
					"ended": {
						"event": "MissionCompleted",
						"observed_at": "2026-01-02T08:21:00Z",
						"sequence": "21"
					},
					"expires_at": "2026-01-06T08:00:00Z",
					"faction": "Fixture Travel",
					"fine": null,
					"influence": null,
					"kind": "Mission_Sightseeing",
					"listed_as": null,
					"mission_id": "9004",
					"outcome": "completed",
					"passenger_mission": true,
					"passengers": {
						"count": 4,
						"type": "Tourist",
						"vips": true,
						"wanted": false
					},
					"redirected": null,
					"reputation": null,
					"reward": 1100000,
					"reward_paid": 1100000,
					"target": null,
					"title": "Tour for sample visitors",
					"unreadable_fields": [],
					"wing": null
				}
			],
			"total": 2,
			"view": "ended"
		},
		"schema_version": 1
	},
	"engineers": {
		"caveat": "progress is the game's word: Known, Invited, Acquainted, Unlocked or Barred. null is unknown, not a refusal. grade is the grade this engineer gives access to, and next_grade_percent the way to the next one; null is unknown or not stated, not zero. The game lists engineers at game start and one engineer after a change. An engineer that is missing here was not named by the game: that is no stated progress, not a statement that the engineer is undiscovered. last_listed null means that no full list was captured.",
		"coverage": {
			"may_be_outdated": false,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"transport_gap": false
		},
		"engineers": [
			{
				"engineer_id": 3,
				"grade": null,
				"name": "Distant Expert",
				"next_grade_percent": null,
				"progress": "Known",
				"source": {
					"event": "EngineerProgress",
					"observed_at": "2026-01-02T08:08:00Z",
					"sequence": "8"
				},
				"unreadable_fields": []
			},
			{
				"engineer_id": 1,
				"grade": 4,
				"name": "Sample Engineer",
				"next_grade_percent": 35,
				"progress": "Unlocked",
				"source": {
					"event": "EngineerProgress",
					"observed_at": "2026-01-02T08:08:00Z",
					"sequence": "8"
				},
				"unreadable_fields": []
			},
			{
				"engineer_id": 2,
				"grade": null,
				"name": "Trial Tuner",
				"next_grade_percent": null,
				"progress": "Invited",
				"source": {
					"event": "EngineerProgress",
					"observed_at": "2026-01-02T08:08:00Z",
					"sequence": "8"
				},
				"unreadable_fields": []
			}
		],
		"last_listed": {
			"event": "EngineerProgress",
			"observed_at": "2026-01-02T08:08:00Z",
			"sequence": "8"
		},
		"limits": {
			"engineers": 256
		},
		"schema_version": 1
	},
	"factions": {
		"caveat": "The game reports this reputation only when the commander arrives in a system, for the factions there. Each value is as old as its reported event: it can have changed since, and no event says so. A faction that is missing has an unknown reputation, not a neutral one. reputation is on the game's scale of -100 to +100, and standing is the game's word for it. changed is the first report with this value; a value lost from the bounded index starts again. Rows have the latest change first.",
		"coverage": {
			"omitted": {
				"factions_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"reports_may_be_missing": false,
			"transport_gap": false
		},
		"limits": {
			"factions": 20000,
			"page_rows": 100
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"changed": {
						"event": "Location",
						"observed_at": "2026-01-02T08:11:00Z",
						"sequence": "11"
					},
					"faction": "Example Cooperative",
					"reported": {
						"event": "Location",
						"observed_at": "2026-01-02T08:11:00Z",
						"sequence": "11"
					},
					"reputation": 74.25,
					"standing": "friendly",
					"star_system": "Example Prime"
				},
				{
					"changed": {
						"event": "Location",
						"observed_at": "2026-01-02T08:11:00Z",
						"sequence": "11"
					},
					"faction": "Fixture Travel",
					"reported": {
						"event": "Location",
						"observed_at": "2026-01-02T08:11:00Z",
						"sequence": "11"
					},
					"reputation": 0.0,
					"standing": "neutral",
					"star_system": "Example Prime"
				},
				{
					"changed": {
						"event": "Location",
						"observed_at": "2026-01-02T08:11:00Z",
						"sequence": "11"
					},
					"faction": "Synthetic Raiders",
					"reported": {
						"event": "Location",
						"observed_at": "2026-01-02T08:11:00Z",
						"sequence": "11"
					},
					"reputation": -41.0,
					"standing": "unfriendly",
					"star_system": "Example Prime"
				}
			],
			"total": 3,
			"view": "factions"
		},
		"schema_version": 1
	},
	"fittedModules": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"ships_may_be_outdated": false,
			"stored_modules_may_be_outdated": false,
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"ammo_in_clip": null,
					"ammo_in_hopper": null,
					"engineering": null,
					"health": 1.0,
					"item": "python_armour_grade1",
					"module": {
						"category": "standard",
						"class": 1,
						"mount": null,
						"name": "Lightweight Alloy",
						"rating": "I"
					},
					"on": true,
					"priority": 1,
					"slot": "Armour",
					"slot_kind": "core",
					"slot_size": null,
					"value": null
				},
				{
					"ammo_in_clip": null,
					"ammo_in_hopper": null,
					"engineering": null,
					"health": 1.0,
					"item": "int_cargorack_size5_class1",
					"module": {
						"category": "internal",
						"class": 5,
						"mount": null,
						"name": "Cargo Rack",
						"rating": "E"
					},
					"on": true,
					"priority": 1,
					"slot": "Slot01_Size6",
					"slot_kind": "optional",
					"slot_size": 6,
					"value": 111566
				},
				{
					"ammo_in_clip": null,
					"ammo_in_hopper": null,
					"engineering": null,
					"health": 1.0,
					"item": "synthetic_unlisted_booster",
					"module": null,
					"on": true,
					"priority": 0,
					"slot": "TinyHardpoint1",
					"slot_kind": "utility",
					"slot_size": 0,
					"value": null
				},
				{
					"ammo_in_clip": null,
					"ammo_in_hopper": null,
					"engineering": {
						"blueprint_name": "PowerPlant_Boosted",
						"engineer": "Sample Engineer",
						"experimental_effect": "special_powerplant_highcharge",
						"experimental_effect_name": "Monstered",
						"level": 3,
						"quality": 0.75
					},
					"health": 1.0,
					"item": "int_powerplant_size6_class5",
					"module": {
						"category": "standard",
						"class": 6,
						"mount": null,
						"name": "Power Plant",
						"rating": "A"
					},
					"on": true,
					"priority": 1,
					"slot": "PowerPlant",
					"slot_kind": "core",
					"slot_size": null,
					"value": 13000000
				},
				{
					"ammo_in_clip": null,
					"ammo_in_hopper": null,
					"engineering": null,
					"health": 0.94,
					"item": "int_engine_size6_class5",
					"module": {
						"category": "standard",
						"class": 6,
						"mount": null,
						"name": "Thrusters",
						"rating": "A"
					},
					"on": true,
					"priority": 0,
					"slot": "MainEngines",
					"slot_kind": "core",
					"slot_size": null,
					"value": 13000000
				},
				{
					"ammo_in_clip": 1,
					"ammo_in_hopper": 0,
					"engineering": null,
					"health": 1.0,
					"item": "hpt_beamlaser_gimbal_medium",
					"module": {
						"category": "hardpoint",
						"class": 2,
						"mount": "gimballed",
						"name": "Beam Laser",
						"rating": "D"
					},
					"on": false,
					"priority": 2,
					"slot": "MediumHardpoint1",
					"slot_kind": "hardpoint",
					"slot_size": 2,
					"value": null
				}
			],
			"total": 6,
			"view": "modules"
		},
		"schema_version": 1,
		"ship": {
			"active": true,
			"ident": "EX-07P",
			"last_listing": null,
			"loadout": {
				"cargo_capacity": 192,
				"changed_since": null,
				"fuel_capacity_main": 32.0,
				"fuel_capacity_reserve": 0.83,
				"hull_health": 0.98,
				"hull_value": 55000000,
				"max_jump_range_ly": 24.75,
				"may_be_outdated": false,
				"module_count": 6,
				"modules_value": 70000000,
				"rebuy": 6250000,
				"source": {
					"event": "Loadout",
					"observed_at": "2026-01-02T08:14:00Z",
					"sequence": "14"
				},
				"unladen_mass": 540.5
			},
			"name": "Fixture Runner",
			"name_source": {
				"event": "Loadout",
				"observed_at": "2026-01-02T08:14:00Z",
				"sequence": "14"
			},
			"place": {
				"arrival_due_at": null,
				"kind": "flown",
				"market_id": null,
				"source": {
					"event": "FSDJump",
					"observed_at": "2026-01-02T08:29:00Z",
					"sequence": "29"
				},
				"star_system": "Synthetic Verge",
				"station_name": null,
				"system_source": null,
				"transfer_price": null,
				"transfer_time_seconds": null
			},
			"possibly_lost": null,
			"ship_id": "7",
			"ship_type": "python",
			"ship_type_name": null
		},
		"ships": {
			"active_ship_id": "7",
			"active_source": {
				"event": "Loadout",
				"observed_at": "2026-01-02T08:14:00Z",
				"sequence": "14"
			},
			"former_total": 0,
			"last_listed": {
				"market_id": "5001",
				"source": {
					"event": "StoredShips",
					"observed_at": "2026-01-02T08:15:00Z",
					"sequence": "15"
				},
				"star_system": "Example Prime",
				"station_name": "Sample Port"
			},
			"total": 3
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": {
				"market_id": "5001",
				"source": {
					"event": "StoredModules",
					"observed_at": "2026-01-02T08:16:00Z",
					"sequence": "16"
				},
				"star_system": "Example Prime",
				"station_name": "Sample Port"
			},
			"total": 2
		}
	},
	"inventory": {
		"category_complete": {
			"Encoded": true,
			"Manufactured": true,
			"Raw": true
		},
		"category_status": {
			"Encoded": {
				"complete": true,
				"confidence": "complete_applied_prefix",
				"evidence": {
					"event_kind": "Materials",
					"observed_at": "2026-01-02T08:04:00Z",
					"received_at_unix": 1767341045,
					"sequence": "4",
					"source": "private_journal",
					"version": 1
				},
				"receipt_age_seconds": 14155,
				"receipt_age_status": "known",
				"source_age_seconds": 14160,
				"source_age_status": "known",
				"stale": null
			},
			"Manufactured": {
				"complete": true,
				"confidence": "complete_applied_prefix",
				"evidence": {
					"event_kind": "Materials",
					"observed_at": "2026-01-02T08:04:00Z",
					"received_at_unix": 1767341045,
					"sequence": "4",
					"source": "private_journal",
					"version": 1
				},
				"receipt_age_seconds": 14155,
				"receipt_age_status": "known",
				"source_age_seconds": 14160,
				"source_age_status": "known",
				"stale": null
			},
			"Raw": {
				"complete": true,
				"confidence": "complete_applied_prefix",
				"evidence": {
					"event_kind": "Materials",
					"observed_at": "2026-01-02T08:04:00Z",
					"received_at_unix": 1767341045,
					"sequence": "4",
					"source": "private_journal",
					"version": 1
				},
				"receipt_age_seconds": 14155,
				"receipt_age_status": "known",
				"source_age_seconds": 14160,
				"source_age_status": "known",
				"stale": null
			}
		},
		"freshness_policy": null,
		"interpretation": "Confidence describes counts in the applied journal prefix. Category evidence is its latest understood inventory event. Missing evidence/source time stays unknown; receipt time is not source freshness. No stale threshold is configured.",
		"materials": {
			"Encoded": {
				"dataminedwake": 18,
				"disruptedwakeechoes": 250
			},
			"Manufactured": {
				"compactcomposites": 41,
				"fedcorecomposites": 100,
				"guardian_powercell": 12,
				"synthetic_new_part": 3
			},
			"Raw": {
				"carbon": 300,
				"iron": 124,
				"polonium": 7,
				"zinc": 0
			}
		},
		"observed_at": "2026-01-02T08:04:00Z",
		"observed_at_scope": "latest_inventory_event_across_categories_legacy_field",
		"processed_through": "40",
		"received_through": "40",
		"schema_version": 2,
		"stale": null,
		"transport_gap": false,
		"warnings": []
	},
	"openMissions": {
		"caveat": "Expiry is compared with as_of, the server's clock. An expired mission stays open until the journal ends it or a later list leaves it out. With accepted null, every other null detail is unknown, not absent. The journal doesn't count kills or other progress, except cargo at a mission depot.",
		"coverage": {
			"missions_may_be_outdated": false,
			"omitted": {
				"invalid_events": 0,
				"older_ended_missions": 0,
				"open_missions": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"ended_missions": 256,
			"open_missions": 256,
			"page_rows": 50
		},
		"missions": {
			"as_of": "2026-01-02T12:00:00Z",
			"ended": 2,
			"expired": 1,
			"last_listed": {
				"event": "Missions",
				"observed_at": "2026-01-02T08:13:00Z",
				"sequence": "13"
			},
			"offered_reward": {
				"credits": 310000,
				"missions_without_stated_reward": 1
			},
			"open": 3
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"accepted": {
						"event": "MissionAccepted",
						"observed_at": "2026-01-02T08:18:00Z",
						"sequence": "18"
					},
					"cargo": {
						"commodity": "beer",
						"commodity_name": "Beer",
						"count": 40
					},
					"cargo_progress": {
						"commodity": "beer",
						"commodity_name": null,
						"items_collected": 16,
						"items_delivered": 0,
						"items_remaining": 40,
						"items_total": 40,
						"source": {
							"event": "CargoDepot",
							"observed_at": "2026-01-02T08:24:00Z",
							"sequence": "24"
						},
						"update_type": "Collect"
					},
					"destination": {
						"settlement_name": null,
						"star_systems": [
							"Fixture Reach"
						],
						"station_name": "Trial Dock"
					},
					"donation": null,
					"expired": false,
					"expires_at": "2026-01-03T08:00:00Z",
					"faction": "Example Cooperative",
					"influence": "++",
					"kind": "Mission_Delivery",
					"listed_as": null,
					"may_be_outdated": false,
					"mission_id": "9002",
					"passenger_mission": null,
					"passengers": null,
					"redirected": null,
					"reputation": "+",
					"reward": 310000,
					"target": null,
					"title": "Deliver 40 units of Beer",
					"unreadable_fields": [],
					"wing": false
				},
				{
					"accepted": null,
					"cargo": null,
					"cargo_progress": null,
					"destination": null,
					"donation": null,
					"expired": false,
					"expires_at": "2026-01-03T08:13:00Z",
					"faction": null,
					"influence": null,
					"kind": "Mission_Courier",
					"listed_as": "active",
					"may_be_outdated": false,
					"mission_id": "9001",
					"passenger_mission": false,
					"passengers": null,
					"redirected": null,
					"reputation": null,
					"reward": null,
					"target": null,
					"title": null,
					"unreadable_fields": [],
					"wing": null
				},
				{
					"accepted": {
						"event": "MissionAccepted",
						"observed_at": "2026-01-02T08:19:00Z",
						"sequence": "19"
					},
					"cargo": null,
					"cargo_progress": null,
					"destination": null,
					"donation": null,
					"expired": true,
					"expires_at": "2026-01-02T10:30:00Z",
					"faction": "Example Cooperative",
					"influence": "+",
					"kind": "Mission_Massacre",
					"listed_as": null,
					"may_be_outdated": false,
					"mission_id": "9003",
					"passenger_mission": null,
					"passengers": null,
					"redirected": null,
					"reputation": "++",
					"reward": 2400000,
					"target": {
						"faction": "Synthetic Raiders",
						"kill_count": 9,
						"name": null,
						"type": "Pirates"
					},
					"title": "Kill Synthetic Raiders",
					"unreadable_fields": [],
					"wing": true
				}
			],
			"total": 3,
			"view": "open"
		},
		"schema_version": 1
	},
	"opportunities": {
		"caveat": "Private journal-derived suggestions, not guaranteed species, yields, bonuses or first footfall. Missing footfall flags remain unknown; reported absence is unreliable in populated systems.",
		"opportunities": [
			{
				"biological_signals": 3,
				"biology_observed_at": "2026-01-02T08:34:00Z",
				"body_id": 3,
				"body_name": "Synthetic Verge 3",
				"evidence_change_observed_at": "2026-01-02T08:35:00Z",
				"evidence_change_sequence": 35,
				"evidence_key": "4135f93087f0a474831a02c8bd9dc0d9c5bee73c6fca35e700158c8fe334111e",
				"explanation": "Journal reports a landable body with biological signals, and no recorded DSS completion by this commander. Species, yield and bonuses are not established.",
				"footfall_observed_at": "2026-01-02T08:35:00Z",
				"footfall_status": "reported_absent",
				"id": "bio-dss:v1:1002:3",
				"landable_observed_at": "2026-01-02T08:35:00Z",
				"observed_at": "2026-01-02T08:35:00Z",
				"reason_codes": [
					"LANDABLE",
					"BIOLOGICAL_SIGNALS_REPORTED",
					"NOT_MAPPED_AT_OBSERVATION",
					"FOOTFALL_REPORTED_ABSENT"
				],
				"rule_version": 1,
				"source_sequence": 35,
				"speech_text": "Exploration opportunity. Synthetic Verge 3 has 3 biological signals. Consider a detailed surface scan. A prior scan reported no footfall.",
				"system_address": "1002",
				"was_mapped": false
			}
		],
		"processed_through": 40,
		"rule_version": 1,
		"speech_delivery": "external_client",
		"speech_enabled": false,
		"system_address": "1002",
		"transport_gap": false
	},
	"powerplay": {
		"caveat": "status is unknown until a Powerplay statement, join, defection, departure or merit or rank event; the read never infers a pledge from a missing statement. Each fact has the event, sequence and game time that stated it: rank, merits and time_pledged_seconds are as old as their source, and time_pledged_seconds is only written by the Powerplay statement at game start. null is unknown, not zero: a join or defection starts a pledge whose rank, merits and time are null until stated. PowerplayMerits names no activity, so gains give merits by time and the system the commander was in when it was recorded, never the activity that earned them; system is null when unknown or when a record was missed since the commander arrived. Each stated total (Powerplay or PowerplayMerits) is checked against the previous total plus every gain since, including gains beyond the kept list: difference is stated minus expected, and null when it can't be known (no previous total, an unknown amount, a new pledge, or a record missed since). Each comparison names its power. discrepancies keeps the latest totals that disagreed. Read coverage first: a *_may_be_outdated flag means that a lost, unreadable or malformed record may have changed it, until the next event that states it.",
		"coverage": {
			"may_be_outdated": false,
			"merits_may_be_outdated": false,
			"omitted": {
				"discrepancies_dropped": 0,
				"gains_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"pledge_may_be_outdated": false,
			"processed_through": "40",
			"rank_may_be_outdated": false,
			"received_through": "40",
			"time_pledged_may_be_outdated": false,
			"transport_gap": false
		},
		"departure": null,
		"discrepancies": [],
		"gains": [
			{
				"difference": 0,
				"merits_gained": 120,
				"power": "Example Power",
				"source": {
					"event": "PowerplayMerits",
					"observed_at": "2026-01-02T08:26:00Z",
					"sequence": "26"
				},
				"system": {
					"name": "Example Prime",
					"source": {
						"event": "Location",
						"observed_at": "2026-01-02T08:11:00Z",
						"sequence": "11"
					},
					"system_address": "1001"
				},
				"total_merits": 20620,
				"unreadable_fields": []
			}
		],
		"last_check": {
			"difference": 0,
			"expected": 20620,
			"gains": 1,
			"merits_gained": 120,
			"power": "Example Power",
			"previous": {
				"source": {
					"event": "Powerplay",
					"observed_at": "2026-01-02T08:12:00Z",
					"sequence": "12"
				},
				"value": 20500
			},
			"stated": 20620,
			"statement": {
				"event": "PowerplayMerits",
				"observed_at": "2026-01-02T08:26:00Z",
				"sequence": "26"
			}
		},
		"limits": {
			"discrepancies": 16,
			"gains": 64,
			"text_bytes": 256
		},
		"pledge": {
			"began": null,
			"merits": {
				"source": {
					"event": "PowerplayMerits",
					"observed_at": "2026-01-02T08:26:00Z",
					"sequence": "26"
				},
				"value": 20620
			},
			"power": "Example Power",
			"power_source": {
				"event": "Powerplay",
				"observed_at": "2026-01-02T08:12:00Z",
				"sequence": "12"
			},
			"rank": {
				"source": {
					"event": "Powerplay",
					"observed_at": "2026-01-02T08:12:00Z",
					"sequence": "12"
				},
				"value": 14
			},
			"time_pledged_seconds": {
				"source": {
					"event": "Powerplay",
					"observed_at": "2026-01-02T08:12:00Z",
					"sequence": "12"
				},
				"value": 3456000
			},
			"unreadable_fields": []
		},
		"schema_version": 1,
		"settled_by": {
			"event": "PowerplayMerits",
			"observed_at": "2026-01-02T08:26:00Z",
			"sequence": "26"
		},
		"status": "pledged"
	},
	"profile": {
		"caveat": "credits and loan are what the last LoadGame stated when a game started, not the current balance: later income and spending are not added. game_mode is the game's word in the same event, such as Open, Solo or Group. totals are the lifetime totals that the game wrote to Statistics at a game start: credits, distances in light-years (_ly), seconds (_seconds) and counts. In credits, which can have a fraction, are current_wealth, spent_on_*, total_fines, total_bounties, highest_bounty and every name with profit, payout, reward or transaction. Every other name without _ly or _seconds is a count, also combat_bonds, on_foot_combat_bonds, bounties_received, organic_data and first_logged; notoriety is a level. combat_bonds leaves out on_foot_combat_bonds, and on-foot kills are not read. null is unknown, not zero, and totals is null when no Statistics was captured. unreadable_totals names totals, and unreadable_fields fields of that LoadGame, whose value was there but unusable. Each fact has the event, sequence and game time that stated it. credits_may_be_outdated and totals_may_be_outdated mean that a lost, unreadable or malformed record may have held a later statement; they don't say whether money moved since.",
		"coverage": {
			"credits_may_be_outdated": false,
			"may_be_outdated": false,
			"name_may_be_outdated": false,
			"omitted": {
				"invalid_events": 0,
				"starts_dropped": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"totals_may_be_outdated": false,
			"transport_gap": false
		},
		"credits": 123456789,
		"credits_source": {
			"event": "LoadGame",
			"observed_at": "2026-01-02T08:09:00Z",
			"sequence": "9"
		},
		"game_mode": "Open",
		"game_mode_source": {
			"event": "LoadGame",
			"observed_at": "2026-01-02T08:09:00Z",
			"sequence": "9"
		},
		"loan": 0,
		"name": "Example Pilot",
		"name_source": {
			"event": "LoadGame",
			"observed_at": "2026-01-02T08:09:00Z",
			"sequence": "9"
		},
		"schema_version": 1,
		"totals": {
			"combat": {
				"assassination_profits": 5000000,
				"assassinations": 8,
				"bounties_claimed": 120,
				"bounty_hunting_profit": 14000000.5,
				"combat_bond_profits": 2100000,
				"combat_bonds": 35,
				"conflict_zone_wins": null,
				"conflict_zones": null,
				"highest_single_reward": 900000,
				"on_foot_combat_bond_profits": null,
				"on_foot_combat_bonds": null,
				"settlements_conquered": null,
				"settlements_defended": null,
				"skimmers_killed": 0,
				"thargoid_encounters": null,
				"thargoids_killed": null
			},
			"crime": {
				"bounties_received": 7,
				"highest_bounty": null,
				"notoriety": 0,
				"total_bounties": 41000,
				"total_fines": null
			},
			"engineering": {
				"engineers_used": 6,
				"recipes_generated": 480,
				"recipes_generated_grade_1": null,
				"recipes_generated_grade_2": null,
				"recipes_generated_grade_3": null,
				"recipes_generated_grade_4": null,
				"recipes_generated_grade_5": 150,
				"suit_mods_applied": null,
				"weapon_mods_applied": null
			},
			"exobiology": {
				"first_logged": 12,
				"first_logged_profits": 88000000,
				"organic_data": 60,
				"organic_data_profits": 150000000,
				"organic_genus_encountered": 9,
				"organic_planets": 27,
				"organic_species_encountered": 22,
				"organic_systems": 19,
				"organic_variant_encountered": 31
			},
			"exploration": {
				"efficient_scans": 280,
				"exploration_profits": 95000000,
				"first_footfalls": 14,
				"greatest_distance_from_start_ly": 5120.75,
				"highest_payout": 2400000,
				"hyperspace_distance_ly": 84210,
				"hyperspace_jumps": 3150,
				"planet_footfalls": 61,
				"planets_scanned_to_level_2": 8000,
				"planets_scanned_to_level_3": 320,
				"settlements_visited": null,
				"shuttle_journeys": null,
				"systems_visited": 2100
			},
			"material_trading": {
				"materials_traded": 2700,
				"trades_completed": 33
			},
			"mining": {
				"materials_collected": 5200,
				"mining_profits": 18000000,
				"quantity_mined": 640
			},
			"passengers": {
				"bulk": null,
				"delivered": 310,
				"ejected": null,
				"missions_accepted": 52,
				"vip": null
			},
			"rescue": {
				"count": 9,
				"items_traded": 18,
				"profit": 240000
			},
			"smuggling": {
				"average_profit": null,
				"black_market_profits": 800000,
				"black_markets_traded_with": 4,
				"highest_single_transaction": null,
				"resources_smuggled": 120
			},
			"time": {
				"played_seconds": 1814400
			},
			"trade": {
				"average_profit": 1250000.5,
				"highest_single_transaction": 21000000,
				"market_profits": 310000000,
				"markets_traded_with": 75,
				"resources_traded": 48000
			},
			"wealth": {
				"current_wealth": 987654321,
				"insurance_claims": 6,
				"owned_ship_count": 3,
				"spent_on_insurance": 9500000,
				"spent_on_outfitting": 210000000,
				"spent_on_ships": 400000000
			}
		},
		"totals_source": {
			"event": "Statistics",
			"observed_at": "2026-01-02T08:10:00Z",
			"sequence": "10"
		},
		"unreadable_fields": [],
		"unreadable_totals": []
	},
	"ranks": {
		"caveat": "rank is the game's number. name is the journal appendix label or null for an unlisted kind or number. kind and superpower are the game's own field names. progress_percent is the way to the next rank; null is unknown, not zero, as after a promotion until the next Progress. reputation is on the game's scale of -100 to +100, and standing is the game's word for it. Each fact has the event, sequence and game time that stated it. Rank, Progress and Reputation are written at game start, so a value can be from an earlier session. Read coverage first: a *_may_be_outdated flag means that a lost, unreadable or malformed record may have changed it, until the next statement of that kind.",
		"coverage": {
			"may_be_outdated": false,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"progress_may_be_outdated": false,
			"ranks_may_be_outdated": false,
			"received_through": "40",
			"reputation_may_be_outdated": false,
			"transport_gap": false
		},
		"limits": {
			"fields": 16
		},
		"ranks": [
			{
				"kind": "CQC",
				"name": "Helpless",
				"progress_percent": 0,
				"progress_source": {
					"event": "Progress",
					"observed_at": "2026-01-02T08:06:00Z",
					"sequence": "6"
				},
				"rank": 0,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:05:00Z",
					"sequence": "5"
				}
			},
			{
				"kind": "Combat",
				"name": "Competent",
				"progress_percent": 42,
				"progress_source": {
					"event": "Progress",
					"observed_at": "2026-01-02T08:06:00Z",
					"sequence": "6"
				},
				"rank": 3,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:05:00Z",
					"sequence": "5"
				}
			},
			{
				"kind": "Empire",
				"name": "Squire",
				"progress_percent": 12,
				"progress_source": {
					"event": "Progress",
					"observed_at": "2026-01-02T08:06:00Z",
					"sequence": "6"
				},
				"rank": 4,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:05:00Z",
					"sequence": "5"
				}
			},
			{
				"kind": "Exobiologist",
				"name": "Compiler",
				"progress_percent": 65,
				"progress_source": {
					"event": "Progress",
					"observed_at": "2026-01-02T08:06:00Z",
					"sequence": "6"
				},
				"rank": 2,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:05:00Z",
					"sequence": "5"
				}
			},
			{
				"kind": "Explore",
				"name": "Ranger",
				"progress_percent": 7,
				"progress_source": {
					"event": "Progress",
					"observed_at": "2026-01-02T08:06:00Z",
					"sequence": "6"
				},
				"rank": 6,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:05:00Z",
					"sequence": "5"
				}
			},
			{
				"kind": "Federation",
				"name": "None",
				"progress_percent": 0,
				"progress_source": {
					"event": "Progress",
					"observed_at": "2026-01-02T08:06:00Z",
					"sequence": "6"
				},
				"rank": 0,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:05:00Z",
					"sequence": "5"
				}
			},
			{
				"kind": "Soldier",
				"name": "Defenceless",
				"progress_percent": 0,
				"progress_source": {
					"event": "Progress",
					"observed_at": "2026-01-02T08:06:00Z",
					"sequence": "6"
				},
				"rank": 0,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:05:00Z",
					"sequence": "5"
				}
			},
			{
				"kind": "Trade",
				"name": "Elite",
				"progress_percent": 100,
				"progress_source": {
					"event": "Progress",
					"observed_at": "2026-01-02T08:06:00Z",
					"sequence": "6"
				},
				"rank": 8,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:05:00Z",
					"sequence": "5"
				}
			}
		],
		"reputation": [
			{
				"reputation": 91.0,
				"standing": "allied",
				"superpower": "Alliance"
			},
			{
				"reputation": 38.5,
				"standing": "friendly",
				"superpower": "Empire"
			},
			{
				"reputation": -12.25,
				"standing": "neutral",
				"superpower": "Federation"
			},
			{
				"reputation": 0.0,
				"standing": "neutral",
				"superpower": "Independent"
			}
		],
		"schema_version": 1,
		"statements": {
			"progress": {
				"event": "Progress",
				"observed_at": "2026-01-02T08:06:00Z",
				"sequence": "6"
			},
			"rank": {
				"event": "Rank",
				"observed_at": "2026-01-02T08:05:00Z",
				"sequence": "5"
			},
			"reputation": {
				"event": "Reputation",
				"observed_at": "2026-01-02T08:07:00Z",
				"sequence": "7"
			}
		}
	},
	"routeCheck": {
		"baseline": {
			"catalog": {
				"dump_loaded_at": "2025-06-04T01:20:00Z",
				"last_merged_at": "2026-01-02T08:53:02Z"
			},
			"checked_systems": 5,
			"first_checked_at": "2026-01-02T08:53:03Z",
			"last_checked_at": "2026-01-02T08:53:03Z",
			"status": "complete"
		},
		"caveat": "Plotting proves that a system exists, with its address, position and star class. It takes a visit to learn its bodies. This compares with the public catalog only: people explore without sending reports, so a system that was missing can have been visited, and none of this promises credit for a first discovery.",
		"compared_with": null,
		"coverage": {
			"history_truncated": false,
			"processed_through": "40",
			"received_through": "40",
			"transport_gap": false
		},
		"current_status": "active",
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"absent_at_earlier_check": null,
					"catalog": {
						"cataloged": 5,
						"lacking_detail": 0,
						"last_reported_at": "2025-06-04T01:20:00Z",
						"reported_total": 5,
						"route_only": false,
						"state": "count_matches"
					},
					"checked_at": "2026-01-02T08:53:03Z",
					"class": "count_matches",
					"index": 0,
					"is_start": true,
					"star_class": "K",
					"star_pos": [
						25.0,
						-8.5,
						41.75
					],
					"star_system": "Synthetic Verge",
					"system_address": "1002",
					"uncertain_because": null
				},
				{
					"absent_at_earlier_check": null,
					"catalog": {
						"cataloged": 0,
						"lacking_detail": 0,
						"last_reported_at": null,
						"reported_total": null,
						"route_only": true,
						"state": "undated"
					},
					"checked_at": "2026-01-02T08:53:03Z",
					"class": "route_only",
					"index": 1,
					"is_start": false,
					"star_class": "M",
					"star_pos": [
						61.5,
						-8.5,
						41.75
					],
					"star_system": "Sample Drift",
					"system_address": "1003",
					"uncertain_because": null
				},
				{
					"absent_at_earlier_check": "2026-01-02T08:50:03Z",
					"catalog": {
						"cataloged": 0,
						"lacking_detail": 0,
						"last_reported_at": null,
						"reported_total": null,
						"route_only": true,
						"state": "undated"
					},
					"checked_at": "2026-01-02T08:53:03Z",
					"class": "uncertain",
					"index": 2,
					"is_start": false,
					"star_class": "F",
					"star_pos": [
						98.0,
						-8.5,
						41.75
					],
					"star_system": "Example Hollow",
					"system_address": "1004",
					"uncertain_because": "may_have_come_from_plot"
				},
				{
					"absent_at_earlier_check": null,
					"catalog": {
						"cataloged": 0,
						"lacking_detail": 0,
						"last_reported_at": null,
						"reported_total": null,
						"route_only": true,
						"state": "undated"
					},
					"checked_at": "2026-01-02T08:53:03Z",
					"class": "route_only",
					"index": 3,
					"is_start": false,
					"star_class": "M",
					"star_pos": [
						61.5,
						-8.5,
						41.75
					],
					"star_system": "Sample Drift",
					"system_address": "1003",
					"uncertain_because": null
				},
				{
					"absent_at_earlier_check": null,
					"catalog": null,
					"checked_at": "2026-01-02T08:53:03Z",
					"class": "not_in_catalog",
					"index": 4,
					"is_start": false,
					"star_class": "N",
					"star_pos": [
						121.25,
						-8.5,
						41.75
					],
					"star_system": "Fixture Lantern",
					"system_address": "1005",
					"uncertain_because": null
				},
				{
					"absent_at_earlier_check": null,
					"catalog": {
						"cataloged": 3,
						"lacking_detail": 0,
						"last_reported_at": "2025-06-04T01:20:00Z",
						"reported_total": 12,
						"route_only": false,
						"state": "missing_bodies"
					},
					"checked_at": "2026-01-02T08:53:03Z",
					"class": "survey_incomplete",
					"index": 5,
					"is_start": false,
					"star_class": "G",
					"star_pos": [
						150.0,
						-8.5,
						41.75
					],
					"star_system": "Specimen Gate",
					"system_address": "1006",
					"uncertain_because": null
				}
			],
			"total": 6,
			"view": "waypoints"
		},
		"route": {
			"captured_at_unix": 1767343982,
			"cleared_at": null,
			"end_reason": null,
			"ended_at": null,
			"file_timestamp": "2026-01-02T08:53:00Z",
			"first_system": {
				"star_class": "K",
				"star_pos": [
					25.0,
					-8.5,
					41.75
				],
				"star_system": "Synthetic Verge",
				"system_address": "1002"
			},
			"last_system": {
				"star_class": "G",
				"star_pos": [
					150.0,
					-8.5,
					41.75
				],
				"star_system": "Specimen Gate",
				"system_address": "1006"
			},
			"plot_sequence": null,
			"plotted_at": "2026-01-02T08:53:00Z",
			"received_at_unix": 1767343982,
			"route_id": "2026-01-02T08:53:00Z:089e78f765f9ded1d7215f0ffd7299ecf596e7fd3c05b56e30580d6acc990229",
			"snapshot_sha256": "089e78f765f9ded1d7215f0ffd7299ecf596e7fd3c05b56e30580d6acc990229",
			"status": "observed",
			"waypoint_count": 6
		},
		"schema_version": 1,
		"summary": {
			"absent_at_earlier_check": {
				"jumps": 1,
				"systems": 1
			},
			"classes": {
				"count_matches": {
					"jumps": 0,
					"systems": 1
				},
				"not_in_catalog": {
					"jumps": 1,
					"systems": 1
				},
				"route_only": {
					"jumps": 2,
					"systems": 1
				},
				"survey_incomplete": {
					"jumps": 1,
					"systems": 1
				},
				"uncertain": {
					"jumps": 1,
					"systems": 1
				}
			},
			"jumps": 5,
			"systems": 5,
			"uncertain_because": {
				"may_have_come_from_plot": {
					"jumps": 1,
					"systems": 1
				}
			}
		}
	},
	"routes": {
		"coverage": {
			"history_truncated": false,
			"processed_through": "40",
			"received_through": "40",
			"transport_gap": false
		},
		"limit": 64,
		"routes": [
			{
				"captured_at_unix": 1767343982,
				"cleared_at": null,
				"end_reason": null,
				"ended_at": null,
				"file_timestamp": "2026-01-02T08:53:00Z",
				"first_system": {
					"star_class": "K",
					"star_pos": [
						25.0,
						-8.5,
						41.75
					],
					"star_system": "Synthetic Verge",
					"system_address": "1002"
				},
				"last_system": {
					"star_class": "G",
					"star_pos": [
						150.0,
						-8.5,
						41.75
					],
					"star_system": "Specimen Gate",
					"system_address": "1006"
				},
				"plot_sequence": null,
				"plotted_at": "2026-01-02T08:53:00Z",
				"received_at_unix": 1767343982,
				"route_id": "2026-01-02T08:53:00Z:089e78f765f9ded1d7215f0ffd7299ecf596e7fd3c05b56e30580d6acc990229",
				"snapshot_sha256": "089e78f765f9ded1d7215f0ffd7299ecf596e7fd3c05b56e30580d6acc990229",
				"status": "observed",
				"waypoint_count": 6
			},
			{
				"captured_at_unix": 1767343802,
				"cleared_at": null,
				"end_reason": "replotted",
				"ended_at": "2026-01-02T08:53:00Z",
				"file_timestamp": "2026-01-02T08:50:00Z",
				"first_system": {
					"star_class": "K",
					"star_pos": [
						25.0,
						-8.5,
						41.75
					],
					"star_system": "Synthetic Verge",
					"system_address": "1002"
				},
				"last_system": {
					"star_class": "F",
					"star_pos": [
						98.0,
						-8.5,
						41.75
					],
					"star_system": "Example Hollow",
					"system_address": "1004"
				},
				"plot_sequence": null,
				"plotted_at": "2026-01-02T08:50:00Z",
				"received_at_unix": 1767343802,
				"route_id": "2026-01-02T08:50:00Z:fffb6800c01d346746b84482203aa7cf770ec1f5b3d74078d94378dacb06b7ee",
				"snapshot_sha256": "fffb6800c01d346746b84482203aa7cf770ec1f5b3d74078d94378dacb06b7ee",
				"status": "observed",
				"waypoint_count": 3
			}
		]
	},
	"shipLocker": {
		"categories": {
			"components": [
				{
					"count": 11,
					"mission_id": null,
					"name": "Graphene",
					"symbol": "graphene"
				}
			],
			"consumables": [
				{
					"count": 40,
					"mission_id": null,
					"name": "Medkit",
					"symbol": "healthpack"
				}
			],
			"data": [],
			"items": [
				{
					"count": 3,
					"mission_id": null,
					"name": "Power Regulator",
					"symbol": "largecapacitypowerregulator"
				}
			]
		},
		"caveat": "The ship locker as the game last wrote it to ShipLocker.json, without the backpack. A category that is null is unknown; an empty list is empty. An item has one row, and one more for each mission it belongs to; the game's separate rows for the commanders it was taken from are added up. written_at is the game's time.",
		"file": {
			"captured_at_unix": 7,
			"received_at_unix": 9,
			"status": "captured",
			"written_at": "2026-01-02T08:01:00Z"
		},
		"schema_version": 1,
		"unreadable_rows": 0
	},
	"ships": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"ships_may_be_outdated": false,
			"stored_modules_may_be_outdated": false,
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"active": true,
					"ident": "EX-07P",
					"last_listing": null,
					"loadout": {
						"cargo_capacity": 192,
						"changed_since": null,
						"fuel_capacity_main": 32.0,
						"fuel_capacity_reserve": 0.83,
						"hull_health": 0.98,
						"hull_value": 55000000,
						"max_jump_range_ly": 24.75,
						"may_be_outdated": false,
						"module_count": 6,
						"modules_value": 70000000,
						"rebuy": 6250000,
						"source": {
							"event": "Loadout",
							"observed_at": "2026-01-02T08:14:00Z",
							"sequence": "14"
						},
						"unladen_mass": 540.5
					},
					"name": "Fixture Runner",
					"name_source": {
						"event": "Loadout",
						"observed_at": "2026-01-02T08:14:00Z",
						"sequence": "14"
					},
					"place": {
						"arrival_due_at": null,
						"kind": "flown",
						"market_id": null,
						"source": {
							"event": "FSDJump",
							"observed_at": "2026-01-02T08:29:00Z",
							"sequence": "29"
						},
						"star_system": "Synthetic Verge",
						"station_name": null,
						"system_source": null,
						"transfer_price": null,
						"transfer_time_seconds": null
					},
					"possibly_lost": null,
					"ship_id": "7",
					"ship_type": "python",
					"ship_type_name": null
				},
				{
					"active": false,
					"ident": null,
					"last_listing": {
						"hot": false,
						"source": {
							"event": "StoredShips",
							"observed_at": "2026-01-02T08:15:00Z",
							"sequence": "15"
						},
						"value": 24000000
					},
					"loadout": null,
					"name": "Long Sample",
					"name_source": {
						"event": "StoredShips",
						"observed_at": "2026-01-02T08:15:00Z",
						"sequence": "15"
					},
					"place": {
						"arrival_due_at": null,
						"kind": "stored",
						"market_id": "5001",
						"source": {
							"event": "StoredShips",
							"observed_at": "2026-01-02T08:15:00Z",
							"sequence": "15"
						},
						"star_system": "Example Prime",
						"station_name": "Sample Port",
						"system_source": null,
						"transfer_price": null,
						"transfer_time_seconds": null
					},
					"possibly_lost": null,
					"ship_id": "8",
					"ship_type": "diamondbackxl",
					"ship_type_name": "Diamondback Explorer"
				},
				{
					"active": false,
					"ident": null,
					"last_listing": {
						"hot": true,
						"source": {
							"event": "StoredShips",
							"observed_at": "2026-01-02T08:15:00Z",
							"sequence": "15"
						},
						"value": 3100000
					},
					"loadout": null,
					"name": null,
					"name_source": {
						"event": "StoredShips",
						"observed_at": "2026-01-02T08:15:00Z",
						"sequence": "15"
					},
					"place": {
						"arrival_due_at": null,
						"kind": "stored",
						"market_id": "5002",
						"source": {
							"event": "StoredShips",
							"observed_at": "2026-01-02T08:15:00Z",
							"sequence": "15"
						},
						"star_system": "Fixture Reach",
						"station_name": null,
						"system_source": null,
						"transfer_price": 41000,
						"transfer_time_seconds": 1260
					},
					"possibly_lost": null,
					"ship_id": "9",
					"ship_type": "cobramkiii",
					"ship_type_name": "Cobra Mk III"
				}
			],
			"total": 3,
			"view": "ships"
		},
		"schema_version": 1,
		"ships": {
			"active_ship_id": "7",
			"active_source": {
				"event": "Loadout",
				"observed_at": "2026-01-02T08:14:00Z",
				"sequence": "14"
			},
			"former_total": 0,
			"last_listed": {
				"market_id": "5001",
				"source": {
					"event": "StoredShips",
					"observed_at": "2026-01-02T08:15:00Z",
					"sequence": "15"
				},
				"star_system": "Example Prime",
				"station_name": "Sample Port"
			},
			"total": 3
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": {
				"market_id": "5001",
				"source": {
					"event": "StoredModules",
					"observed_at": "2026-01-02T08:16:00Z",
					"sequence": "16"
				},
				"star_system": "Example Prime",
				"station_name": "Sample Port"
			},
			"total": 2
		}
	},
	"storedModules": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"ships_may_be_outdated": false,
			"stored_modules_may_be_outdated": false,
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"buy_price": 5100000,
					"engineering": {
						"blueprint_name": "FSD_LongRange",
						"level": 5,
						"quality": 1.0
					},
					"hot": false,
					"in_transit": false,
					"item": "$int_hyperdrive_size5_class5_name;",
					"item_name": "FSD",
					"market_id": "5001",
					"module": {
						"category": "standard",
						"class": 5,
						"mount": null,
						"name": "Frame Shift Drive",
						"rating": "A"
					},
					"star_system": "Example Prime",
					"station_name": "Sample Port",
					"storage_slot": 12,
					"system_source": null,
					"transfer_cost": 0,
					"transfer_time_seconds": 0
				},
				{
					"buy_price": 34000,
					"engineering": null,
					"hot": false,
					"in_transit": false,
					"item": "$int_cargorack_size4_class1_name;",
					"item_name": "Cargo Rack",
					"market_id": "5002",
					"module": {
						"category": "internal",
						"class": 4,
						"mount": null,
						"name": "Cargo Rack",
						"rating": "E"
					},
					"star_system": "Fixture Reach",
					"station_name": null,
					"storage_slot": 13,
					"system_source": null,
					"transfer_cost": 900,
					"transfer_time_seconds": 1260
				}
			],
			"total": 2,
			"view": "stored_modules"
		},
		"schema_version": 1,
		"ships": {
			"active_ship_id": "7",
			"active_source": {
				"event": "Loadout",
				"observed_at": "2026-01-02T08:14:00Z",
				"sequence": "14"
			},
			"former_total": 0,
			"last_listed": {
				"market_id": "5001",
				"source": {
					"event": "StoredShips",
					"observed_at": "2026-01-02T08:15:00Z",
					"sequence": "15"
				},
				"star_system": "Example Prime",
				"station_name": "Sample Port"
			},
			"total": 3
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": {
				"market_id": "5001",
				"source": {
					"event": "StoredModules",
					"observed_at": "2026-01-02T08:16:00Z",
					"sequence": "16"
				},
				"star_system": "Example Prime",
				"station_name": "Sample Port"
			},
			"total": 2
		}
	},
	"survey": {
		"caveat": "current_system is null when no arrival was captured since the last commander reset; that is unknown, not nowhere. body_count is BodyCount from FSSDiscoveryScan: stars and planets without belt clusters and rings, so bodies_found counts only stars and planets. Without a captured discovery scan, body_count, bodies_not_found and usually complete are null. found_by separates the commander's detailed scans from automatic scans and from the navigation beacon. Read may_be_outdated first: a lost record may have held a scan.",
		"coverage": {
			"current_system_may_be_outdated": false,
			"index_truncated": false,
			"indexed_body_keys": 4,
			"indexed_systems": 1,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 0,
				"unscoped_scans": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"transport_gap": false
		},
		"current_system": {
			"arrived": {
				"event": "FSDJump",
				"observed_at": "2026-01-02T08:29:00Z",
				"sequence": "29"
			},
			"name": "Synthetic Verge",
			"survey": {
				"all_bodies_found": null,
				"belt_clusters": 0,
				"bodies_found": 4,
				"bodies_not_found": 1,
				"body_count": 5,
				"complete": false,
				"complete_by": null,
				"discovery_scan": {
					"observed_at": "2026-01-02T08:30:00Z",
					"sequence": "30"
				},
				"found_by": {
					"auto_scan": 1,
					"detailed_scan": 3,
					"nav_beacon": 0,
					"other_scan": 0
				},
				"mapped_may_be_outdated": false,
				"may_be_outdated": false,
				"nav_beacon": null,
				"non_body_count": 2,
				"planets": 3,
				"planets_mapped": 1,
				"rings_mapped": 0,
				"stars": 1,
				"unclassified": 0
			},
			"system_address": "1002"
		},
		"limits": {
			"body_keys": 1000000,
			"systems": 262144
		},
		"schema_version": 1
	},
	"unsold": {
		"caveat": "Estimates are usually lower than the real payout, mostly because unscanned bodies are credited only the minimum. Items without a value are counted, never priced at zero. After a death on foot, in an SRV or in an unclear place, exobiology data counts as lost and exploration data stays held, marked as possibly lost.",
		"coverage": {
			"holdings_may_be_overstated": false,
			"omitted": {
				"discovery_scans": 0,
				"invalid_events": 0,
				"invalid_sales": 0,
				"losses": 0,
				"sales": 0,
				"species_values": 0,
				"system_names": 0,
				"unreadable_lines": 0,
				"unsold_bodies": 0,
				"unsold_organisms": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"transport_gap": false,
			"truncated": false
		},
		"estimate_excludes": [
			"discovery_scan_credit_above_minimum_for_unscanned_bodies",
			"full_system_bonuses_for_first_discoverer",
			"first_logged_bonus"
		],
		"limits": {
			"losses": 64,
			"sales": 256,
			"unsold_bodies": 100000,
			"unsold_organisms": 10000
		},
		"schema_version": 1,
		"unsold": {
			"discovery_scan_only_systems": 0,
			"estimated_credits": 1958187,
			"exobiology": {
				"estimated_credits": 1362000,
				"logged_flag_unknown": 0,
				"oldest": {
					"observed_at": "2026-01-02T08:39:00Z",
					"sequence": "39"
				},
				"organisms": 2,
				"possible_first_logged_bonus": 5448000,
				"unvalued_organisms": {
					"species_never_sold": 1
				}
			},
			"exploration": {
				"bodies": 4,
				"body_credits": 496956,
				"bonus_flags_unknown": 0,
				"discovery_scan_credits": 99231,
				"estimated_credits": 596187,
				"mapped_bodies": 1,
				"minimum_credit_bodies": 1,
				"oldest": {
					"observed_at": "2026-01-02T08:31:00Z",
					"sequence": "31"
				},
				"possibly_lost_systems": 0,
				"possibly_sold_systems": 0,
				"systems": 1,
				"uncertain_credits": null,
				"unvalued_bodies": {}
			},
			"last_death": null,
			"oldest": {
				"observed_at": "2026-01-02T08:31:00Z",
				"sequence": "31"
			}
		}
	},
	"wealth": {
		"caveat": "One row for each captured LoadGame, the latest first. A Statistics that has no LoadGame of its own, because a record was lost or a second one followed the same LoadGame, has a row with null credits. credits and loan are what LoadGame stated, and current_wealth is what the following Statistics counts as everything the commander owns. null is unknown, not zero. No event states either between game starts, so nothing here is calculated from income or spending.",
		"coverage": {
			"omitted": {
				"invalid_events": 0,
				"starts_dropped": 0,
				"unreadable_lines": 0
			},
			"processed_through": "40",
			"received_through": "40",
			"starts_may_be_missing": false,
			"transport_gap": false
		},
		"limits": {
			"game_starts": 10000,
			"page_rows": 250
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"credits": 123456789,
					"credits_source": {
						"event": "LoadGame",
						"observed_at": "2026-01-02T08:09:00Z",
						"sequence": "9"
					},
					"current_wealth": 987654321,
					"loan": 0,
					"wealth_source": {
						"event": "Statistics",
						"observed_at": "2026-01-02T08:10:00Z",
						"sequence": "10"
					}
				},
				{
					"credits": 101000000,
					"credits_source": {
						"event": "LoadGame",
						"observed_at": "2026-01-02T08:01:00Z",
						"sequence": "1"
					},
					"current_wealth": 930000000,
					"loan": 0,
					"wealth_source": {
						"event": "Statistics",
						"observed_at": "2026-01-02T08:02:00Z",
						"sequence": "2"
					}
				}
			],
			"total": 2,
			"view": "game_starts"
		},
		"schema_version": 1
	}
};

export const sparseCommander: CommanderReads = {
	"bodyContext": {
		"caveats": [
			"Signal counts are not named POIs or surface coordinates; contents and legality are unknown.",
			"Footfall flags are observations, not guarantees of an unvisited body."
		],
		"current_body": null,
		"freshness_policy": null,
		"identity_encoding": "Use scoped identity version1 decimal strings; numeric body_id fields are compatibility-only.",
		"journal_coverage": {
			"bodies_retained": 0,
			"complete": false,
			"max_bodies": 128,
			"scope": "current_confirmed_system",
			"truncated": false
		},
		"last_scanned_body": null,
		"processed_through": 9,
		"public_catalog": {
			"reason": "not implemented in this endpoint",
			"status": "unavailable"
		},
		"receipt_evidence": "Receipt times belong to each retained evidence event; missing legacy receipts remain unknown. Receipt time does not establish source freshness.",
		"received_through": 9,
		"schema_version": 2,
		"selected_target": {
			"reason": "UI selection is not observed by supported journal events",
			"status": "unsupported"
		},
		"stale": null,
		"system": {
			"evidence": {
				"event_kind": "Location",
				"observation": {
					"event_kind": "Location",
					"observed_at": "2026-01-02T08:03:00Z",
					"receipt_age_seconds": 14215,
					"receipt_age_status": "known",
					"received_at_unix": 1767340985,
					"sequence": "3",
					"source": "private_journal",
					"source_age_seconds": 14220,
					"source_age_status": "known",
					"source_time_status": "reported",
					"stale": null,
					"version": 1
				},
				"observed_at": "2026-01-02T08:03:00Z",
				"sequence": 3,
				"source": "private_journal",
				"source_time_status": "reported"
			},
			"system_address": "1001",
			"system_name": "Example Prime"
		},
		"transport_gap": false
	},
	"cargo": {
		"caveat": "The hold as the game last wrote it to Cargo.json. vessel is the game's word: while it is SRV, the file lists the SRV's cargo and says nothing about the ship's. items null is unknown; an empty list is an empty hold. A commodity has one row for each mission it belongs to. category is null for a commodity that the catalog lacks. written_at is the game's time.",
		"file": {
			"status": "not_captured"
		},
		"items": null,
		"schema_version": 1,
		"total_count": null,
		"unreadable_rows": 0,
		"vessel": null
	},
	"communityGoals": {
		"as_of": "2026-01-02T12:00:00Z",
		"caveat": "Joined goals are ordered by deadline (expiry), soonest first. Their numbers are as old as listed.observed_at, the CommunityGoal that gave them, because other players keep contributing. null is unknown, not zero: a joined goal has null numbers until the next CommunityGoal, and tier_reached and bonus are null in a listed goal that has reached no tier. past_deadline compares expiry with as_of, the server's clock. status not_listed means that a later list left the goal out without a captured discard or reward. reward is the latest CommunityGoalReward; null means none was captured. For not_listed goals, end_may_be_missed warns of a possible lost payout or discard even after membership is current. Read coverage first: may_be_outdated means that a lost, unreadable or malformed record may have changed a goal, until the next readable CommunityGoal.",
		"coverage": {
			"may_be_outdated": true,
			"omitted": {
				"ended_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"transport_gap": false
		},
		"ended": [],
		"joined": [
			{
				"bonus": null,
				"cgid": "801",
				"contributors": null,
				"current_total": null,
				"end_may_be_missed": false,
				"ended": null,
				"expiry": null,
				"is_complete": null,
				"joined": {
					"event": "CommunityGoalJoin",
					"observed_at": "2026-01-02T08:07:00Z",
					"sequence": "7"
				},
				"listed": null,
				"market": null,
				"past_deadline": null,
				"percentile_band": null,
				"player_contribution": null,
				"player_in_top_rank": null,
				"reward": null,
				"status": "joined",
				"system": "Example Prime",
				"tier_reached": null,
				"title": "Example Haulage Appeal",
				"top_rank_size": null,
				"top_tier": null,
				"unreadable_fields": []
			}
		],
		"last_list": null,
		"limits": {
			"ended_goals": 32,
			"joined_goals": 16,
			"text_bytes": 256
		},
		"schema_version": 1
	},
	"context": {
		"confirmed_location": {
			"observation": {
				"event_kind": null,
				"observed_at": "2026-01-02T08:03:00Z",
				"receipt_age_seconds": 14215,
				"receipt_age_status": "known",
				"received_at_unix": 1767340985,
				"sequence": "3",
				"source": "private_journal",
				"source_age_seconds": 14220,
				"source_age_status": "known",
				"source_time_status": "reported",
				"stale": null,
				"version": 1
			},
			"observed_at": "2026-01-02T08:03:00Z",
			"received_at_unix": 1767340985,
			"sequence": 3,
			"source_time_status": "reported",
			"star_pos_ly": [
				10.5,
				-4.25,
				33.0
			],
			"system_address": "1001",
			"system_name": "Example Prime"
		},
		"freshness_policy": null,
		"location_confidence": "last_confirmed_observation",
		"malformed_events": 1,
		"parser_version": 5,
		"processed_through": 9,
		"received_through": 9,
		"schema_version": 2,
		"stale": null,
		"transport_gap": false,
		"unknown_events": 1,
		"warnings": [
			"UNSUPPORTED_JOURNAL_EVENTS",
			"MALFORMED_JOURNAL_RECORD"
		]
	},
	"endedMissions": {
		"caveat": "Expiry is compared with as_of, the server's clock. An expired mission stays open until the journal ends it or a later list leaves it out. With accepted null, every other null detail is unknown, not absent. The journal doesn't count kills or other progress, except cargo at a mission depot.",
		"coverage": {
			"missions_may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"older_ended_missions": 0,
				"open_missions": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"ended_missions": 256,
			"open_missions": 256,
			"page_rows": 50
		},
		"missions": {
			"as_of": "2026-01-02T12:00:00Z",
			"ended": 0,
			"expired": 0,
			"last_listed": {
				"event": "Missions",
				"observed_at": "2026-01-02T08:06:00Z",
				"sequence": "6"
			},
			"offered_reward": {
				"credits": null,
				"missions_without_stated_reward": 1
			},
			"open": 1
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "ended"
		},
		"schema_version": 1
	},
	"engineers": {
		"caveat": "progress is the game's word: Known, Invited, Acquainted, Unlocked or Barred. null is unknown, not a refusal. grade is the grade this engineer gives access to, and next_grade_percent the way to the next one; null is unknown or not stated, not zero. The game lists engineers at game start and one engineer after a change. An engineer that is missing here was not named by the game: that is no stated progress, not a statement that the engineer is undiscovered. last_listed null means that no full list was captured.",
		"coverage": {
			"may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"transport_gap": false
		},
		"engineers": [],
		"last_listed": null,
		"limits": {
			"engineers": 256
		},
		"schema_version": 1
	},
	"factions": {
		"caveat": "The game reports this reputation only when the commander arrives in a system, for the factions there. Each value is as old as its reported event: it can have changed since, and no event says so. A faction that is missing has an unknown reputation, not a neutral one. reputation is on the game's scale of -100 to +100, and standing is the game's word for it. changed is the first report with this value; a value lost from the bounded index starts again. Rows have the latest change first.",
		"coverage": {
			"omitted": {
				"factions_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"reports_may_be_missing": true,
			"transport_gap": false
		},
		"limits": {
			"factions": 20000,
			"page_rows": 100
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "factions"
		},
		"schema_version": 1
	},
	"fittedModules": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"ships_may_be_outdated": true,
			"stored_modules_may_be_outdated": true,
			"transport_gap": false,
			"truncated": true
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "modules"
		},
		"schema_version": 1,
		"ship": {
			"active": true,
			"ident": null,
			"last_listing": null,
			"loadout": {
				"cargo_capacity": null,
				"changed_since": null,
				"fuel_capacity_main": null,
				"fuel_capacity_reserve": null,
				"hull_health": null,
				"hull_value": null,
				"max_jump_range_ly": null,
				"may_be_outdated": true,
				"module_count": 0,
				"modules_value": null,
				"rebuy": null,
				"source": {
					"event": "Loadout",
					"observed_at": "2026-01-02T08:04:00Z",
					"sequence": "4"
				},
				"unladen_mass": null
			},
			"name": null,
			"name_source": null,
			"place": {
				"arrival_due_at": null,
				"kind": "flown",
				"market_id": null,
				"source": {
					"event": "Location",
					"observed_at": "2026-01-02T08:03:00Z",
					"sequence": "3"
				},
				"star_system": "Example Prime",
				"station_name": null,
				"system_source": null,
				"transfer_price": null,
				"transfer_time_seconds": null
			},
			"possibly_lost": null,
			"ship_id": "1",
			"ship_type": "sidewinder",
			"ship_type_name": null
		},
		"ships": {
			"active_ship_id": "1",
			"active_source": {
				"event": "Loadout",
				"observed_at": "2026-01-02T08:04:00Z",
				"sequence": "4"
			},
			"former_total": 0,
			"last_listed": null,
			"total": 1
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": null,
			"total": 0
		}
	},
	"inventory": {
		"category_complete": {
			"Encoded": false,
			"Manufactured": false,
			"Raw": false
		},
		"category_status": {
			"Encoded": {
				"complete": false,
				"confidence": "incomplete",
				"evidence": null,
				"receipt_age_seconds": null,
				"receipt_age_status": "unknown",
				"source_age_seconds": null,
				"source_age_status": "unknown",
				"stale": null
			},
			"Manufactured": {
				"complete": false,
				"confidence": "incomplete",
				"evidence": null,
				"receipt_age_seconds": null,
				"receipt_age_status": "unknown",
				"source_age_seconds": null,
				"source_age_status": "unknown",
				"stale": null
			},
			"Raw": {
				"complete": false,
				"confidence": "incomplete",
				"evidence": {
					"event_kind": "MaterialCollected",
					"observed_at": "2026-01-02T08:05:00Z",
					"received_at_unix": 1767341105,
					"sequence": "5",
					"source": "private_journal",
					"version": 1
				},
				"receipt_age_seconds": 14095,
				"receipt_age_status": "known",
				"source_age_seconds": 14100,
				"source_age_status": "known",
				"stale": null
			}
		},
		"freshness_policy": null,
		"interpretation": "Confidence describes counts in the applied journal prefix. Category evidence is its latest understood inventory event. Missing evidence/source time stays unknown; receipt time is not source freshness. No stale threshold is configured.",
		"materials": {
			"Raw": {
				"iron": 3
			}
		},
		"observed_at": "2026-01-02T08:05:00Z",
		"observed_at_scope": "latest_inventory_event_across_categories_legacy_field",
		"processed_through": "9",
		"received_through": "9",
		"schema_version": 2,
		"stale": null,
		"transport_gap": false,
		"warnings": [
			"UNSUPPORTED_JOURNAL_EVENTS",
			"MALFORMED_JOURNAL_RECORD"
		]
	},
	"openMissions": {
		"caveat": "Expiry is compared with as_of, the server's clock. An expired mission stays open until the journal ends it or a later list leaves it out. With accepted null, every other null detail is unknown, not absent. The journal doesn't count kills or other progress, except cargo at a mission depot.",
		"coverage": {
			"missions_may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"older_ended_missions": 0,
				"open_missions": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"ended_missions": 256,
			"open_missions": 256,
			"page_rows": 50
		},
		"missions": {
			"as_of": "2026-01-02T12:00:00Z",
			"ended": 0,
			"expired": 0,
			"last_listed": {
				"event": "Missions",
				"observed_at": "2026-01-02T08:06:00Z",
				"sequence": "6"
			},
			"offered_reward": {
				"credits": null,
				"missions_without_stated_reward": 1
			},
			"open": 1
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"accepted": null,
					"cargo": null,
					"cargo_progress": null,
					"destination": null,
					"donation": null,
					"expired": null,
					"expires_at": null,
					"faction": null,
					"influence": null,
					"kind": "Mission_Courier",
					"listed_as": "active",
					"may_be_outdated": true,
					"mission_id": "9101",
					"passenger_mission": null,
					"passengers": null,
					"redirected": null,
					"reputation": null,
					"reward": null,
					"target": null,
					"title": null,
					"unreadable_fields": [],
					"wing": null
				}
			],
			"total": 1,
			"view": "open"
		},
		"schema_version": 1
	},
	"opportunities": {
		"caveat": "Private journal-derived suggestions, not guaranteed species, yields, bonuses or first footfall. Missing footfall flags remain unknown; reported absence is unreliable in populated systems.",
		"opportunities": [],
		"processed_through": 9,
		"rule_version": 1,
		"speech_delivery": "external_client",
		"speech_enabled": false,
		"system_address": "1001",
		"transport_gap": false
	},
	"powerplay": {
		"caveat": "status is unknown until a Powerplay statement, join, defection, departure or merit or rank event; the read never infers a pledge from a missing statement. Each fact has the event, sequence and game time that stated it: rank, merits and time_pledged_seconds are as old as their source, and time_pledged_seconds is only written by the Powerplay statement at game start. null is unknown, not zero: a join or defection starts a pledge whose rank, merits and time are null until stated. PowerplayMerits names no activity, so gains give merits by time and the system the commander was in when it was recorded, never the activity that earned them; system is null when unknown or when a record was missed since the commander arrived. Each stated total (Powerplay or PowerplayMerits) is checked against the previous total plus every gain since, including gains beyond the kept list: difference is stated minus expected, and null when it can't be known (no previous total, an unknown amount, a new pledge, or a record missed since). Each comparison names its power. discrepancies keeps the latest totals that disagreed. Read coverage first: a *_may_be_outdated flag means that a lost, unreadable or malformed record may have changed it, until the next event that states it.",
		"coverage": {
			"may_be_outdated": true,
			"merits_may_be_outdated": true,
			"omitted": {
				"discrepancies_dropped": 0,
				"gains_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 1
			},
			"pledge_may_be_outdated": true,
			"processed_through": "9",
			"rank_may_be_outdated": true,
			"received_through": "9",
			"time_pledged_may_be_outdated": true,
			"transport_gap": false
		},
		"departure": null,
		"discrepancies": [],
		"gains": [],
		"last_check": null,
		"limits": {
			"discrepancies": 16,
			"gains": 64,
			"text_bytes": 256
		},
		"pledge": {
			"began": {
				"event": "PowerplayJoin",
				"observed_at": "2026-01-02T08:08:00Z",
				"sequence": "8"
			},
			"merits": null,
			"power": "Example Power",
			"power_source": {
				"event": "PowerplayJoin",
				"observed_at": "2026-01-02T08:08:00Z",
				"sequence": "8"
			},
			"rank": null,
			"time_pledged_seconds": null,
			"unreadable_fields": []
		},
		"schema_version": 1,
		"settled_by": {
			"event": "PowerplayJoin",
			"observed_at": "2026-01-02T08:08:00Z",
			"sequence": "8"
		},
		"status": "pledged"
	},
	"profile": {
		"caveat": "credits and loan are what the last LoadGame stated when a game started, not the current balance: later income and spending are not added. game_mode is the game's word in the same event, such as Open, Solo or Group. totals are the lifetime totals that the game wrote to Statistics at a game start: credits, distances in light-years (_ly), seconds (_seconds) and counts. In credits, which can have a fraction, are current_wealth, spent_on_*, total_fines, total_bounties, highest_bounty and every name with profit, payout, reward or transaction. Every other name without _ly or _seconds is a count, also combat_bonds, on_foot_combat_bonds, bounties_received, organic_data and first_logged; notoriety is a level. combat_bonds leaves out on_foot_combat_bonds, and on-foot kills are not read. null is unknown, not zero, and totals is null when no Statistics was captured. unreadable_totals names totals, and unreadable_fields fields of that LoadGame, whose value was there but unusable. Each fact has the event, sequence and game time that stated it. credits_may_be_outdated and totals_may_be_outdated mean that a lost, unreadable or malformed record may have held a later statement; they don't say whether money moved since.",
		"coverage": {
			"credits_may_be_outdated": true,
			"may_be_outdated": true,
			"name_may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"starts_dropped": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"totals_may_be_outdated": true,
			"transport_gap": false
		},
		"credits": 0,
		"credits_source": {
			"event": "LoadGame",
			"observed_at": "2026-01-02T08:01:00Z",
			"sequence": "1"
		},
		"game_mode": "Solo",
		"game_mode_source": {
			"event": "LoadGame",
			"observed_at": "2026-01-02T08:01:00Z",
			"sequence": "1"
		},
		"loan": null,
		"name": "Sample Novice",
		"name_source": {
			"event": "LoadGame",
			"observed_at": "2026-01-02T08:01:00Z",
			"sequence": "1"
		},
		"schema_version": 1,
		"totals": null,
		"totals_source": null,
		"unreadable_fields": [],
		"unreadable_totals": []
	},
	"ranks": {
		"caveat": "rank is the game's number. name is the journal appendix label or null for an unlisted kind or number. kind and superpower are the game's own field names. progress_percent is the way to the next rank; null is unknown, not zero, as after a promotion until the next Progress. reputation is on the game's scale of -100 to +100, and standing is the game's word for it. Each fact has the event, sequence and game time that stated it. Rank, Progress and Reputation are written at game start, so a value can be from an earlier session. Read coverage first: a *_may_be_outdated flag means that a lost, unreadable or malformed record may have changed it, until the next statement of that kind.",
		"coverage": {
			"may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"progress_may_be_outdated": true,
			"ranks_may_be_outdated": true,
			"received_through": "9",
			"reputation_may_be_outdated": true,
			"transport_gap": false
		},
		"limits": {
			"fields": 16
		},
		"ranks": [
			{
				"kind": "Combat",
				"name": "Harmless",
				"progress_percent": null,
				"progress_source": null,
				"rank": 0,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:02:00Z",
					"sequence": "2"
				}
			},
			{
				"kind": "Explore",
				"name": "Mostly Aimless",
				"progress_percent": null,
				"progress_source": null,
				"rank": 1,
				"rank_source": {
					"event": "Rank",
					"observed_at": "2026-01-02T08:02:00Z",
					"sequence": "2"
				}
			}
		],
		"reputation": [],
		"schema_version": 1,
		"statements": {
			"progress": null,
			"rank": {
				"event": "Rank",
				"observed_at": "2026-01-02T08:02:00Z",
				"sequence": "2"
			},
			"reputation": null
		}
	},
	"routeCheck": {
		"baseline": null,
		"caveat": "Plotting proves that a system exists, with its address, position and star class. It takes a visit to learn its bodies. This compares with the public catalog only: people explore without sending reports, so a system that was missing can have been visited, and none of this promises credit for a first discovery.",
		"compared_with": null,
		"coverage": {
			"history_truncated": false,
			"processed_through": "9",
			"received_through": "9",
			"transport_gap": false
		},
		"current_status": "never_captured",
		"page": null,
		"route": null,
		"schema_version": 1,
		"summary": null
	},
	"routes": {
		"coverage": {
			"history_truncated": false,
			"processed_through": "9",
			"received_through": "9",
			"transport_gap": false
		},
		"limit": 64,
		"routes": []
	},
	"shipLocker": {
		"categories": {
			"components": null,
			"consumables": null,
			"data": null,
			"items": null
		},
		"caveat": "The ship locker as the game last wrote it to ShipLocker.json, without the backpack. A category that is null is unknown; an empty list is empty. An item has one row, and one more for each mission it belongs to; the game's separate rows for the commanders it was taken from are added up. written_at is the game's time.",
		"file": {
			"status": "not_captured"
		},
		"schema_version": 1,
		"unreadable_rows": 0
	},
	"ships": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"ships_may_be_outdated": true,
			"stored_modules_may_be_outdated": true,
			"transport_gap": false,
			"truncated": true
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"active": true,
					"ident": null,
					"last_listing": null,
					"loadout": {
						"cargo_capacity": null,
						"changed_since": null,
						"fuel_capacity_main": null,
						"fuel_capacity_reserve": null,
						"hull_health": null,
						"hull_value": null,
						"max_jump_range_ly": null,
						"may_be_outdated": true,
						"module_count": 0,
						"modules_value": null,
						"rebuy": null,
						"source": {
							"event": "Loadout",
							"observed_at": "2026-01-02T08:04:00Z",
							"sequence": "4"
						},
						"unladen_mass": null
					},
					"name": null,
					"name_source": null,
					"place": {
						"arrival_due_at": null,
						"kind": "flown",
						"market_id": null,
						"source": {
							"event": "Location",
							"observed_at": "2026-01-02T08:03:00Z",
							"sequence": "3"
						},
						"star_system": "Example Prime",
						"station_name": null,
						"system_source": null,
						"transfer_price": null,
						"transfer_time_seconds": null
					},
					"possibly_lost": null,
					"ship_id": "1",
					"ship_type": "sidewinder",
					"ship_type_name": null
				}
			],
			"total": 1,
			"view": "ships"
		},
		"schema_version": 1,
		"ships": {
			"active_ship_id": "1",
			"active_source": {
				"event": "Loadout",
				"observed_at": "2026-01-02T08:04:00Z",
				"sequence": "4"
			},
			"former_total": 0,
			"last_listed": null,
			"total": 1
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": null,
			"total": 0
		}
	},
	"storedModules": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"ships_may_be_outdated": true,
			"stored_modules_may_be_outdated": true,
			"transport_gap": false,
			"truncated": true
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "stored_modules"
		},
		"schema_version": 1,
		"ships": {
			"active_ship_id": "1",
			"active_source": {
				"event": "Loadout",
				"observed_at": "2026-01-02T08:04:00Z",
				"sequence": "4"
			},
			"former_total": 0,
			"last_listed": null,
			"total": 1
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": null,
			"total": 0
		}
	},
	"survey": {
		"caveat": "current_system is null when no arrival was captured since the last commander reset; that is unknown, not nowhere. body_count is BodyCount from FSSDiscoveryScan: stars and planets without belt clusters and rings, so bodies_found counts only stars and planets. Without a captured discovery scan, body_count, bodies_not_found and usually complete are null. found_by separates the commander's detailed scans from automatic scans and from the navigation beacon. Read may_be_outdated first: a lost record may have held a scan.",
		"coverage": {
			"current_system_may_be_outdated": true,
			"index_truncated": false,
			"indexed_body_keys": 0,
			"indexed_systems": 1,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 1,
				"unscoped_scans": 0
			},
			"processed_through": "9",
			"received_through": "9",
			"transport_gap": false
		},
		"current_system": {
			"arrived": {
				"event": "Location",
				"observed_at": "2026-01-02T08:03:00Z",
				"sequence": "3"
			},
			"name": "Example Prime",
			"survey": {
				"all_bodies_found": null,
				"belt_clusters": 0,
				"bodies_found": 0,
				"bodies_not_found": null,
				"body_count": null,
				"complete": null,
				"complete_by": null,
				"discovery_scan": null,
				"found_by": {
					"auto_scan": 0,
					"detailed_scan": 0,
					"nav_beacon": 0,
					"other_scan": 0
				},
				"mapped_may_be_outdated": true,
				"may_be_outdated": true,
				"nav_beacon": null,
				"non_body_count": null,
				"planets": 0,
				"planets_mapped": 0,
				"rings_mapped": 0,
				"stars": 0,
				"unclassified": 0
			},
			"system_address": "1001"
		},
		"limits": {
			"body_keys": 1000000,
			"systems": 262144
		},
		"schema_version": 1
	},
	"unsold": {
		"caveat": "Estimates are usually lower than the real payout, mostly because unscanned bodies are credited only the minimum. Items without a value are counted, never priced at zero. After a death on foot, in an SRV or in an unclear place, exobiology data counts as lost and exploration data stays held, marked as possibly lost.",
		"coverage": {
			"holdings_may_be_overstated": true,
			"omitted": {
				"discovery_scans": 0,
				"invalid_events": 0,
				"invalid_sales": 0,
				"losses": 0,
				"sales": 0,
				"species_values": 0,
				"system_names": 0,
				"unreadable_lines": 1,
				"unsold_bodies": 0,
				"unsold_organisms": 0
			},
			"processed_through": "9",
			"received_through": "9",
			"transport_gap": false,
			"truncated": true
		},
		"estimate_excludes": [
			"discovery_scan_credit_above_minimum_for_unscanned_bodies",
			"full_system_bonuses_for_first_discoverer",
			"first_logged_bonus"
		],
		"limits": {
			"losses": 64,
			"sales": 256,
			"unsold_bodies": 100000,
			"unsold_organisms": 10000
		},
		"schema_version": 1,
		"unsold": {
			"discovery_scan_only_systems": 0,
			"estimated_credits": null,
			"exobiology": {
				"estimated_credits": null,
				"logged_flag_unknown": 0,
				"oldest": null,
				"organisms": 0,
				"possible_first_logged_bonus": null,
				"unvalued_organisms": {}
			},
			"exploration": {
				"bodies": 0,
				"body_credits": null,
				"bonus_flags_unknown": 0,
				"discovery_scan_credits": null,
				"estimated_credits": null,
				"mapped_bodies": 0,
				"minimum_credit_bodies": 0,
				"oldest": null,
				"possibly_lost_systems": 0,
				"possibly_sold_systems": 0,
				"systems": 0,
				"uncertain_credits": null,
				"unvalued_bodies": {}
			},
			"last_death": null,
			"oldest": null
		}
	},
	"wealth": {
		"caveat": "One row for each captured LoadGame, the latest first. A Statistics that has no LoadGame of its own, because a record was lost or a second one followed the same LoadGame, has a row with null credits. credits and loan are what LoadGame stated, and current_wealth is what the following Statistics counts as everything the commander owns. null is unknown, not zero. No event states either between game starts, so nothing here is calculated from income or spending.",
		"coverage": {
			"omitted": {
				"invalid_events": 0,
				"starts_dropped": 0,
				"unreadable_lines": 1
			},
			"processed_through": "9",
			"received_through": "9",
			"starts_may_be_missing": true,
			"transport_gap": false
		},
		"limits": {
			"game_starts": 10000,
			"page_rows": 250
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [
				{
					"credits": 0,
					"credits_source": {
						"event": "LoadGame",
						"observed_at": "2026-01-02T08:01:00Z",
						"sequence": "1"
					},
					"current_wealth": null,
					"loan": null,
					"wealth_source": null
				}
			],
			"total": 1,
			"view": "game_starts"
		},
		"schema_version": 1
	}
};

export const emptyCommander: CommanderReads = {
	"bodyContext": {
		"caveats": [
			"Signal counts are not named POIs or surface coordinates; contents and legality are unknown.",
			"Footfall flags are observations, not guarantees of an unvisited body."
		],
		"current_body": null,
		"freshness_policy": null,
		"identity_encoding": "Use scoped identity version1 decimal strings; numeric body_id fields are compatibility-only.",
		"journal_coverage": {
			"bodies_retained": 0,
			"complete": false,
			"max_bodies": 128,
			"scope": "current_confirmed_system",
			"truncated": false
		},
		"last_scanned_body": null,
		"processed_through": 0,
		"public_catalog": {
			"reason": "not implemented in this endpoint",
			"status": "unavailable"
		},
		"receipt_evidence": "Receipt times belong to each retained evidence event; missing legacy receipts remain unknown. Receipt time does not establish source freshness.",
		"received_through": 0,
		"schema_version": 2,
		"selected_target": {
			"reason": "UI selection is not observed by supported journal events",
			"status": "unsupported"
		},
		"stale": null,
		"system": null,
		"transport_gap": false
	},
	"cargo": {
		"caveat": "The hold as the game last wrote it to Cargo.json. vessel is the game's word: while it is SRV, the file lists the SRV's cargo and says nothing about the ship's. items null is unknown; an empty list is an empty hold. A commodity has one row for each mission it belongs to. category is null for a commodity that the catalog lacks. written_at is the game's time.",
		"file": {
			"status": "not_captured"
		},
		"items": null,
		"schema_version": 1,
		"total_count": null,
		"unreadable_rows": 0,
		"vessel": null
	},
	"communityGoals": {
		"as_of": "2026-01-02T12:00:00Z",
		"caveat": "Joined goals are ordered by deadline (expiry), soonest first. Their numbers are as old as listed.observed_at, the CommunityGoal that gave them, because other players keep contributing. null is unknown, not zero: a joined goal has null numbers until the next CommunityGoal, and tier_reached and bonus are null in a listed goal that has reached no tier. past_deadline compares expiry with as_of, the server's clock. status not_listed means that a later list left the goal out without a captured discard or reward. reward is the latest CommunityGoalReward; null means none was captured. For not_listed goals, end_may_be_missed warns of a possible lost payout or discard even after membership is current. Read coverage first: may_be_outdated means that a lost, unreadable or malformed record may have changed a goal, until the next readable CommunityGoal.",
		"coverage": {
			"may_be_outdated": true,
			"omitted": {
				"ended_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"transport_gap": false
		},
		"ended": [],
		"joined": [],
		"last_list": null,
		"limits": {
			"ended_goals": 32,
			"joined_goals": 16,
			"text_bytes": 256
		},
		"schema_version": 1
	},
	"context": {
		"confirmed_location": null,
		"freshness_policy": null,
		"location_confidence": "unknown",
		"malformed_events": 0,
		"parser_version": 5,
		"processed_through": 0,
		"received_through": 0,
		"schema_version": 2,
		"stale": null,
		"transport_gap": false,
		"unknown_events": 0,
		"warnings": []
	},
	"endedMissions": {
		"caveat": "Expiry is compared with as_of, the server's clock. An expired mission stays open until the journal ends it or a later list leaves it out. With accepted null, every other null detail is unknown, not absent. The journal doesn't count kills or other progress, except cargo at a mission depot.",
		"coverage": {
			"missions_may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"older_ended_missions": 0,
				"open_missions": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"ended_missions": 256,
			"open_missions": 256,
			"page_rows": 50
		},
		"missions": {
			"as_of": "2026-01-02T12:00:00Z",
			"ended": 0,
			"expired": 0,
			"last_listed": null,
			"offered_reward": {
				"credits": null,
				"missions_without_stated_reward": 0
			},
			"open": 0
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "ended"
		},
		"schema_version": 1
	},
	"engineers": {
		"caveat": "progress is the game's word: Known, Invited, Acquainted, Unlocked or Barred. null is unknown, not a refusal. grade is the grade this engineer gives access to, and next_grade_percent the way to the next one; null is unknown or not stated, not zero. The game lists engineers at game start and one engineer after a change. An engineer that is missing here was not named by the game: that is no stated progress, not a statement that the engineer is undiscovered. last_listed null means that no full list was captured.",
		"coverage": {
			"may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"transport_gap": false
		},
		"engineers": [],
		"last_listed": null,
		"limits": {
			"engineers": 256
		},
		"schema_version": 1
	},
	"factions": {
		"caveat": "The game reports this reputation only when the commander arrives in a system, for the factions there. Each value is as old as its reported event: it can have changed since, and no event says so. A faction that is missing has an unknown reputation, not a neutral one. reputation is on the game's scale of -100 to +100, and standing is the game's word for it. changed is the first report with this value; a value lost from the bounded index starts again. Rows have the latest change first.",
		"coverage": {
			"omitted": {
				"factions_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"reports_may_be_missing": false,
			"transport_gap": false
		},
		"limits": {
			"factions": 20000,
			"page_rows": 100
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "factions"
		},
		"schema_version": 1
	},
	"fittedModules": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"ships_may_be_outdated": true,
			"stored_modules_may_be_outdated": true,
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "modules"
		},
		"schema_version": 1,
		"ship": null,
		"ships": {
			"active_ship_id": null,
			"active_source": null,
			"former_total": 0,
			"last_listed": null,
			"total": 0
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": null,
			"total": 0
		}
	},
	"inventory": {
		"category_complete": {},
		"category_status": {
			"Encoded": {
				"complete": null,
				"confidence": "unknown",
				"evidence": null,
				"receipt_age_seconds": null,
				"receipt_age_status": "unknown",
				"source_age_seconds": null,
				"source_age_status": "unknown",
				"stale": null
			},
			"Manufactured": {
				"complete": null,
				"confidence": "unknown",
				"evidence": null,
				"receipt_age_seconds": null,
				"receipt_age_status": "unknown",
				"source_age_seconds": null,
				"source_age_status": "unknown",
				"stale": null
			},
			"Raw": {
				"complete": null,
				"confidence": "unknown",
				"evidence": null,
				"receipt_age_seconds": null,
				"receipt_age_status": "unknown",
				"source_age_seconds": null,
				"source_age_status": "unknown",
				"stale": null
			}
		},
		"freshness_policy": null,
		"interpretation": "Confidence describes counts in the applied journal prefix. Category evidence is its latest understood inventory event. Missing evidence/source time stays unknown; receipt time is not source freshness. No stale threshold is configured.",
		"materials": {},
		"observed_at": null,
		"observed_at_scope": "latest_inventory_event_across_categories_legacy_field",
		"processed_through": "0",
		"received_through": "0",
		"schema_version": 2,
		"stale": null,
		"transport_gap": false,
		"warnings": []
	},
	"openMissions": {
		"caveat": "Expiry is compared with as_of, the server's clock. An expired mission stays open until the journal ends it or a later list leaves it out. With accepted null, every other null detail is unknown, not absent. The journal doesn't count kills or other progress, except cargo at a mission depot.",
		"coverage": {
			"missions_may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"older_ended_missions": 0,
				"open_missions": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"ended_missions": 256,
			"open_missions": 256,
			"page_rows": 50
		},
		"missions": {
			"as_of": "2026-01-02T12:00:00Z",
			"ended": 0,
			"expired": 0,
			"last_listed": null,
			"offered_reward": {
				"credits": null,
				"missions_without_stated_reward": 0
			},
			"open": 0
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "open"
		},
		"schema_version": 1
	},
	"opportunities": {
		"caveat": "Private journal-derived suggestions, not guaranteed species, yields, bonuses or first footfall. Missing footfall flags remain unknown; reported absence is unreliable in populated systems.",
		"opportunities": [],
		"processed_through": 0,
		"rule_version": 1,
		"speech_delivery": "external_client",
		"speech_enabled": false,
		"system_address": null,
		"transport_gap": false
	},
	"powerplay": {
		"caveat": "status is unknown until a Powerplay statement, join, defection, departure or merit or rank event; the read never infers a pledge from a missing statement. Each fact has the event, sequence and game time that stated it: rank, merits and time_pledged_seconds are as old as their source, and time_pledged_seconds is only written by the Powerplay statement at game start. null is unknown, not zero: a join or defection starts a pledge whose rank, merits and time are null until stated. PowerplayMerits names no activity, so gains give merits by time and the system the commander was in when it was recorded, never the activity that earned them; system is null when unknown or when a record was missed since the commander arrived. Each stated total (Powerplay or PowerplayMerits) is checked against the previous total plus every gain since, including gains beyond the kept list: difference is stated minus expected, and null when it can't be known (no previous total, an unknown amount, a new pledge, or a record missed since). Each comparison names its power. discrepancies keeps the latest totals that disagreed. Read coverage first: a *_may_be_outdated flag means that a lost, unreadable or malformed record may have changed it, until the next event that states it.",
		"coverage": {
			"may_be_outdated": true,
			"merits_may_be_outdated": true,
			"omitted": {
				"discrepancies_dropped": 0,
				"gains_dropped": 0,
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"pledge_may_be_outdated": true,
			"processed_through": "0",
			"rank_may_be_outdated": true,
			"received_through": "0",
			"time_pledged_may_be_outdated": true,
			"transport_gap": false
		},
		"departure": null,
		"discrepancies": [],
		"gains": [],
		"last_check": null,
		"limits": {
			"discrepancies": 16,
			"gains": 64,
			"text_bytes": 256
		},
		"pledge": null,
		"schema_version": 1,
		"settled_by": null,
		"status": "unknown"
	},
	"profile": {
		"caveat": "credits and loan are what the last LoadGame stated when a game started, not the current balance: later income and spending are not added. game_mode is the game's word in the same event, such as Open, Solo or Group. totals are the lifetime totals that the game wrote to Statistics at a game start: credits, distances in light-years (_ly), seconds (_seconds) and counts. In credits, which can have a fraction, are current_wealth, spent_on_*, total_fines, total_bounties, highest_bounty and every name with profit, payout, reward or transaction. Every other name without _ly or _seconds is a count, also combat_bonds, on_foot_combat_bonds, bounties_received, organic_data and first_logged; notoriety is a level. combat_bonds leaves out on_foot_combat_bonds, and on-foot kills are not read. null is unknown, not zero, and totals is null when no Statistics was captured. unreadable_totals names totals, and unreadable_fields fields of that LoadGame, whose value was there but unusable. Each fact has the event, sequence and game time that stated it. credits_may_be_outdated and totals_may_be_outdated mean that a lost, unreadable or malformed record may have held a later statement; they don't say whether money moved since.",
		"coverage": {
			"credits_may_be_outdated": true,
			"may_be_outdated": true,
			"name_may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"starts_dropped": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"totals_may_be_outdated": true,
			"transport_gap": false
		},
		"credits": null,
		"credits_source": null,
		"game_mode": null,
		"game_mode_source": null,
		"loan": null,
		"name": null,
		"name_source": null,
		"schema_version": 1,
		"totals": null,
		"totals_source": null,
		"unreadable_fields": [],
		"unreadable_totals": []
	},
	"ranks": {
		"caveat": "rank is the game's number. name is the journal appendix label or null for an unlisted kind or number. kind and superpower are the game's own field names. progress_percent is the way to the next rank; null is unknown, not zero, as after a promotion until the next Progress. reputation is on the game's scale of -100 to +100, and standing is the game's word for it. Each fact has the event, sequence and game time that stated it. Rank, Progress and Reputation are written at game start, so a value can be from an earlier session. Read coverage first: a *_may_be_outdated flag means that a lost, unreadable or malformed record may have changed it, until the next statement of that kind.",
		"coverage": {
			"may_be_outdated": true,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"progress_may_be_outdated": true,
			"ranks_may_be_outdated": true,
			"received_through": "0",
			"reputation_may_be_outdated": true,
			"transport_gap": false
		},
		"limits": {
			"fields": 16
		},
		"ranks": [],
		"reputation": [],
		"schema_version": 1,
		"statements": {
			"progress": null,
			"rank": null,
			"reputation": null
		}
	},
	"routeCheck": {
		"baseline": null,
		"caveat": "Plotting proves that a system exists, with its address, position and star class. It takes a visit to learn its bodies. This compares with the public catalog only: people explore without sending reports, so a system that was missing can have been visited, and none of this promises credit for a first discovery.",
		"compared_with": null,
		"coverage": {
			"history_truncated": false,
			"processed_through": "0",
			"received_through": "0",
			"transport_gap": false
		},
		"current_status": "never_captured",
		"page": null,
		"route": null,
		"schema_version": 1,
		"summary": null
	},
	"routes": {
		"coverage": {
			"history_truncated": false,
			"processed_through": "0",
			"received_through": "0",
			"transport_gap": false
		},
		"limit": 64,
		"routes": []
	},
	"shipLocker": {
		"categories": {
			"components": null,
			"consumables": null,
			"data": null,
			"items": null
		},
		"caveat": "The ship locker as the game last wrote it to ShipLocker.json, without the backpack. A category that is null is unknown; an empty list is empty. An item has one row, and one more for each mission it belongs to; the game's separate rows for the commanders it was taken from are added up. written_at is the game's time.",
		"file": {
			"status": "not_captured"
		},
		"schema_version": 1,
		"unreadable_rows": 0
	},
	"ships": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"ships_may_be_outdated": true,
			"stored_modules_may_be_outdated": true,
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "ships"
		},
		"schema_version": 1,
		"ships": {
			"active_ship_id": null,
			"active_source": null,
			"former_total": 0,
			"last_listed": null,
			"total": 0
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": null,
			"total": 0
		}
	},
	"storedModules": {
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
		"coverage": {
			"omitted": {
				"former_ships": 0,
				"invalid_events": 0,
				"market_names": 0,
				"ships": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"ships_may_be_outdated": true,
			"stored_modules_may_be_outdated": true,
			"transport_gap": false,
			"truncated": false
		},
		"limits": {
			"former_ships": 256,
			"modules_per_ship": 256,
			"page_rows": 50,
			"ships": 1000,
			"stored_modules": 2000
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "stored_modules"
		},
		"schema_version": 1,
		"ships": {
			"active_ship_id": null,
			"active_source": null,
			"former_total": 0,
			"last_listed": null,
			"total": 0
		},
		"stored_modules": {
			"changed_since": null,
			"last_listed": null,
			"total": 0
		}
	},
	"survey": {
		"caveat": "current_system is null when no arrival was captured since the last commander reset; that is unknown, not nowhere. body_count is BodyCount from FSSDiscoveryScan: stars and planets without belt clusters and rings, so bodies_found counts only stars and planets. Without a captured discovery scan, body_count, bodies_not_found and usually complete are null. found_by separates the commander's detailed scans from automatic scans and from the navigation beacon. Read may_be_outdated first: a lost record may have held a scan.",
		"coverage": {
			"current_system_may_be_outdated": false,
			"index_truncated": false,
			"indexed_body_keys": 0,
			"indexed_systems": 0,
			"omitted": {
				"invalid_events": 0,
				"unreadable_lines": 0,
				"unscoped_scans": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"transport_gap": false
		},
		"current_system": null,
		"limits": {
			"body_keys": 1000000,
			"systems": 262144
		},
		"schema_version": 1
	},
	"unsold": {
		"caveat": "Estimates are usually lower than the real payout, mostly because unscanned bodies are credited only the minimum. Items without a value are counted, never priced at zero. After a death on foot, in an SRV or in an unclear place, exobiology data counts as lost and exploration data stays held, marked as possibly lost.",
		"coverage": {
			"holdings_may_be_overstated": false,
			"omitted": {
				"discovery_scans": 0,
				"invalid_events": 0,
				"invalid_sales": 0,
				"losses": 0,
				"sales": 0,
				"species_values": 0,
				"system_names": 0,
				"unreadable_lines": 0,
				"unsold_bodies": 0,
				"unsold_organisms": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"transport_gap": false,
			"truncated": false
		},
		"estimate_excludes": [
			"discovery_scan_credit_above_minimum_for_unscanned_bodies",
			"full_system_bonuses_for_first_discoverer",
			"first_logged_bonus"
		],
		"limits": {
			"losses": 64,
			"sales": 256,
			"unsold_bodies": 100000,
			"unsold_organisms": 10000
		},
		"schema_version": 1,
		"unsold": {
			"discovery_scan_only_systems": 0,
			"estimated_credits": null,
			"exobiology": {
				"estimated_credits": null,
				"logged_flag_unknown": 0,
				"oldest": null,
				"organisms": 0,
				"possible_first_logged_bonus": null,
				"unvalued_organisms": {}
			},
			"exploration": {
				"bodies": 0,
				"body_credits": null,
				"bonus_flags_unknown": 0,
				"discovery_scan_credits": null,
				"estimated_credits": null,
				"mapped_bodies": 0,
				"minimum_credit_bodies": 0,
				"oldest": null,
				"possibly_lost_systems": 0,
				"possibly_sold_systems": 0,
				"systems": 0,
				"uncertain_credits": null,
				"unvalued_bodies": {}
			},
			"last_death": null,
			"oldest": null
		}
	},
	"wealth": {
		"caveat": "One row for each captured LoadGame, the latest first. A Statistics that has no LoadGame of its own, because a record was lost or a second one followed the same LoadGame, has a row with null credits. credits and loan are what LoadGame stated, and current_wealth is what the following Statistics counts as everything the commander owns. null is unknown, not zero. No event states either between game starts, so nothing here is calculated from income or spending.",
		"coverage": {
			"omitted": {
				"invalid_events": 0,
				"starts_dropped": 0,
				"unreadable_lines": 0
			},
			"processed_through": "0",
			"received_through": "0",
			"starts_may_be_missing": false,
			"transport_gap": false
		},
		"limits": {
			"game_starts": 10000,
			"page_rows": 250
		},
		"page": {
			"next_offset": null,
			"offset": 0,
			"rows": [],
			"total": 0,
			"view": "game_starts"
		},
		"schema_version": 1
	}
};
