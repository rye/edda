use super::*;
use Asked::{Build, Discard, Publish, Remove, RollBack, Stop};
use UnscannedCheck::{Bodies, Totals};

const GIB: u64 = 1 << 30;

fn at(days: i64) -> DateTime<Utc> {
	DateTime::UNIX_EPOCH + TimeDelta::days(20_000 + days)
}

fn ask(asked: Asked, generation: Option<i64>, at: DateTime<Utc>) -> Command {
	Command {
		asked,
		generation,
		check: None,
		at,
	}
}

fn numbers(systems: u64) -> Numbers {
	Numbers {
		systems,
		tiles: systems / 100,
		payload_bytes: systems * 10,
		left_out: 0,
		unscanned: Some(systems / 2),
	}
}

fn live(generation: i64, format: i16) -> Live {
	Live {
		generation,
		format,
		started_at: at(0),
		check: (format == 3).then_some(Totals),
		numbers: numbers(100_000),
	}
}

fn unfinished(phase: Phase) -> Unfinished {
	Unfinished {
		format: 3,
		check: Some(Bodies),
		phase,
		part: None,
		rows: 0,
		numbers: numbers(101_000),
	}
}

/// A live map, and a build of the service's own if there is a phase.
fn seen(phase: Option<Phase>) -> Seen {
	Seen {
		// Once a build is published, it is the live map.
		live: Some(live(if phase == Some(Phase::Prune) { 5 } else { 4 }, 3)),
		back: phase.is_none().then_some((4, 3)),
		standings: [(1, true), (3, false), (4, false)]
			.map(|(generation, can_go)| Standing {
				generation,
				is_withdrawn: false,
				can_go,
				last_of_format: false,
			})
			.into(),
		unfinished: phase
			.filter(|&phase| phase < Phase::Prune)
			.map(|_| 5)
			.into_iter()
			.collect(),
		checkpoint: phase.map(|phase| Checkpoint {
			generation: 5,
			build: Some(unfinished(phase)),
		}),
		other_build: false,
		has_volume: true,
		has_room: true,
	}
}

fn measured(check: UnscannedCheck, now: DateTime<Utc>) -> Measured {
	Measured {
		at: now,
		check,
		estimate: Estimate {
			systems: 100_000,
			read_seconds: 60,
			scratch_bytes: GIB,
			database_bytes: GIB,
			memory_bytes: GIB,
		},
	}
}

const PUBLISH: Job = Job::Publish {
	generation: 5,
	format: 3,
	check: Bodies,
};

#[test]
fn a_requested_build_measures_first_and_waits_for_a_look_at_the_result() {
	let mut kept = Kept::default();
	let command = ask(Build, None, at(1));
	let command = Some(&command);
	let nothing = seen(None);
	let next = |kept: &mut Kept, seen: &Seen| kept.next(command, None, seen, at(1));
	assert_eq!(next(&mut kept, &nothing), Next::Run(Job::Measure(Bodies)));
	assert_eq!((kept.is_wanted, kept.answered_at), (true, Some(at(1))));

	kept.estimate = Some(measured(Bodies, at(1)));
	kept.finish(Job::Measure(Bodies), true, command, &nothing, at(1));
	assert_eq!(next(&mut kept, &nothing), Next::Run(Job::Build(Bodies)));

	// It was stopped for an import, and goes on after it.
	let scanning = seen(Some(Phase::Scan));
	kept.finish(Job::Build(Bodies), true, command, &scanning, at(1));
	assert_eq!(kept.wanted_generation, Some(5));
	assert_eq!(next(&mut kept, &scanning), Next::Run(Job::Build(Bodies)));

	let staged = seen(Some(Phase::Publish));
	kept.finish(Job::Build(Bodies), true, command, &staged, at(1));
	assert_eq!(next(&mut kept, &staged), Next::Nothing);
	assert!(!kept.is_wanted);
	assert_eq!((kept.refusal, kept.failure), (None, None));

	let command = ask(Publish, Some(5), at(2));
	assert_eq!(
		kept.next(Some(&command), None, &staged, at(2)),
		Next::Run(PUBLISH)
	);
	kept.finish(PUBLISH, true, Some(&command), &nothing, at(2));
	assert_eq!(kept.answered_at, Some(at(2)));
	assert_eq!(
		kept.next(Some(&command), None, &nothing, at(2)),
		Next::Nothing
	);
}

#[test]
fn an_estimate_is_not_stopped_by_its_own_request() {
	let mut kept = Kept::default();
	let measure = ask(Asked::Measure, None, at(1));
	assert_eq!(
		kept.next(Some(&measure), None, &seen(None), at(1)),
		Next::Run(Job::Measure(Bodies))
	);
	let job = Job::Measure(Bodies);
	assert!(kept.is_pending(&measure));
	assert!(!kept.has_other_plans(job, &measure));
	assert!(kept.has_other_plans(Job::Measure(Totals), &measure));
	assert!(kept.has_other_plans(job, &ask(Stop, None, at(2))));
	assert!(kept.has_other_plans(job, &ask(Build, None, at(2))));
	kept.finish(job, true, Some(&measure), &seen(None), at(2));
	assert!(!kept.is_pending(&measure));
}

#[test]
fn a_build_that_does_not_fit_never_begins() {
	let mut kept = Kept {
		estimate: Some(measured(Bodies, at(1))),
		..Kept::default()
	};
	let full = Seen {
		has_room: false,
		..seen(None)
	};
	let command = ask(Build, None, at(1));
	assert_eq!(kept.next(Some(&command), None, &full, at(1)), Next::Nothing);
	assert_eq!(
		(kept.is_wanted, kept.failure),
		(false, Some(Reason::NoSpace))
	);
	// An old sample, or one of the other check, says too little.
	assert!(kept.is_measured(Bodies, at(7)));
	assert!(!kept.is_measured(Bodies, at(8)));
	assert!(!kept.is_measured(Totals, at(1)));
}

#[test]
fn a_stopped_build_stays_until_someone_continues_or_discards_it() {
	let scanning = seen(Some(Phase::Scan));
	let mut kept = Kept {
		is_wanted: true,
		wanted_generation: Some(5),
		check: Some(Bodies),
		estimate: Some(measured(Bodies, at(1))),
		..Kept::default()
	};
	let stop = ask(Stop, None, at(1));
	let every = Some(7);
	assert_eq!(
		kept.next(Some(&stop), every, &scanning, at(1)),
		Next::Nothing
	);
	assert!(!kept.is_wanted);
	// No automatic build starts beside it, however long it lies there.
	assert_eq!(
		kept.next(Some(&stop), every, &scanning, at(90)),
		Next::Nothing
	);
	assert!(!kept.is_wanted);

	let mut continued = kept.clone();
	// The choice of the check belongs to a new build.
	let command = Command {
		check: Some(Totals),
		..ask(Build, None, at(91))
	};
	let next = continued.next(Some(&command), every, &scanning, at(91));
	assert_eq!(next, Next::Run(Job::Build(Bodies)));

	let command = ask(Discard, Some(5), at(91));
	let next = kept.next(Some(&command), every, &scanning, at(91));
	assert_eq!(next, Next::Run(Job::Discard));
	kept.finish(Job::Discard, true, Some(&command), &seen(None), at(91));
	// A discarded one does not start again at once.
	let due = |kept: &mut Kept, day| kept.next(Some(&command), every, &seen(None), at(day));
	assert_eq!(due(&mut kept, 97), Next::Nothing);
	assert_eq!(due(&mut kept, 98), Next::Run(Job::Measure(Totals)));
	assert!(kept.is_automatic);
}

#[test]
fn automatic_builds_publish_only_what_an_administrator_would_not_question() {
	let automatic = Kept {
		is_wanted: true,
		is_automatic: true,
		wanted_generation: Some(5),
		check: Some(Bodies),
		..Kept::default()
	};
	let staged = seen(Some(Phase::Publish));
	let mut kept = automatic.clone();
	assert_eq!(kept.next(None, Some(7), &staged, at(1)), Next::Run(PUBLISH));

	let fewer = Seen {
		live: Some(Live {
			numbers: numbers(200_000),
			..live(4, 3)
		}),
		..staged.clone()
	};
	let older = Seen {
		live: Some(live(4, 1)),
		..staged.clone()
	};
	let first = Seen {
		live: None,
		..staged
	};
	for held in [fewer, older, first] {
		let mut kept = automatic.clone();
		assert_eq!(kept.next(None, Some(7), &held, at(1)), Next::Nothing);
		assert_eq!((kept.is_wanted, kept.failure), (false, None));
		// It waits, and no other one starts.
		assert_eq!(kept.next(None, Some(7), &held, at(300)), Next::Nothing);
	}
}

#[test]
fn a_build_of_someone_else_ends_the_wish_and_is_not_published() {
	// It was due, and meanwhile the command line finished a build in the same directory.
	for phase in [Phase::Scan, Phase::Publish] {
		let mut kept = Kept {
			is_wanted: true,
			is_automatic: true,
			check: Some(Bodies),
			..Kept::default()
		};
		assert_eq!(
			kept.next(None, Some(7), &seen(Some(phase)), at(8)),
			Next::Nothing
		);
		assert_eq!((kept.is_wanted, kept.failure), (false, None));
	}
}

#[test]
fn never_keeps_an_automatic_build_from_publishing_itself() {
	let automatic = Kept {
		is_wanted: true,
		is_automatic: true,
		check: Some(Bodies),
		tried_at: Some(at(8)),
		..Kept::default()
	};
	// Nothing has begun.
	let mut kept = automatic.clone();
	assert_eq!(kept.next(None, None, &seen(None), at(8)), Next::Nothing);
	assert!(!kept.is_wanted);
	// Turned on again, it is as due as before.
	let next = kept.next(None, Some(7), &seen(None), at(8));
	assert_eq!(next, Next::Run(Job::Measure(Totals)));

	let mut kept = Kept {
		wanted_generation: Some(5),
		..automatic
	};
	let scanning = seen(Some(Phase::Scan));
	let next = kept.next(None, None, &scanning, at(8));
	assert_eq!(next, Next::Run(Job::Build(Bodies)));
	let staged = seen(Some(Phase::Publish));
	assert_eq!(kept.next(None, None, &staged, at(8)), Next::Nothing);
	assert!(!kept.is_wanted);
}

#[test]
fn automatic_builds_start_when_the_map_is_old_and_nothing_is_in_the_way() {
	let nothing = seen(None);
	let next = |every, seen: &Seen, day| Kept::default().next(None, every, seen, at(day));
	assert_eq!(next(None, &nothing, 400), Next::Nothing);
	assert_eq!(next(Some(14), &nothing, 13), Next::Nothing);
	// With the check of the live map, so that the two can be compared.
	assert_eq!(
		next(Some(14), &nothing, 14),
		Next::Run(Job::Measure(Totals))
	);
	for blocked in [
		Seen {
			other_build: true,
			..seen(None)
		},
		Seen {
			has_volume: false,
			..seen(None)
		},
		Seen {
			unfinished: vec![5],
			..seen(None)
		},
	] {
		assert_eq!(next(Some(7), &blocked, 400), Next::Nothing);
	}
	// Going back is not undone at once either.
	let mut kept = Kept::default();
	kept.answer_roll_back(&ask(RollBack, Some(4), at(9)), None, at(9));
	assert_eq!(kept.next(None, Some(7), &nothing, at(15)), Next::Nothing);
	assert_eq!(
		kept.next_automatic(Some(7), nothing.live.as_ref()),
		Some(at(16))
	);
}

#[test]
#[expect(clippy::too_many_lines, reason = "one table of refusals")]
fn commands_are_refused_for_what_is_not_there_any_more() {
	let lost = Seen {
		unfinished: vec![5],
		..seen(None)
	};
	let damaged = Seen {
		checkpoint: Some(Checkpoint {
			generation: 0,
			build: None,
		}),
		..lost.clone()
	};
	let older = |live_format, format| {
		let mut seen = seen(Some(Phase::Publish));
		seen.live = Some(live(4, live_format));
		if let Some(Checkpoint {
			build: Some(build), ..
		}) = &mut seen.checkpoint
		{
			build.format = format;
		}
		seen
	};
	let elsewhere = Seen {
		other_build: true,
		..seen(Some(Phase::Publish))
	};
	let hosted = Seen {
		has_volume: false,
		..seen(None)
	};
	let single = Seen {
		back: None,
		..seen(None)
	};
	let staged = seen(Some(Phase::Publish));
	for (name, seen, asked, generation, reason) in [
		("lost files", &lost, Build, None, Reason::Elsewhere),
		("damaged files", &damaged, Build, None, Reason::Unusable),
		("format 1", &older(1, 1), Build, None, Reason::OlderFormat),
		(
			"format 2 over 3",
			&older(3, 2),
			Build,
			None,
			Reason::OlderFormat,
		),
		(
			"format 2 over 3",
			&older(3, 2),
			Publish,
			Some(5),
			Reason::Changed,
		),
		("staged", &staged, Build, None, Reason::Staged),
		("other number", &staged, Publish, Some(6), Reason::Changed),
		("other number", &staged, Discard, Some(6), Reason::Changed),
		(
			"not staged",
			&seen(Some(Phase::Top)),
			Publish,
			Some(5),
			Reason::Changed,
		),
		("staged", &staged, RollBack, Some(4), Reason::Unfinished),
		("not live", &seen(None), RollBack, Some(3), Reason::Changed),
		(
			"only one",
			&single,
			RollBack,
			Some(4),
			Reason::NothingToGoBackTo,
		),
		("command line", &elsewhere, Build, None, Reason::OtherBuild),
		(
			"command line",
			&elsewhere,
			Publish,
			Some(5),
			Reason::OtherBuild,
		),
		(
			"command line",
			&elsewhere,
			Discard,
			Some(5),
			Reason::OtherBuild,
		),
		(
			"command line",
			&elsewhere,
			RollBack,
			Some(4),
			Reason::OtherBuild,
		),
		("kept", &seen(None), Remove, Some(3), Reason::Changed),
		(
			"command line",
			&elsewhere,
			Remove,
			Some(1),
			Reason::OtherBuild,
		),
		("no volume", &hosted, Build, None, Reason::NoVolume),
	] {
		let mut kept = Kept::default();
		let command = ask(asked, generation, at(1));
		let next = kept.next(Some(&command), None, seen, at(1));
		assert_eq!(next, Next::Nothing, "{name}: {asked:?}");
		assert_eq!(kept.refusal, Some(reason), "{name}: {asked:?}");
		assert_eq!(kept.answered_at, Some(at(1)));
	}
	// What can't be continued can still be discarded, and format 2 published over 1.
	let discard = |seen: &Seen, generation| {
		let command = ask(Discard, Some(generation), at(1));
		Kept::default().next(Some(&command), None, seen, at(1))
	};
	assert_eq!(discard(&lost, 5), Next::Run(Job::Discard));
	assert_eq!(discard(&damaged, 5), Next::Run(Job::Discard));
	let command = ask(Publish, Some(5), at(1));
	let next = Kept::default().next(Some(&command), None, &older(1, 2), at(1));
	assert!(matches!(next, Next::Run(Job::Publish { format: 2, .. })));
	let command = ask(RollBack, Some(4), at(1));
	let next = Kept::default().next(Some(&command), None, &seen(None), at(1));
	assert_eq!(next, Next::RollBack { from: 4, to: 3 });
}

#[test]
fn a_build_that_takes_the_service_down_is_given_up() {
	let scanning = seen(Some(Phase::Scan));
	let mut kept = Kept {
		is_wanted: true,
		wanted_generation: Some(5),
		..Kept::default()
	};
	for attempt in 1..ATTEMPTS {
		kept.is_running = true;
		kept.recover(None, at(1));
		assert_eq!((kept.attempts, kept.is_running), (attempt, false));
		assert_eq!(
			kept.next(None, None, &scanning, at(1)),
			Next::Run(Job::Build(Bodies))
		);
	}
	kept.is_running = true;
	kept.recover(None, at(1));
	assert_eq!(
		(kept.is_wanted, kept.failure),
		(false, Some(Reason::Interrupted))
	);

	// A command that does it is refused, and the build before it is not given up for that.
	let command = ask(Publish, Some(5), at(1));
	for _ in 0..ATTEMPTS {
		kept.is_running = true;
		kept.recover(Some(&command), at(1));
	}
	assert_eq!(kept.refusal, Some(Reason::Interrupted));
	assert!(!kept.is_pending(&command));

	// A failing build is not the fault of the command that waits for its end.
	let mut kept = Kept {
		is_wanted: true,
		attempts: ATTEMPTS - 1,
		..Kept::default()
	};
	let command = ask(Discard, Some(5), at(1));
	kept.fail(
		Some(Job::Build(Bodies)),
		Some(&command),
		Reason::BuildFailed,
		false,
		at(1),
	);
	assert_eq!(
		(kept.failure, kept.refusal),
		(Some(Reason::BuildFailed), None)
	);
	assert!(kept.is_pending(&command));

	// A lack of space does not pass by itself.
	let mut kept = Kept {
		is_wanted: true,
		..Kept::default()
	};
	kept.fail(Some(Job::Build(Bodies)), None, Reason::NoSpace, true, at(1));
	assert_eq!(
		(kept.is_wanted, kept.failure),
		(false, Some(Reason::NoSpace))
	);
}

#[test]
fn an_old_map_is_removed_in_the_middle_of_a_build() {
	let scanning = seen(Some(Phase::Scan));
	let mut kept = Kept {
		is_wanted: true,
		wanted_generation: Some(5),
		..Kept::default()
	};
	let command = ask(Remove, Some(1), at(1));
	let remove = Next::Run(Job::Remove(1));
	assert_eq!(kept.next(Some(&command), None, &scanning, at(1)), remove);
	// Stopped by the end of the service, it begins again.
	kept.finish(Job::Remove(1), false, Some(&command), &scanning, at(1));
	assert_eq!(kept.next(Some(&command), None, &scanning, at(1)), remove);
	// A failure of it is not one of the build.
	let mut failing = kept.clone();
	for _ in 0..ATTEMPTS {
		failing.fail(
			Some(Job::Remove(1)),
			Some(&command),
			Reason::RemoveFailed,
			false,
			at(1),
		);
	}
	assert_eq!(
		(failing.is_wanted, failing.failure, failing.refusal),
		(true, None, Some(Reason::RemoveFailed))
	);
	kept.finish(Job::Remove(1), true, Some(&command), &scanning, at(1));
	assert!(!kept.is_pending(&command));
	assert_eq!(
		kept.next(Some(&command), None, &scanning, at(1)),
		Next::Run(Job::Build(Bodies))
	);
	// One that is gone already needs nothing.
	let gone = ask(Remove, Some(2), at(2));
	assert_eq!(
		Kept::default().next(Some(&gone), None, &seen(None), at(2)),
		Next::Nothing
	);
}

#[test]
fn a_build_that_the_command_line_finished_is_not_started_again() {
	let mut kept = Kept {
		is_wanted: true,
		wanted_generation: Some(5),
		check: Some(Bodies),
		..Kept::default()
	};
	let busy = Seen {
		other_build: true,
		..seen(Some(Phase::Scan))
	};
	assert_eq!(kept.next(None, None, &busy, at(1)), Next::Nothing);
	assert!(kept.is_wanted);
	assert_eq!(kept.next(None, None, &seen(None), at(1)), Next::Nothing);
	assert_eq!((kept.is_wanted, kept.failure), (false, None));
}

#[test]
fn an_interrupted_cleanup_after_the_publication_goes_on_by_itself() {
	let pruning = seen(Some(Phase::Prune));
	let mut kept = Kept::default();
	assert_eq!(kept.next(None, None, &pruning, at(1)), Next::Run(PUBLISH));
	// Also if the publication was the last thing that happened before the service ended.
	let published = Seen {
		live: Some(live(5, 3)),
		unfinished: Vec::new(),
		..seen(Some(Phase::Publish))
	};
	assert_eq!(kept.next(None, None, &published, at(1)), Next::Run(PUBLISH));
	kept.failure = Some(Reason::PublishFailed);
	assert_eq!(kept.next(None, None, &pruning, at(30)), Next::Run(PUBLISH));

	// The publication is done, whatever becomes of the cleanup.
	let command = ask(Publish, Some(5), at(1));
	let mut kept = Kept::default();
	for _ in 0..ATTEMPTS {
		let next = kept.next(Some(&command), None, &pruning, at(1));
		assert_eq!(next, Next::Run(PUBLISH));
		kept.fail(
			Some(PUBLISH),
			Some(&command),
			Reason::PruneFailed,
			false,
			at(1),
		);
		assert_eq!((kept.answered_at, kept.refusal), (Some(at(1)), None));
	}
	assert_eq!(kept.failure, Some(Reason::PruneFailed));
	// It is tried again some hours later, or when an administrator asks.
	let next = kept.next(Some(&command), None, &pruning, at(1));
	assert_eq!(next, Next::Nothing);
	let again = ask(Publish, Some(5), at(2));
	let next = kept.clone().next(Some(&again), None, &pruning, at(1));
	assert_eq!(next, Next::Run(PUBLISH));
	let next = kept.next(Some(&command), None, &pruning, at(2));
	assert_eq!(next, Next::Run(PUBLISH));
	kept.finish(PUBLISH, true, Some(&command), &seen(None), at(2));
	assert_eq!((kept.failure, kept.retry_at), (None, None));

	// A withdrawn map has nothing left to clean up for. Only its files can be discarded.
	let withdrawn = Seen {
		live: Some(live(4, 3)),
		..pruning
	};
	assert_eq!(withdrawn.continued().err(), Some(Reason::Unusable));
	let next = Kept::default().next(None, None, &withdrawn, at(1));
	assert_eq!(next, Next::Nothing);
}

#[test]
fn what_was_done_just_before_the_service_ended_is_not_refused() {
	let command = ask(Discard, Some(5), at(1));
	let mut kept = Kept::default();
	assert_eq!(
		kept.next(Some(&command), Some(7), &seen(None), at(1)),
		Next::Nothing
	);
	assert_eq!((kept.answered_at, kept.refusal), (Some(at(1)), None));
	assert_eq!(kept.tried_at, Some(at(1)));

	// The map 4 was withdrawn, and 3 is live.
	let mut back = seen(None);
	back.live = Some(live(3, 3));
	let command = ask(RollBack, Some(4), at(1));
	let refusal = |seen: &Seen| {
		let mut kept = Kept::default();
		assert_eq!(kept.next(Some(&command), None, seen, at(1)), Next::Nothing);
		kept.refusal
	};
	assert_eq!(refusal(&back), Some(Reason::Changed));
	back.standings[2].is_withdrawn = true;
	assert_eq!(refusal(&back), None);
}

#[test]
fn problems_name_what_is_worse_than_the_live_map() {
	let live = live(4, 3);
	let build = |systems, tiles, left_out| Unfinished {
		numbers: Numbers {
			tiles,
			left_out,
			..numbers(systems)
		},
		..unfinished(Phase::Publish)
	};
	for (systems, tiles, left_out, expected) in [
		(99_000, 950, 900, vec![]),
		(98_999, 950, 0, vec![Problem::FewerSystems]),
		(100_000, 949, 0, vec![Problem::FewerTiles]),
		(100_000, 1000, 1100, vec![Problem::MoreLeftOut]),
		(0, 1000, 0, vec![Problem::Empty, Problem::FewerSystems]),
	] {
		assert_eq!(
			problems(Some(&live), &build(systems, tiles, left_out)),
			expected
		);
	}
	let first = problems(None, &build(1, 1, 0));
	assert_eq!(first, [Problem::NoneUnscanned, Problem::NothingToCompare]);
	let mut every = build(100_000, 1000, 0);
	every.numbers.unscanned = Some(100_000);
	assert_eq!(problems(Some(&live), &every), [Problem::AllUnscanned]);
	// Format 2 does not know.
	every.numbers.unscanned = None;
	assert_eq!(problems(Some(&live), &every), []);
}
