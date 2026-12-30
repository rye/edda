use super::*;
use crate::{
	DEFAULT_RADIUS, WHOLE_GALAXY,
	measure::{KINDS, Meter, Shape},
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// Enough to be 95 % sure of 99 % without a miss.
const ENOUGH: usize = 299;

fn at(hour: u32) -> DateTime<Utc> {
	DateTime::from_timestamp(1_800_000_000 + i64::from(hour) * 3600, 0).expect("a time")
}

fn criteria() -> Criteria {
	Criteria {
		max_latency_ms: 250.0,
		max_statements: 10,
		max_blocks: 1000,
		min_share_within: 0.99,
		confidence: 0.95,
		min_samples: ENOUGH,
		min_clients: 4,
		max_evidence_age_hours: 48,
		max_environment_age_minutes: 30,
		max_size_change: 1.2,
	}
}

fn environment(read_at: DateTime<Utc>) -> Environment {
	Environment {
		read_at,
		deployment: "small server".into(),
		postgres: 180_001,
		migrations: BTreeSet::from([69, 70]),
		indexes: BTreeSet::from(["CREATE INDEX body_class".into()]),
		settings: BTreeMap::from([("work_mem".into(), "4096".into())]),
		table_bytes: BTreeMap::from([("body".into(), 100 << 20), ("terms".into(), 8192)]),
	}
}

fn request() -> Value {
	json!({"center": [1.0, 2.0, 3.0], "radius_ly": 50, "limit": 5,
		"filter": {"classes": ["rocky_body"], "landable": true}})
}

fn read(kind: &str, request: &Value) -> Result<Candidate, Reason> {
	Candidate::read(kind, request.to_string().as_bytes())
}

fn sample(phase: Phase) -> Sample {
	Sample {
		phase,
		end: End::Complete,
		latency_ms: 20.0,
		statements: 3,
		shells: 1,
		searches: 1,
		rows: 5,
		blocks: Some(100),
	}
}

fn samples(count: usize) -> Vec<Sample> {
	let phases = Phase::ALL.into_iter();
	phases
		.flat_map(|phase| (0..count).map(move |_| sample(phase)))
		.collect()
}

fn record(samples: Vec<Sample>) -> Record {
	Record {
		question: read("bodies", &request()).expect("a request").question,
		region: Region {
			center: [0.0; 3],
			within_ly: 20.0,
		},
		strategy_revision: strategy_revision("bodies").expect("a kind"),
		systems_nearby: Nearby {
			fewest: 900,
			most: 1100,
		},
		strategies: BTreeSet::from(["walk".into()]),
		stops: BTreeSet::from(["enough_rows".into()]),
		access: BTreeSet::from(["body_class".into()]),
		samples,
	}
}

fn run(measured_at: DateTime<Utc>, record: Record) -> Run {
	Run {
		measured_at,
		data: Data::GalaxyCopy,
		environment: environment(measured_at),
		search_time_ms: 4000,
		clients: 8,
		connections: 2,
		records: vec![record],
	}
}

/// Evidence that proves [`request`] at hour 1.
fn proven() -> Book {
	Book {
		runs: vec![run(at(0), record(samples(ENOUGH)))],
		..Book::default()
	}
}

fn reason_for(kind: &str, request: &Value, book: &Book) -> Reason {
	let environment = environment(at(1));
	let present = Present {
		at: at(1),
		environment: Some(&environment),
	};
	let decision = classify(
		kind,
		request.to_string().as_bytes(),
		book,
		&criteria(),
		present,
	);
	assert_eq!(decision.verdict, decision.reason.verdict());
	decision.reason
}

fn reason(book: &Book) -> Reason {
	reason_for("bodies", &request(), book)
}

/// The reason after a change to every sample of a phase from the given one on.
fn reason_with(phase: Phase, count: usize, change: impl Fn(&mut Sample)) -> Reason {
	let mut book = proven();
	let samples = book.runs[0].records[0].samples.iter_mut();
	samples
		.filter(|sample| sample.phase == phase)
		.take(count)
		.for_each(change);
	reason(&book)
}

#[test]
fn enough_good_samples_prove_the_same_question_nearby() {
	let environment = environment(at(1));
	let present = Present {
		at: at(1),
		environment: Some(&environment),
	};
	let body = request().to_string();
	let decision = classify("bodies", body.as_bytes(), &proven(), &criteria(), present);
	assert_eq!(decision.verdict, Verdict::ProvenWithinBounds);
	assert_eq!(decision.measured_at, Some(at(0)));
	assert_eq!(decision.measured.len(), 3);
	assert_eq!(decision.measured[0].max_blocks, Some(100));
	let text = serde_json::to_string(&decision).expect("json");
	assert!(text.starts_with(r#"{"verdict":"proven_within_bounds","reason":"measured""#));
	assert!(!text.contains("rocky"), "a decision repeats no filter");

	// The way a request is written makes no difference.
	let written_out = json!({"limit": 5, "radius_ly": 50.0, "center": [-4, 0, 0],
		"filter": {"order": "distance", "landable": true, "classes": ["rocky_body"], "no_footfall": false}});
	assert_eq!(
		reason_for("bodies", &written_out, &proven()),
		Reason::Measured
	);
	let candidate = read("bodies", &request()).expect("a request");
	assert_eq!(read("bodies", &candidate.request()), Ok(candidate));
}

#[test]
fn what_was_not_measured_stays_unqualified() {
	let reason_after = |change: &dyn Fn(&mut Value)| {
		let mut request = request();
		change(&mut request);
		reason_for("bodies", &request, &proven())
	};
	// One more filter, one less, another value, order, radius or limit.
	let changes: [&dyn Fn(&mut Value); 8] = [
		&|r| r["filter"]["min_gravity_g"] = json!(1.0),
		&|r| r["filter"]["volcanic"] = json!(true),
		&|r| r["filter"] = json!({"landable": true}),
		&|r| r["filter"]["classes"] = json!(["earthlike_world"]),
		&|r| r["filter"]["order"] = json!("gravity"),
		&|r| r["radius_ly"] = json!(50.1),
		&|r| r["radius_ly"] = json!(10),
		&|r| r["limit"] = json!(4),
	];
	for change in changes {
		assert_eq!(reason_after(change), Reason::NotMeasured);
	}
	assert_eq!(
		reason_after(&|r| r["center"] = json!([0, 0, 21])),
		Reason::NotMeasuredHere
	);
	assert_eq!(reason(&Book::default()), Reason::NotMeasured);

	// The report on requests can't tell these two apart, so it can't qualify either.
	let mut rare = request();
	rare["filter"]["classes"] = json!(["earthlike_world"]);
	let shape = |request: &Value| Shape::read("bodies", request.to_string().as_bytes());
	assert_eq!(shape(&rare), shape(&request()));
	assert_ne!(
		reason_for("bodies", &rare, &proven()),
		reason(&proven()),
		"but a decision does"
	);
}

#[test]
fn nested_filters_count_too() {
	let request = |class: &str| json!({"center": [0, 0, 0], "filter": {"bodies": [{"min_count": 2, "like": {"classes": [class]}}]}});
	let mut book = proven();
	let record = &mut book.runs[0].records[0];
	record.question = read("systems", &request("rocky_body"))
		.expect("a request")
		.question;
	record.strategy_revision = strategy_revision("systems").expect("a kind");
	assert_eq!(
		reason_for("systems", &request("rocky_body"), &book),
		Reason::Measured
	);
	assert_eq!(
		reason_for("systems", &request("water_world"), &book),
		Reason::NotMeasured
	);
}

#[test]
fn requests_that_nothing_can_be_known_about_are_told_apart() {
	let of = |kind, request| read(kind, &request).unwrap_err();
	let center = [0, 0, 0];
	for (kind, request, expected) in [
		("boxel-gaps", json!({}), Reason::UnknownSearch),
		("terms", json!({}), Reason::UnknownSearch),
		("route", json!({}), Reason::UnknownSearch),
		(
			"bodies",
			json!({"center": center, "filter": {"made_up": 1}}),
			Reason::InvalidRequest,
		),
		(
			"bodies",
			json!({"center": center, "public": true}),
			Reason::InvalidRequest,
		),
		(
			"bodies",
			json!({"center": center, "limit": 0}),
			Reason::InvalidRequest,
		),
		(
			"bodies",
			json!({"center": center, "radius_ly": 1e9}),
			Reason::InvalidRequest,
		),
		(
			"bodies",
			json!({"center": center, "near_system": "Sol"}),
			Reason::InvalidRequest,
		),
		(
			"bodies",
			json!({"near_system": "Sol"}),
			Reason::PlaceNotResolved,
		),
		("bodies", json!({}), Reason::NeedsPrivateData),
		(
			"bodies",
			json!({"center": center, "filter": {"hide_completed": true}}),
			Reason::NeedsPrivateData,
		),
		(
			"systems",
			json!({"center": center, "filter": {"bodies": [{"like": {"hide_completed": true}}]}}),
			Reason::NeedsPrivateData,
		),
		(
			"stations",
			json!({"center": center, "filter": {"max_broker_evidence_age_hours": 5}}),
			Reason::NeedsPrivateData,
		),
		(
			"markets",
			json!({"center": center, "filter": {"station": {"technology_broker_type": "human"}}}),
			Reason::NeedsPrivateData,
		),
	] {
		assert_eq!(of(kind, request.clone()), expected, "{kind} {request}");
		assert_eq!(expected.verdict(), Verdict::InsufficientEvidence);
	}
	assert_eq!(
		Candidate::read("bodies", b"not json"),
		Err(Reason::InvalidRequest)
	);
}

#[test]
fn every_search_can_be_read_and_has_a_revision() {
	assert_eq!(REVISIONS.map(|(kind, _)| kind), KINDS);
	for kind in KINDS {
		let candidate = read(kind, &json!({"center": [0, 0, 0]})).expect(kind);
		assert_eq!(
			(candidate.question.radius_ly, candidate.question.limit),
			(DEFAULT_RADIUS, 20)
		);
		assert!(
			candidate
				.question
				.filter
				.as_object()
				.is_some_and(|filter| !filter.is_empty()),
			"{kind} has its defaults"
		);
	}
	let by_name = json!({"center": [0, 0, 0], "filter": {"name_prefix": "Col"}});
	assert_eq!(
		read("systems", &by_name)
			.expect("a request")
			.question
			.radius_ly,
		WHOLE_GALAXY
	);
}

#[test]
fn a_book_survives_being_written_to_a_file() {
	let mut book = proven();
	let filter = json!({"min_gravity_g": 0.2, "max_mass_earths": 1, "order": "value"});
	let request = json!({"center": [0.1, 0, 0], "radius_ly": 33.3, "filter": filter});
	book.runs[0].records[0].question = read("bodies", &request).expect("a request").question;
	book.withdrawn.push(Withdrawal {
		at: at(0) - TimeDelta::hours(1),
		scope: Scope::Kind("bodies".into()),
		why: "an older index".into(),
	});
	let text = serde_json::to_string(&book).expect("json");
	let again: Book = serde_json::from_str(&text).expect("a book");
	assert_eq!(again, book);
	assert_eq!(reason_for("bodies", &request, &again), Reason::Measured);
	let newer = text.replacen("\"format\":1", "\"format\":2", 1);
	let newer: Book = serde_json::from_str(&newer).expect("a book");
	assert_eq!(
		reason_for("bodies", &request, &newer),
		Reason::UnknownFormat
	);
}

#[test]
fn partial_answers_are_never_fast_successes() {
	for end in [End::Partial, End::Failed] {
		for phase in Phase::ALL {
			let fast = |sample: &mut Sample| {
				sample.end = end;
				sample.latency_ms = 0.1;
			};
			assert_eq!(reason_with(phase, ENOUGH, fast), Reason::Unfinished);
			assert_eq!(reason_with(phase, 1, fast), Reason::Inconclusive);
		}
	}
}

#[tokio::test]
async fn samples_take_their_end_from_the_meter() {
	use crate::{
		Found,
		measure::{Stop, answered, failed, finished, stopped},
	};
	let found = |rows: usize| Found {
		rows: vec![json!({}); rows],
		search_complete: true,
		searched_radius_ly: 10.0,
	};
	let sample = |meter: &Meter| {
		Sample::new(
			Phase::Warm,
			Duration::from_millis(5),
			&meter.work(),
			Some(7),
		)
	};
	let complete = Meter::default();
	complete
		.scope(async {
			stopped(Stop::EnoughRows);
			finished(true);
			answered(&found(3), 10.0);
		})
		.await;
	assert_eq!(
		sample(&complete),
		Sample {
			phase: Phase::Warm,
			end: End::Complete,
			latency_ms: 5.0,
			statements: 0,
			shells: 0,
			searches: 1,
			rows: 3,
			blocks: Some(7),
		}
	);
	let partial = Meter::default();
	partial
		.scope(async {
			finished(true);
			finished(false);
			answered(&found(3), 10.0);
		})
		.await;
	assert_eq!(sample(&partial).end, End::Partial);
	let broken = Meter::default();
	broken
		.scope(async { failed(&sqlx::Error::PoolTimedOut.into()) })
		.await;
	assert_eq!(sample(&broken).end, End::Failed);
	// Dropped before it ended.
	assert_eq!(sample(&Meter::default()).end, End::Failed);
}

#[test]
fn every_phase_has_to_prove_it() {
	let slow = |sample: &mut Sample| sample.latency_ms = 251.0;
	for phase in Phase::ALL {
		assert_eq!(reason_with(phase, ENOUGH, slow), Reason::TooSlow);
		assert_eq!(
			reason_with(phase, ENOUGH, |s| s.statements = 11),
			Reason::TooManyStatements
		);
		assert_eq!(
			reason_with(phase, ENOUGH, |s| s.blocks = Some(1001)),
			Reason::TooManyBlocks
		);
		assert_eq!(
			reason_with(phase, 1, |s| s.blocks = None),
			Reason::WorkNotMeasured
		);
		assert_eq!(
			reason_with(phase, 1, |s| s.latency_ms = -1.0),
			Reason::WorkNotMeasured
		);
		assert_eq!(
			reason_with(phase, 1, |s| s.searches = 0),
			Reason::WorkNotMeasured
		);
		assert_eq!(
			reason_with(phase, ENOUGH, |s| s.latency_ms = f64::NAN),
			Reason::TooSlow
		);

		let mut book = proven();
		let samples = &mut book.runs[0].records[0].samples;
		samples.retain(|sample| sample.phase != phase);
		assert_eq!(reason(&book), Reason::PhaseMissing);
	}
	let mut book = proven();
	book.runs[0].clients = 3;
	assert_eq!(reason(&book), Reason::TooFewClients);
}

#[test]
fn a_few_samples_can_show_that_it_is_expensive_but_not_that_it_is_quick() {
	let few = |count: usize, change: &dyn Fn(&mut Sample)| {
		let mut samples = samples(count);
		samples.iter_mut().for_each(change);
		reason(&Book {
			runs: vec![run(at(0), record(samples))],
			..Book::default()
		})
	};
	assert_eq!(few(ENOUGH, &|_| ()), Reason::Measured);
	assert_eq!(few(ENOUGH - 1, &|_| ()), Reason::TooFewSamples);
	assert_eq!(few(5, &|_| ()), Reason::TooFewSamples);
	assert_eq!(few(5, &|s| s.end = End::Partial), Reason::Unfinished);

	// An operator who asks for few samples still can't be that sure.
	let environment = environment(at(1));
	let present = Present {
		at: at(1),
		environment: Some(&environment),
	};
	let lax = Criteria {
		min_samples: 5,
		..criteria()
	};
	let book = Book {
		runs: vec![run(at(0), record(samples(ENOUGH - 1)))],
		..Book::default()
	};
	let candidate = read("bodies", &request()).expect("a request");
	assert_eq!(
		decide(&candidate, &book, &lax, present).reason,
		Reason::TooFewSamples
	);
	let modest = Criteria {
		min_share_within: 0.9,
		..lax
	};
	assert_eq!(
		decide(&candidate, &book, &modest, present).reason,
		Reason::Measured
	);
	for broken in [
		Criteria {
			min_share_within: 1.0,
			..criteria()
		},
		Criteria {
			confidence: 0.0,
			..criteria()
		},
		Criteria {
			min_clients: 1,
			..criteria()
		},
		Criteria {
			max_latency_ms: f64::NAN,
			..criteria()
		},
		Criteria {
			max_size_change: 0.5,
			..criteria()
		},
	] {
		assert_eq!(
			decide(&candidate, &proven(), &broken, present).reason,
			Reason::InvalidCriteria
		);
	}
}

#[test]
fn made_up_data_proves_nothing() {
	let mut book = proven();
	book.runs[0].data = Data::Synthetic;
	assert_eq!(reason(&book), Reason::SyntheticData);
}

#[test]
fn evidence_ends_when_something_changes() {
	let in_book = |change: &dyn Fn(&mut Run)| {
		let mut book = proven();
		change(&mut book.runs[0]);
		reason(&book)
	};
	assert_eq!(
		in_book(&|run| run.records[0].strategy_revision += 1),
		Reason::StrategyChanged
	);
	assert_eq!(
		in_book(&|run| run.records[0].strategy_revision = 0),
		Reason::StrategyChanged
	);
	assert_eq!(
		in_book(&|run| run.search_time_ms = 5000),
		Reason::TimeLimitChanged
	);
	assert_eq!(
		in_book(&|run| run.measured_at = at(2)),
		Reason::EvidenceOutOfDate
	);

	let candidate = read("bodies", &request()).expect("a request");
	let book = proven();
	let when = |hour, environment: Option<&Environment>| {
		let present = Present {
			at: at(hour),
			environment,
		};
		decide(&candidate, &book, &criteria(), present).reason
	};
	assert_eq!(when(48, Some(&environment(at(48)))), Reason::Measured);
	assert_eq!(
		when(49, Some(&environment(at(49)))),
		Reason::EvidenceOutOfDate
	);
	assert_eq!(when(1, None), Reason::EnvironmentUnknown);
	assert_eq!(
		when(2, Some(&environment(at(1)))),
		Reason::EnvironmentUnknown
	);
	let now = |change: &dyn Fn(&mut Environment)| {
		let mut environment = environment(at(1));
		change(&mut environment);
		when(1, Some(&environment))
	};
	assert_eq!(
		now(&|e| e.deployment = "laptop".into()),
		Reason::DeploymentChanged
	);
	assert_eq!(now(&|e| e.postgres += 1), Reason::PostgresChanged);
	assert_eq!(now(&|e| e.indexes.clear()), Reason::SchemaChanged);
	assert_eq!(
		now(&|e| assert!(e.migrations.insert(99))),
		Reason::SchemaChanged
	);
	assert_eq!(now(&|e| e.settings.clear()), Reason::SettingsChanged);
	let resized = |table: &str, bytes| {
		now(&|e| {
			e.table_bytes.insert(table.into(), bytes);
		})
	};
	assert_eq!(resized("body", 119 << 20), Reason::Measured);
	assert_eq!(resized("body", 121 << 20), Reason::SizeChanged);
	assert_eq!(resized("body", 80 << 20), Reason::SizeChanged);
	assert_eq!(
		resized("terms", 900_000),
		Reason::Measured,
		"small tables may grow"
	);
	assert_eq!(resized("new_table", 100 << 20), Reason::SizeChanged);
	assert_eq!(
		now(&|e| e.table_bytes = BTreeMap::new()),
		Reason::SizeChanged
	);
}

#[test]
fn a_quick_question_can_lose_its_evidence() {
	let mut slow = samples(ENOUGH);
	for sample in &mut slow {
		sample.latency_ms = 900.0;
	}
	let mut book = proven();
	book.runs
		.insert(0, run(at(0) + TimeDelta::minutes(30), record(slow.clone())));
	assert_eq!(reason(&book), Reason::TooSlow, "the newest run counts");
	book.runs
		.push(run(at(0) + TimeDelta::minutes(40), record(samples(10))));
	assert_eq!(
		reason(&book),
		Reason::TooFewSamples,
		"a short run doesn't bring back the old one"
	);

	// An older run in a smaller region around the place says that it is slow.
	let mut book = proven();
	let mut close = record(slow);
	close.region.within_ly = 10.0;
	book.runs
		.push(run(at(0) - TimeDelta::hours(1), close.clone()));
	assert_eq!(reason(&book), Reason::TooSlow);
	let mut farther = request();
	farther["center"] = json!([0, 0, 15]);
	assert_eq!(reason_for("bodies", &farther, &book), Reason::Measured);

	for scope in [
		Scope::Everything,
		Scope::Kind("bodies".into()),
		Scope::Question(close.question),
	] {
		let mut book = proven();
		book.withdrawn.push(Withdrawal {
			at: at(0),
			scope,
			why: "slow this morning".into(),
		});
		assert_eq!(reason(&book), Reason::Withdrawn);
		book.runs
			.push(run(at(0) + TimeDelta::minutes(1), record(samples(ENOUGH))));
		assert_eq!(reason(&book), Reason::Measured, "measured again since");
	}
	let mut book = proven();
	book.withdrawn.push(Withdrawal {
		at: at(1),
		scope: Scope::Kind("systems".into()),
		why: "another search".into(),
	});
	assert_eq!(reason(&book), Reason::Measured);
}
