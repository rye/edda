use super::super::baselines::tests::{plotted, snapshot};
use super::*;
use edd_journal_protocol::route_history::RouteSnapshotObservation;

/// All routes here are plotted in this minute.
const PLOT: i64 = 1_767_225_600;
const DUMP: i64 = PLOT - 86_400;

fn history(files: &[(&str, &[u64])]) -> RouteSnapshotHistory {
	RouteSnapshotHistory {
		truncated: false,
		observations: files
			.iter()
			.map(|(timestamp, addresses)| RouteSnapshotObservation {
				snapshot: snapshot(&plotted(timestamp, addresses), 1),
				received_at_unix: 1,
			})
			.collect(),
	}
}

fn ids(history: &RouteSnapshotHistory) -> Vec<String> {
	let files = history.observations.iter();
	files
		.map(|file| FileRoute::parse(file).unwrap().id())
		.collect()
}

fn known() -> KnownSystem {
	KnownSystem {
		stored_before_plot: false,
		updated_at: None,
		oldest_report_at: None,
		state: "undated".into(),
		reported_total: None,
		cataloged: 0,
		lacking_detail: 0,
		route_only: true,
	}
}

fn dated(state: &str, oldest: i64, newest: i64) -> KnownSystem {
	KnownSystem {
		stored_before_plot: oldest < PLOT,
		updated_at: Some(newest),
		oldest_report_at: Some(oldest),
		state: state.into(),
		route_only: false,
		..known()
	}
}

fn baseline(
	route_id: &str,
	dump_loaded_at: Option<i64>,
	systems: &[(u64, Option<KnownSystem>)],
) -> RouteBaseline {
	let systems = systems.iter().cloned();
	RouteBaseline {
		route_id: route_id.into(),
		plotted_at: PLOT,
		checks: vec![RouteCheck {
			at: PLOT + 3,
			dump_loaded_at,
			merged_at: Some(PLOT + 1),
		}],
		systems: systems
			.map(|(address, known)| {
				let system = CheckedSystem {
					check: 0,
					known,
					absent_at: None,
				};
				(address, system)
			})
			.collect(),
	}
}

fn read(history: &RouteSnapshotHistory, evidence: &Evidence, query: &Query) -> Option<Value> {
	let journal = RouteJournal::default();
	view(
		&journal,
		history,
		evidence,
		query,
		Position::at(0, 0, false),
	)
}

fn stored(routes: Vec<RouteBaseline>) -> Evidence {
	Evidence::Stored(RouteBaselines {
		evicted_through: None,
		routes,
	})
}

#[test]
fn every_kind_of_evidence_has_one_class() {
	let check = |dump_loaded_at| RouteCheck {
		at: PLOT + 3,
		dump_loaded_at,
		merged_at: None,
	};
	let verdict = |dump, known| {
		let system = CheckedSystem {
			check: 0,
			known,
			absent_at: None,
		};
		classify(PLOT, &check(dump), &system)
	};
	let doubt = |doubt| (Class::Uncertain, Some(doubt));
	let before = PLOT - 10;
	let after = PLOT + 1;

	assert_eq!(verdict(Some(DUMP), None), (Class::NotInCatalog, None));
	let late = KnownSystem {
		stored_before_plot: false,
		..dated("count_matches", before, before)
	};
	assert_eq!(
		verdict(Some(DUMP), Some(late)),
		doubt(Doubt::MayHaveComeFromPlot)
	);
	let early = RouteCheck {
		at: before,
		..check(Some(DUMP))
	};
	let missing = CheckedSystem {
		check: 0,
		known: None,
		absent_at: None,
	};
	assert_eq!(
		classify(PLOT, &early, &missing),
		doubt(Doubt::CatalogIncomplete)
	);
	// Without a whole dump from before the plot, a missing system says nothing.
	for dump in [None, Some(after)] {
		assert_eq!(verdict(dump, None), doubt(Doubt::CatalogIncomplete));
	}

	// Nobody was there. That alone doesn't tell when the route named it.
	assert_eq!(
		verdict(Some(DUMP), Some(known())),
		doubt(Doubt::MayHaveComeFromPlot)
	);
	let old = KnownSystem {
		stored_before_plot: true,
		..known()
	};
	assert_eq!(
		verdict(Some(DUMP), Some(old.clone())),
		(Class::RouteOnly, None)
	);
	let carrier = KnownSystem {
		route_only: false,
		..old
	};
	assert_eq!(
		verdict(Some(DUMP), Some(carrier)),
		doubt(Doubt::UndatedFacts)
	);

	for state in [
		"no_total",
		"missing_bodies",
		"zero_total",
		"inconsistent",
		"count_matches",
	] {
		let expected = if state == "count_matches" {
			Class::CountMatches
		} else {
			Class::SurveyIncomplete
		};
		assert_eq!(
			verdict(Some(DUMP), Some(dated(state, before, before))),
			(expected, None),
			"{state}"
		);
		// The report at the very second of the plot was made before the public one.
		assert_eq!(
			verdict(Some(DUMP), Some(dated(state, before, PLOT))).0,
			expected
		);
		assert_eq!(
			verdict(Some(DUMP), Some(dated(state, before, after))),
			doubt(Doubt::ReportedSincePlot)
		);
		assert_eq!(
			verdict(Some(DUMP), Some(dated(state, after, after))),
			doubt(Doubt::MayHaveComeFromPlot)
		);
	}
}

#[test]
fn jumps_and_unique_systems_are_counted_apart() {
	// The route starts in 1 and comes through 1 and 2 twice.
	let history = history(&[("2026-01-01T00:00:00Z", &[1, 2, 3, 1, 2, u64::MAX])]);
	let id = &ids(&history)[0];
	let evidence = stored(vec![baseline(
		id,
		Some(DUMP),
		&[
			(1, Some(dated("count_matches", DUMP, DUMP))),
			(2, None),
			(3, Some(known())),
		],
	)]);
	let answer = read(&history, &evidence, &Query::default()).unwrap();
	assert_eq!(answer["current_status"], "active");
	assert_eq!(&answer["route"]["route_id"], id);
	assert_eq!(answer["route"]["plotted_at"], "2026-01-01T00:00:00Z");
	let summary = &answer["summary"];
	assert_eq!(summary["jumps"], 5);
	assert_eq!(summary["systems"], 4);
	assert_eq!(
		summary["classes"],
		json!({
			// The start is a system of the route, and getting there is no jump of it.
			"count_matches": {"jumps": 1, "systems": 1},
			"not_in_catalog": {"jumps": 2, "systems": 1},
			"route_only": {"jumps": 0, "systems": 0},
			"survey_incomplete": {"jumps": 0, "systems": 0},
			"uncertain": {"jumps": 2, "systems": 2},
		})
	);
	assert_eq!(
		summary["uncertain_because"],
		json!({
			"may_have_come_from_plot": {"jumps": 1, "systems": 1},
			"not_checked": {"jumps": 1, "systems": 1},
		})
	);
	// The last address is too large for the catalog, so it stays unknown.
	assert_eq!(answer["baseline"]["status"], "complete");
	let waypoints = answer["page"]["rows"].as_array().unwrap();
	let addresses: Vec<_> = waypoints.iter().map(|at| &at["system_address"]).collect();
	assert_eq!(addresses, ["1", "2", "3", "1", "2", "18446744073709551615"]);
	assert_eq!(waypoints[0]["is_start"], true);
	assert_eq!(waypoints[3]["is_start"], false);
	assert_eq!(waypoints[1]["class"], "not_in_catalog");
	assert_eq!(waypoints[1]["checked_at"], "2026-01-01T00:00:03Z");
	assert!(waypoints[1]["catalog"].is_null());
	assert_eq!(waypoints[5]["uncertain_because"], "not_checked");

	// Every page has the summary of the whole route.
	let mut listed = Vec::new();
	let mut offset = Some(0);
	while let Some(from) = offset {
		let page = read(
			&history,
			&evidence,
			&Query {
				route_id: Some(id.clone()),
				offset: Some(from),
				limit: Some(4),
				..Query::default()
			},
		)
		.unwrap();
		assert_eq!(&page["summary"], summary);
		listed.extend(page["page"]["rows"].as_array().unwrap().clone());
		offset = page["page"]["next_offset"]
			.as_u64()
			.map(|next| next.try_into().unwrap());
	}
	assert_eq!(&listed, waypoints);
}

#[test]
fn without_a_baseline_nothing_counts_as_new() {
	let history = history(&[("2026-01-01T00:00:00Z", &[1, 2])]);
	let evicted = Evidence::Stored(RouteBaselines {
		evicted_through: Some(PLOT),
		routes: Vec::new(),
	});
	let part = stored(vec![baseline(&ids(&history)[0], Some(DUMP), &[(1, None)])]);
	for (evidence, status, uncertain) in [
		(Evidence::NotConfigured, "not_configured", 2),
		(Evidence::from(None), "unreadable", 2),
		(stored(Vec::new()), "pending", 2),
		(evicted, "not_retained", 2),
		(part, "partial", 1),
	] {
		let answer = read(&history, &evidence, &Query::default()).unwrap();
		assert_eq!(answer["baseline"]["status"], status);
		let classes = &answer["summary"]["classes"];
		assert_eq!(classes["uncertain"]["systems"], uncertain, "{status}");
		assert_eq!(classes["not_in_catalog"]["systems"], 2 - uncertain);
	}
}

#[test]
fn two_plots_compare_before_either_is_flown() {
	let mut history = history(&[
		("2026-01-01T00:00:00Z", &[1, 2, 3]),
		("2026-01-01T00:02:00Z", &[1, 3, 4, 5]),
	]);
	let both = ids(&history);
	let old = dated("count_matches", DUMP, DUMP);
	let mut second = baseline(
		&both[1],
		Some(DUMP),
		&[
			(1, Some(old.clone())),
			(3, Some(known())),
			(4, None),
			(5, None),
		],
	);
	second.systems.get_mut(&3).unwrap().absent_at = Some(PLOT + 3);
	let evidence = stored(vec![
		baseline(
			&both[0],
			Some(DUMP),
			&[(1, Some(old)), (2, None), (3, None)],
		),
		second,
	]);
	let query = Query {
		compare_to: Some(both[0].clone()),
		..Query::default()
	};
	let answer = read(&history, &evidence, &query).unwrap();
	assert_eq!(answer["route"]["route_id"], both[1]);
	assert_eq!(answer["summary"]["classes"]["not_in_catalog"]["jumps"], 2);
	// The first plot can have made it public, and the second says so.
	assert_eq!(
		answer["summary"]["absent_at_earlier_check"],
		json!({"jumps": 1, "systems": 1})
	);
	assert_eq!(
		answer["page"]["rows"][1]["absent_at_earlier_check"],
		"2026-01-01T00:00:03Z"
	);
	let other = &answer["compared_with"];
	assert_eq!(other["route"]["route_id"], both[0]);
	assert_eq!(other["route"]["end_reason"], "replotted");
	assert_eq!(other["summary"]["classes"]["not_in_catalog"]["jumps"], 2);
	assert_eq!(other["shared_systems"], 2);
	let shared = answer["page"]["rows"].as_array().unwrap().iter();
	let shared: Vec<_> = shared.map(|at| at["on_other_route"] == true).collect();
	assert_eq!(shared, [true, true, false, false]);

	// A cleared route is no longer current, and can still be read by its identity.
	history.observations.push(RouteSnapshotObservation {
		snapshot: snapshot(&plotted("2026-01-01T00:03:00Z", &[]), 1),
		received_at_unix: 1,
	});
	let cleared = read(&history, &evidence, &Query::default()).unwrap();
	assert_eq!(cleared["current_status"], "cleared");
	assert!(cleared["route"].is_null() && cleared["summary"].is_null());
	let named = Query {
		route_id: Some(both[1].clone()),
		..Query::default()
	};
	let named = read(&history, &evidence, &named).unwrap();
	assert_eq!(named["summary"], answer["summary"]);
	let unknown = Query {
		route_id: Some("elsewhere".into()),
		..Query::default()
	};
	assert!(read(&history, &evidence, &unknown).is_none());
}
