//! Synthetic journals only.
use super::*;
use serde_json::json;

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`. A null
/// stands for an unreadable line.
fn reduce_with(limits: Limits, events: &[Value]) -> CommunityGoals {
	let mut goals = CommunityGoals::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		if event.is_null() {
			goals.unreadable_line(sequence);
			continue;
		}
		let mut event = event.clone();
		event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
		goals.apply(&event, sequence);
	}
	goals
}

fn reduce(events: &[Value]) -> CommunityGoals {
	reduce_with(LIMITS, events)
}

/// Before every deadline below.
fn now() -> DateTime<Utc> {
	DateTime::parse_from_rfc3339("2026-01-02T00:00:00Z")
		.unwrap()
		.with_timezone(&Utc)
}

fn later() -> DateTime<Utc> {
	DateTime::parse_from_rfc3339("2026-03-01T00:00:00Z")
		.unwrap()
		.with_timezone(&Utc)
}

/// A goal with a top rank of fixed size that reached its first tier.
fn research_entry() -> Value {
	json!({
		"CGID":726, "Title":"Synthetic Research Initiative", "SystemName":"Synthetic A",
		"MarketName":"Synthetic Port", "Expiry":"2026-01-20T06:00:00Z", "IsComplete":false,
		"CurrentTotal":120_000, "PlayerContribution":1_500, "NumContributors":800,
		"TopRankSize":10, "PlayerInTopRank":false, "TierReached":"Tier 1",
		"PlayerPercentileBand":50, "Bonus":200_000,
		"TopTier":{"Name":"Tier 5","Bonus":"Synthetic bonus"},
	})
}

/// A goal with an earlier deadline that reached no tier yet.
fn haulage_entry() -> Value {
	json!({
		"CGID":800, "Title":"Synthetic Haulage", "SystemName":"Synthetic B",
		"MarketName":"Synthetic Dock", "Expiry":"2026-01-10T12:00:00Z", "IsComplete":false,
		"CurrentTotal":5_000, "PlayerContribution":0, "NumContributors":40,
		"PlayerPercentileBand":100, "TopTier":{"Name":"Tier 3","Bonus":""},
	})
}

fn list(goals: &[Value]) -> Value {
	json!({"event":"CommunityGoal","CurrentGoals":goals})
}

fn goal(goals: &CommunityGoals, cgid: u64) -> &Goal {
	goals.goals.get(&cgid).unwrap()
}

fn ids(rows: &[Row<'_>]) -> Vec<u64> {
	rows.iter().map(|row| row.goal.cgid).collect()
}

fn sequence(source: Option<&Source>) -> Option<u64> {
	source.map(|source| source.evidence.sequence)
}

#[test]
fn two_goals_are_listed_by_deadline_with_their_numbers_and_the_time_of_the_list() {
	let goals = reduce(&[list(&[research_entry(), haulage_entry()])]);
	let joined = goals.joined(now());
	assert_eq!(ids(&joined), [800, 726]);
	let research = joined[1].goal;
	assert_eq!(research.status, Status::Joined);
	assert_eq!(
		research.title.as_deref(),
		Some("Synthetic Research Initiative")
	);
	assert_eq!(research.system.as_deref(), Some("Synthetic A"));
	assert_eq!(research.market.as_deref(), Some("Synthetic Port"));
	assert_eq!(research.expiry.as_deref(), Some("2026-01-20T06:00:00Z"));
	assert_eq!(research.player_contribution, Some(1_500));
	assert_eq!(research.current_total, Some(120_000));
	assert_eq!(research.contributors, Some(800));
	assert_eq!(research.percentile_band, Some(50));
	assert_eq!(research.top_rank_size, Some(10));
	assert_eq!(research.player_in_top_rank, Some(false));
	assert_eq!(research.tier_reached.as_deref(), Some("Tier 1"));
	assert_eq!(research.bonus, Some(200_000));
	assert_eq!(
		research.top_tier,
		Some(TopTier {
			name: Some("Tier 5".into()),
			bonus: Some("Synthetic bonus".into())
		})
	);
	let listed = research.listed.as_ref().unwrap();
	assert_eq!(listed.event, "CommunityGoal");
	assert_eq!(listed.evidence.sequence, 1);
	assert_eq!(
		listed.evidence.observed_at.as_deref(),
		Some("2026-01-01T00:01:00Z")
	);
	assert_eq!(joined[1].past_deadline, Some(false));
	// No tier yet: the list has neither tier nor bonus.
	let haulage = joined[0].goal;
	assert_eq!(haulage.tier_reached, None);
	assert_eq!(haulage.bonus, None);
	assert_eq!(haulage.top_rank_size, None);
	// Zero is a stated amount, not an unknown one.
	assert_eq!(haulage.player_contribution, Some(0));
	assert_eq!(sequence(goals.last_list()), Some(1));
	assert!(!goals.may_be_outdated());
	assert_eq!(goals.ended(now()).len(), 0);
	assert_eq!(goals.omissions(), Omissions::default());
}

#[test]
fn nothing_is_known_before_the_first_list() {
	let goals = reduce(&[]);
	assert_eq!(goals.joined(now()), []);
	assert_eq!(goals.ended(now()), []);
	assert!(goals.may_be_outdated());
	assert_eq!(goals.last_list(), None);
}

#[test]
fn joining_without_a_contribution_leaves_the_numbers_unknown_until_a_list() {
	let goals = reduce(&[
		list(&[research_entry()]),
		json!({"event":"CommunityGoalJoin","CGID":800,"Name":"Synthetic Haulage","System":"Synthetic B"}),
	]);
	let joined = goals.joined(now());
	// An unknown deadline comes last.
	assert_eq!(ids(&joined), [726, 800]);
	let haulage = joined[1].goal;
	assert_eq!(haulage.title.as_deref(), Some("Synthetic Haulage"));
	assert_eq!(haulage.system.as_deref(), Some("Synthetic B"));
	assert_eq!(haulage.player_contribution, None);
	assert_eq!(haulage.percentile_band, None);
	assert_eq!(haulage.listed, None);
	assert_eq!(joined[1].past_deadline, None);
	assert_eq!(sequence(haulage.joined.as_ref()), Some(2));
	// A join is no list, so it settles nothing, and the list is still recent.
	assert!(!goals.may_be_outdated());

	// The next list states a contribution of zero and keeps the join.
	let goals = reduce(&[
		list(&[research_entry()]),
		json!({"event":"CommunityGoalJoin","CGID":800,"Name":"Synthetic Haulage","System":"Synthetic B"}),
		list(&[research_entry(), haulage_entry()]),
	]);
	let haulage = goal(&goals, 800);
	assert_eq!(haulage.player_contribution, Some(0));
	assert_eq!(sequence(haulage.joined.as_ref()), Some(2));
	assert_eq!(sequence(haulage.listed.as_ref()), Some(3));
}

#[test]
fn a_discard_ends_the_goal_and_keeps_its_last_numbers() {
	let goals = reduce(&[
		list(&[research_entry(), haulage_entry()]),
		json!({"event":"CommunityGoalDiscard","CGID":800,"Name":"Synthetic Haulage","System":"Synthetic B"}),
	]);
	assert_eq!(ids(&goals.joined(now())), [726]);
	let ended = goals.ended(now());
	assert_eq!(ids(&ended), [800]);
	let haulage = ended[0].goal;
	assert_eq!(haulage.status, Status::Discarded);
	assert_eq!(haulage.current_total, Some(5_000));
	assert_eq!(sequence(haulage.ended.as_ref()), Some(2));
	assert_eq!(haulage.reward, None);

	// A later join reopens it.
	let goals = reduce(&[
		list(&[research_entry(), haulage_entry()]),
		json!({"event":"CommunityGoalDiscard","CGID":800}),
		json!({"event":"CommunityGoalJoin","CGID":800}),
	]);
	let haulage = goal(&goals, 800);
	assert_eq!(haulage.status, Status::Joined);
	assert_eq!(haulage.ended, None);
	assert_eq!(haulage.current_total, None);
	assert_eq!(haulage.player_contribution, None);
	assert_eq!(haulage.listed, None);
	assert_eq!(sequence(haulage.joined.as_ref()), Some(3));

	// So does a later list that has it.
	let goals = reduce(&[
		list(&[research_entry(), haulage_entry()]),
		json!({"event":"CommunityGoalDiscard","CGID":800}),
		list(&[research_entry(), haulage_entry()]),
	]);
	let haulage = goal(&goals, 800);
	assert_eq!(haulage.status, Status::Joined);
	assert_eq!(sequence(haulage.listed.as_ref()), Some(3));
}

#[test]
fn a_reward_after_the_deadline_keeps_the_final_state_and_the_amount_paid() {
	let mut complete = research_entry();
	complete["IsComplete"] = json!(true);
	complete["TierReached"] = json!("Tier 4");
	complete["Bonus"] = json!(5_000_000);
	complete["PlayerContribution"] = json!(9_000);
	let mut goals = reduce(&[
		list(&[research_entry(), haulage_entry()]),
		list(&[complete, haulage_entry()]),
		list(&[haulage_entry()]),
	]);
	goals.apply(
		&json!({"event":"CommunityGoalReward","CGID":726,"Name":"Synthetic Research Initiative",
		"System":"Synthetic A","Reward":5_000_000,"timestamp":"2026-02-01T00:00:00Z"}),
		4,
	);
	let ended = goals.ended(later());
	assert_eq!(ids(&ended), [726]);
	let research = ended[0].goal;
	assert_eq!(research.status, Status::Rewarded);
	assert_eq!(research.reward, Some(5_000_000));
	assert_eq!(research.is_complete, Some(true));
	assert_eq!(research.tier_reached.as_deref(), Some("Tier 4"));
	assert_eq!(research.bonus, Some(5_000_000));
	assert_eq!(research.player_contribution, Some(9_000));
	assert_eq!(sequence(research.listed.as_ref()), Some(2));
	let ending = research.ended.as_ref().unwrap();
	assert_eq!(
		(ending.event.as_str(), ending.evidence.sequence),
		("CommunityGoalReward", 4)
	);
	assert_eq!(
		ending.evidence.observed_at.as_deref(),
		Some("2026-02-01T00:00:00Z")
	);
	assert_eq!(ended[0].past_deadline, Some(true));

	// A later list that still has it doesn't reopen it; a discard keeps the
	// reward.
	let mut last = research_entry();
	last["CurrentTotal"] = json!(130_000);
	let goals = reduce(&[
		list(&[research_entry()]),
		json!({"event":"CommunityGoalReward","CGID":726,"Reward":0}),
		list(&[last]),
		json!({"event":"CommunityGoalDiscard","CGID":726}),
	]);
	let research = goal(&goals, 726);
	assert_eq!(research.status, Status::Rewarded);
	// Zero is a stated reward.
	assert_eq!(research.reward, Some(0));
	assert_eq!(research.current_total, Some(130_000));
	assert_eq!(sequence(research.ended.as_ref()), Some(2));

	// A reward for a goal that no list gave keeps what the event says.
	let goals = reduce(&[
		json!({"event":"CommunityGoalReward","CGID":5,"Name":"Synthetic Old",
		"System":"Synthetic C","Reward":1_000}),
	]);
	let old = goal(&goals, 5);
	assert_eq!(old.status, Status::Rewarded);
	assert_eq!(old.title.as_deref(), Some("Synthetic Old"));
	assert_eq!(old.reward, Some(1_000));
	assert_eq!(old.player_contribution, None);
}

#[test]
fn a_join_cannot_reopen_a_rewarded_goal_or_erase_the_payout_source() {
	let goals = reduce(&[
		list(&[research_entry()]),
		json!({"event":"CommunityGoalReward","CGID":726,"Reward":500}),
		json!({"event":"CommunityGoalJoin","CGID":726}),
		list(&[]),
	]);
	let paid = goal(&goals, 726);
	assert_eq!(paid.status, Status::Rewarded);
	assert_eq!(paid.reward, Some(500));
	assert_eq!(sequence(paid.ended.as_ref()), Some(2));
	assert_eq!(paid.player_contribution, Some(1_500));
}

#[test]
fn a_goal_that_a_later_list_leaves_out_is_no_longer_listed() {
	let goals = reduce(&[
		list(&[research_entry(), haulage_entry()]),
		list(&[research_entry()]),
	]);
	assert_eq!(ids(&goals.joined(now())), [726]);
	let ended = goals.ended(now());
	let haulage = ended[0].goal;
	assert_eq!(haulage.status, Status::NotListed);
	assert_eq!(haulage.reward, None);
	assert_eq!(haulage.player_contribution, Some(0));
	let ending = haulage.ended.as_ref().unwrap();
	assert_eq!(
		(ending.event.as_str(), ending.evidence.sequence),
		("CommunityGoal", 2)
	);
	// An empty list ends every goal.
	let goals = reduce(&[list(&[research_entry(), haulage_entry()]), list(&[])]);
	assert_eq!(goals.joined(now()), []);
	assert_eq!(ids(&goals.ended(now())), [726, 800]);
	assert!(!goals.may_be_outdated());
}

#[test]
fn a_list_settles_membership_but_cannot_recover_a_lost_payment() {
	let mut goals = reduce(&[
		list(&[research_entry(), haulage_entry()]),
		Value::Null,
		list(&[haulage_entry()]),
		list(&[]),
	]);
	assert!(!goals.may_be_outdated());
	let ended = goals.ended(later());
	assert_eq!(ids(&ended), [800, 726]);
	assert!(!ended[0].end_may_be_missed);
	assert!(ended[1].end_may_be_missed);
	assert_eq!(ended[1].goal.reward, None);
	goals.apply(
		&json!({"event":"CommunityGoalReward","CGID":726,"Reward":100}),
		5,
	);
	let paid = &goals.ended(later())[0];
	assert_eq!(paid.goal.reward, Some(100));
	assert!(!paid.end_may_be_missed);
}

#[test]
fn missed_records_mark_the_answer_until_the_next_list() {
	let goals = reduce(&[list(&[research_entry()]), Value::Null]);
	assert!(goals.may_be_outdated());
	assert_eq!(goals.omissions().unreadable_lines, 1);
	// Known amounts stay; the flag says they may be outdated.
	assert_eq!(goal(&goals, 726).player_contribution, Some(1_500));
	// A join, discard or reward is no list, so it settles nothing.
	let goals = reduce(&[
		list(&[research_entry()]),
		Value::Null,
		json!({"event":"CommunityGoalJoin","CGID":800}),
		json!({"event":"CommunityGoalReward","CGID":726,"Reward":10}),
	]);
	assert!(goals.may_be_outdated());
	let goals = reduce(&[Value::Null, list(&[research_entry()])]);
	assert!(!goals.may_be_outdated());
	assert_eq!(goals.omissions().unreadable_lines, 1);
}

#[test]
fn malformed_events_change_nothing_and_mark_the_answer() {
	let good = reduce(&[list(&[research_entry(), haulage_entry()])]);
	let mut no_id = research_entry();
	no_id.as_object_mut().unwrap().remove("CGID");
	for bad in [
		json!({"event":"CommunityGoal"}),
		json!({"event":"CommunityGoal","CurrentGoals":{}}),
		json!({"event":"CommunityGoal","CurrentGoals":[1]}),
		list(&[no_id]),
		list(&[research_entry(), research_entry()]),
		list(&[json!({"CGID":-1})]),
		list(&[json!({"CGID":"726"})]),
		json!({"event":"CommunityGoalJoin"}),
		json!({"event":"CommunityGoalDiscard","CGID":1.5}),
		json!({"event":"CommunityGoalReward","CGID":726}),
		json!({"event":"CommunityGoalReward","CGID":726,"Reward":-5}),
		json!({"event":"CommunityGoalReward","CGID":726,"Reward":"lots"}),
		json!({"CGID":726}),
	] {
		let goals = reduce(&[list(&[research_entry(), haulage_entry()]), bad.clone()]);
		assert_eq!(goals.goals, good.goals, "{bad}");
		let omissions = goals.omissions();
		assert_eq!(
			omissions.invalid_events + omissions.unreadable_lines,
			1,
			"{bad}"
		);
		assert!(goals.may_be_outdated(), "{bad}");
	}
}

#[test]
fn an_unusable_detail_is_unknown_and_named() {
	let mut odd = research_entry();
	odd["PlayerContribution"] = json!("many");
	odd["Expiry"] = json!("soon");
	odd["TopTier"] = json!({"Name":3});
	odd["Title"] = json!("x".repeat(300));
	odd["IsComplete"] = Value::Null;
	let goals = reduce(&[list(&[research_entry()]), list(&[odd])]);
	let research = goal(&goals, 726);
	assert_eq!(research.player_contribution, None);
	assert_eq!(research.expiry, None);
	assert_eq!(research.top_tier, None);
	assert_eq!(research.title, None);
	// Null is no unusable value, only an unknown one.
	assert_eq!(research.is_complete, None);
	assert_eq!(
		research.unreadable_fields,
		["Expiry", "Title", "PlayerContribution", "TopTier"]
	);
	assert_eq!(research.current_total, Some(120_000));
	assert_eq!(goals.omissions().invalid_events, 0);
	assert!(goals.may_be_outdated());
	let mut repaired = goals;
	repaired.apply(&list(&[research_entry()]), 3);
	assert!(!repaired.may_be_outdated());
	repaired.apply(
		&json!({"event":"CommunityGoalDiscard","CGID":726,"Name":12}),
		4,
	);
	assert!(repaired.may_be_outdated());
}

#[test]
fn lists_and_joins_beyond_the_bound_are_refused_and_old_ended_goals_dropped() {
	let limits = Limits {
		joined: 2,
		ended: 1,
		text: 256,
	};
	let three = list(&[json!({"CGID":1}), json!({"CGID":2}), json!({"CGID":3})]);
	let goals = reduce_with(limits, &[three]);
	assert_eq!(goals.joined(now()), []);
	assert_eq!(goals.omissions().invalid_events, 1);

	let goals = reduce_with(
		limits,
		&[
			list(&[json!({"CGID":1}), json!({"CGID":2})]),
			json!({"event":"CommunityGoalJoin","CGID":3}),
			// Already joined: no new goal.
			json!({"event":"CommunityGoalJoin","CGID":2}),
		],
	);
	assert_eq!(ids(&goals.joined(now())), [1, 2]);
	assert_eq!(goals.omissions().invalid_events, 1);

	let goals = reduce_with(
		limits,
		&[
			list(&[json!({"CGID":1}), json!({"CGID":2})]),
			json!({"event":"CommunityGoalDiscard","CGID":1}),
			json!({"event":"CommunityGoalDiscard","CGID":2}),
		],
	);
	assert_eq!(ids(&goals.ended(now())), [2]);
	assert_eq!(goals.omissions().ended_dropped, 1);
	assert_eq!(goals.limits(), limits);
}

#[test]
fn a_commander_reset_clears_everything() {
	for reset in ["ClearSavedGame", "NewCommander"] {
		let goals = reduce(&[
			list(&[research_entry(), haulage_entry()]),
			json!({"event":"CommunityGoalReward","CGID":726,"Reward":10}),
			Value::Null,
			json!({"event":reset,"Name":"Synthetic"}),
		]);
		assert_eq!(goals, CommunityGoals::default(), "{reset}");
	}
}

#[test]
fn other_events_change_nothing() {
	let good = reduce(&[list(&[research_entry()])]);
	let mut after = good.clone();
	for kind in ["MissionCompleted", "ScientificResearch", "Docked", "Market"] {
		after.apply(&json!({"event":kind,"CGID":726,"Reward":9}), 10);
	}
	assert_eq!(after, good);
}

#[test]
fn applying_one_by_one_equals_a_replay_of_the_same_journal() {
	let journal = [
		list(&[research_entry(), haulage_entry()]),
		json!({"event":"CommunityGoalJoin","CGID":900,"Name":"Synthetic Third"}),
		Value::Null,
		json!({"event":"CommunityGoalDiscard","CGID":800}),
		list(&[research_entry(), json!({"CGID":900,"PlayerContribution":0})]),
		list(&[json!({"CGID":900,"PlayerContribution":12})]),
		json!({"event":"CommunityGoalReward","CGID":726,"Reward":250_000}),
	];
	let replayed = reduce(&journal);
	let mut incremental = CommunityGoals::default();
	for (prefix, event) in journal.iter().enumerate() {
		incremental = {
			let mut state = reduce(&journal[..prefix]);
			assert_eq!(state, incremental);
			let sequence = u64::try_from(prefix).unwrap() + 1;
			if event.is_null() {
				state.unreadable_line(sequence);
			} else {
				let mut event = event.clone();
				event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
				state.apply(&event, sequence);
			}
			state
		};
	}
	assert_eq!(incremental, replayed);
	assert_eq!(ids(&replayed.joined(now())), [900]);
	assert_eq!(ids(&replayed.ended(now())), [726, 800]);
	assert_eq!(
		goal(&replayed, 900).title.as_deref(),
		Some("Synthetic Third")
	);
	assert_eq!(goal(&replayed, 726).reward, Some(250_000));
}
